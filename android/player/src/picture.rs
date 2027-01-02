//! Android player picture policy. Geometry is independent of the density-scaled menu canvas; with a controller it is
//! Linux's (`Settings::place`).
use pocket_ui::{bezel::{self, Placed, Style}, core_options::{FileOption, FileValue}, touch::Area, video::{dest_rect, Rect, Scaling}};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use pocket_ui::pause_options;

/// The Mobile sheet's Picture rows (Linux's settings), then Keep for: `ROWS` in all.
pub const SHEET: [&str; 3] = ["scaling", "frame", "look"];
pub const ROWS: usize = SHEET.len() + 1;

/// The pixels the game's picture is placed in: `game` is in `size` units, laid onto `view` (physical: left, bottom, width,
/// height, as GL's viewport). The crt switch-on, the frame and the picture itself are all drawn in this space
/// (`Graphics::present`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub size: (i32, i32),
    pub view: (i32, i32, i32, i32),
    pub game: Area,
}
impl Space {
    /// The picture on a window `window_h` high, physical pixels from the top-left (x, y, width, height): the very
    /// arithmetic of `Graphics::present`'s viewport.
    pub fn on_window(&self, window_h: i32) -> (i32, i32, i32, i32) {
        let (vw, vh) = (self.view.2 as i64, self.view.3 as i64);
        let (lw, lh) = (self.size.0.max(1) as i64, self.size.1.max(1) as i64);
        let g = self.game;
        let (w, h) = ((g.w as i64 * vw / lw) as i32, (g.h as i64 * vh / lh) as i32);
        let bottom = self.view.1 + self.view.3 - ((g.y + g.h) as i64 * vh / lh) as i32;
        (self.view.0 + (g.x as i64 * vw / lw) as i32, window_h - bottom - h, w, h)
    }
    /// The picture in the overlay's pixels (`logical` laid onto `view`), for touches on it and the way back's picture.
    pub fn in_overlay(&self, window_h: i32, view: (i32, i32, i32, i32), logical: (i32, i32)) -> Area {
        if self.size == logical && self.view == view { return self.game; }
        let (x, y, w, h) = self.on_window(window_h);
        let top = window_h - view.1 - view.3;
        let (kx, ky) = (logical.0 as f64 / view.2.max(1) as f64, logical.1 as f64 / view.3.max(1) as f64);
        let (x0, y0) = (((x - view.0) as f64 * kx).round() as i32, ((y - top) as f64 * ky).round() as i32);
        let (x1, y1) = (((x + w - view.0) as f64 * kx).round() as i32, ((y + h - top) as f64 * ky).round() as i32);
        Area::new(x0, y0, x1 - x0, y1 - y0)
    }
}
/// The player's Picture choices and the other per-game rows it keeps (Over the game, Resolution, Earlier states), as Linux
/// keeps them: Linux's keys and values in the game's or the console's file of `game_settings` (the Handheld view's files for
/// a game it started, so its This game page and Linux's pause menu read the same; the player's own for the Mobile view).
/// What neither file has comes from what the view handed over (`handed`: its effective values, Settings' globals included),
/// else Linux's defaults. The indexes the player's rows and geometry use (`scaling`, `frame`, `effect`) are worked out from
/// the values (`derive`), never saved.
#[derive(Clone)]
pub struct Settings {
    /// How the touch layout places the picture: Aspect 0, Integer 1, Fullscreen 2 (from `video.scaling`).
    pub scaling: usize,
    /// Whether a frame is drawn, for the room around the picture: none 0, the CRT TV 2, any other 1 (from `video.frame`;
    /// the frame drawn is `frame_style`'s).
    pub frame: usize,
    /// Over the game: FPS in the top left corner (Options → Over the game, Linux's Speed, rumble, fan row).
    pub over_game: bool,
    /// Options → Picture → Resolution (`render_scale`): the factor chosen (1 = Original … 4), None while nobody chose one
    /// (the handheld's default). Read when the game starts, as pocket-core reads Linux's.
    pub resolution: Option<u8>,
    /// Options → Earlier states: None while nobody chose (`timeline_policy::default_on`).
    pub earlier: Option<bool>,
    /// Speed, rumble, fan › Fast-forward speed and Rewind (`play_speed`): Linux's 4x and Off to begin with.
    pub ff_speed: pocket_ui::play_speed::FastForward,
    pub rewind: bool,
    /// Configurable Android player fast-forward and rewind hotkeys (`android_hotkeys`).
    pub hotkeys: pocket_ui::android_hotkeys::HotkeyConfig,
    /// The Picture values as Linux reads them (`video_settings`): the frame and its finish, the shader variant.
    pub video: pocket_ui::video::VideoSettings,
    files: pocket_ui::game_settings::Files,
    level: pocket_ui::game_settings::Level,
    /// This game's or its console's own values (`level` says whose), Linux's keys.
    own: BTreeMap<String, String>,
    /// Keys in `game_settings::INHERIT_BY_KEY` currently present in `own` only because they were
    /// inherited from the console file (never explicitly written for this game), so saving a
    /// per-game change never freezes those inherited console keys into the game file.
    inherited_keys: BTreeSet<String>,
    handed: BTreeMap<String, String>,
    settings_dir: PathBuf,
    legacy_options: Option<PathBuf>,
}

/// The player's Picture files from before 18.11.2026 (`picture/games/<key>.json`, `picture/systems/<system>.json`: indexes
/// scaling Fit/Integer/Stretch, frame None/Console/CRT TV, effect Sharp/Smooth/CRT/Scanlines, over_game, resolution,
/// earlier) taken over once into the player's `game-settings` as Linux's values; the old file goes once its values are
/// written. A file `game-settings` already has is left as it is (and the old one goes).
pub fn migrate_old(data: &Path, system: &str, key: &str) {
    let files = pocket_ui::game_settings::Files::new(data, system, Path::new(key));
    for (old, new) in [(data.join("picture/games").join(format!("{key}.json")), files.game_file()), (data.join("picture/systems").join(format!("{system}.json")), files.console_file())] {
        let Some(v) = pocket_ui::fsutil::read_json_or_backup::<serde_json::Value>(&old) else { continue };
        if !new.exists() {
            let values = old_values(&v);
            if pocket_ui::fsutil::write_json(&new, &values).is_err() {
                continue;
            }
        }
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::remove_file(old.with_extension("json.bak"));
    }
}

/// An old file's indexes as Linux's values.
pub fn old_values(v: &serde_json::Value) -> BTreeMap<String, String> {
    let index = |k: &str, n: u64| v[k].as_u64().map(|i| i.min(n - 1) as usize);
    let mut out = BTreeMap::new();
    if let Some(i) = index("scaling", 3) {
        out.insert("scaling".into(), ["aspect", "native", "fullscreen"][i].to_string());
    }
    if let Some(i) = index("frame", 3) {
        out.insert("frame".into(), ["none", "auto", "crt"][i].to_string());
    }
    if let Some(i) = index("effect", 4) {
        // Sharp, Smooth, CRT, Scanlines: Linux's Looks Clean, Smooth, Old TV, Scanlines (`look::Look::canonical`).
        let effect = ["none", "smooth", "crt", "scanlines"][i];
        out.insert("sharpness".into(), "crisp".into());
        out.insert("effect".into(), effect.into());
    }
    if let Some(on) = v["over_game"].as_u64() {
        out.insert(pause_options::OVER_GAME_KEY.into(), pause_options::OVER_GAME_VALUES[usize::from(on == 1)].into());
    }
    if let Some(f) = v["resolution"].as_u64().filter(|f| (1..=4).contains(f)) {
        out.insert(pocket_ui::render_scale::KEY.into(), f.to_string());
    }
    if let Some(on) = v["earlier"].as_u64() {
        out.insert(pocket_ui::timeline_policy::KEY.into(), if on == 1 { "on" } else { "off" }.into());
    }
    out
}

/// Legacy per-system core-options filename under `<data>/core-options/` used on Android prior to per-game `opt.*`
/// storage in `game-settings`.
pub fn legacy_core_options_name(system: &str, core_path: &Path) -> String {
    match core_path.file_name().and_then(|n| n.to_str()) {
        Some("libgambatte_libretro.so") => format!("{system}-gambatte.json"),
        Some("libarmgba_libretro.so") => format!("{system}-armgba.json"),
        Some("libgba_ds_libretro.so") => format!("{system}-gba_ds.json"),
        Some("libswanstation_libretro.so") => format!("{system}-swanstation.json"),
        _ => format!("{system}.json"),
    }
}

/// Per-`settings_dir` marker recording that `legacy_path` has already been migrated for `system`.
/// Keeping the shared legacy file untouched allows both Android launch paths (Handheld view and Mobile view,
/// each with its own `settings_dir`) to migrate independently and idempotently without deleting the source or backup.
pub fn core_options_migration_marker(settings_dir: &Path, system: &str, legacy_path: &Path) -> std::path::PathBuf {
    let name = legacy_path.file_name().and_then(|n| n.to_str()).unwrap_or("legacy.json");
    settings_dir.join("core-options-migrated").join(system).join(format!("{name}.done"))
}

/// Atomically writes the per-`settings_dir` migration marker so future starts will not re-import `legacy_path`.
pub fn mark_core_options_migrated(settings_dir: &Path, system: &str, legacy_path: &Path) -> std::io::Result<()> {
    let marker = core_options_migration_marker(settings_dir, system, legacy_path);
    pocket_ui::fsutil::write_atomic(&marker, b"1\n")
}

/// Reads a JSON object map from `path`, falling back to its `.bak` if `path` is missing or unreadable.
fn read_legacy_json_map(path: &Path) -> Option<BTreeMap<String, String>> {
    let parse = |p: &Path| -> Option<BTreeMap<String, String>> {
        let bytes = std::fs::read(p).ok()?;
        if bytes.is_empty() {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    };
    parse(path).or_else(|| parse(&pocket_ui::fsutil::backup_path(path)))
}

/// Strictly reads an optional target `game-settings` file for migration:
/// returns `Ok(None)` only when both `path` and its `.bak` are genuinely `NotFound`, `Ok(Some(map))` when valid JSON
/// is read (recovering from `.bak` only if the primary file is empty/corrupt JSON), and `Err(())` on any other I/O
/// error (such as `PermissionDenied`), non-regular file, or corrupt file without a valid backup.
fn read_migration_target(path: &Path) -> Result<Option<BTreeMap<String, String>>, ()> {
    let bak = pocket_ui::fsutil::backup_path(path);
    let parse_existing_regular = |p: &Path| -> Result<Option<BTreeMap<String, String>>, ()> {
        match std::fs::symlink_metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(()),
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(());
                }
                let bytes = std::fs::read(p).map_err(|_| ())?;
                if bytes.is_empty() {
                    return Err(());
                }
                serde_json::from_slice(&bytes).map(Some).map_err(|_| ())
            }
        }
    };
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => parse_existing_regular(&bak),
        Err(_) => Err(()),
        Ok(meta) => {
            if !meta.is_file() {
                return Err(());
            }
            let bytes = std::fs::read(path).map_err(|_| ())?;
            if !bytes.is_empty() {
                if let Ok(map) = serde_json::from_slice::<BTreeMap<String, String>>(&bytes) {
                    return Ok(Some(map));
                }
            }
            match parse_existing_regular(&bak)? {
                Some(map) => Ok(Some(map)),
                None => Err(()),
            }
        }
    }
}

/// One-time atomic, lossless migration of legacy Android `core-options/<system>[-core].json` into
/// `<settings_dir>/game-settings/<system>.json` (and any existing full-override per-game
/// `<settings_dir>/game-settings/<system>/*.json` files that do not yet carry those `opt.*` keys).
///
/// Separate-only per-game files (for example `{"play_on": "lower"}`) are left untouched so they keep inheriting the
/// console file's picture, control, and migrated `opt.*` settings. Existing explicit `opt.*` keys always win.
/// On full success an atomic per-`settings_dir` marker is recorded while the shared legacy file and its backup stay
/// untouched, so other launch paths can migrate safely too and no failure can delete user data.
pub fn migrate_core_options(settings_dir: &Path, system: &str, legacy_path: &Path) -> bool {
    let marker = core_options_migration_marker(settings_dir, system, legacy_path);
    match std::fs::symlink_metadata(&marker) {
        Ok(_) => return false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let backup = pocket_ui::fsutil::backup_path(legacy_path);
    let legacy_absent = matches!(std::fs::symlink_metadata(legacy_path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        && matches!(std::fs::symlink_metadata(&backup), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if legacy_absent {
        return false;
    }
    let Some(legacy) = read_legacy_json_map(legacy_path) else {
        return false;
    };
    let apply_legacy = |map: &mut BTreeMap<String, String>| -> bool {
        let mut changed = false;
        for (k, v) in &legacy {
            if k.is_empty() {
                continue;
            }
            let opt_key = if k.starts_with(pocket_ui::core_options::KEY_PREFIX) {
                k.clone()
            } else {
                format!("{}{}", pocket_ui::core_options::KEY_PREFIX, k)
            };
            if !map.contains_key(&opt_key) {
                map.insert(opt_key, v.clone());
                changed = true;
            }
        }
        changed
    };
    let mut planned_writes: Vec<(std::path::PathBuf, BTreeMap<String, String>)> = Vec::new();
    if !legacy.is_empty() {
        let files = pocket_ui::game_settings::Files::new(settings_dir, system, Path::new("_"));
        let console_path = files.console_file();
        let Ok(console_opt) = read_migration_target(&console_path) else {
            return false;
        };
        let mut console_map = console_opt.clone().unwrap_or_default();
        let console_bak_missing = !matches!(
            std::fs::symlink_metadata(&pocket_ui::fsutil::backup_path(&console_path)),
            Ok(m) if m.is_file()
        );
        if apply_legacy(&mut console_map) || (console_opt.is_some() && console_bak_missing) {
            planned_writes.push((console_path, console_map));
        }
        let game_dir = settings_dir.join("game-settings").join(system);
        match std::fs::read_dir(&game_dir) {
            Ok(entries) => {
                let mut targets: BTreeSet<PathBuf> = BTreeSet::new();
                for entry in entries {
                    let Ok(entry) = entry else {
                        return false;
                    };
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if name.ends_with(".json") {
                        targets.insert(path);
                    } else if let Some(primary) = name.strip_suffix(".bak") {
                        if primary.ends_with(".json") {
                            targets.insert(game_dir.join(primary));
                        }
                    }
                }
                for path in targets {
                    let Ok(Some(mut game_map)) = read_migration_target(&path) else {
                        return false;
                    };
                    if !pocket_ui::game_settings::is_full_override(&game_map) {
                        continue;
                    }
                    let primary_missing = matches!(
                        std::fs::symlink_metadata(&path),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound
                    );
                    let bak_missing = !matches!(
                        std::fs::symlink_metadata(&pocket_ui::fsutil::backup_path(&path)),
                        Ok(m) if m.is_file()
                    );
                    if apply_legacy(&mut game_map) || primary_missing || bak_missing {
                        planned_writes.push((path, game_map));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    pocket_ui::fsutil::settle();
    for (target, map) in &planned_writes {
        let Ok(bytes) = serde_json::to_vec_pretty(map) else {
            return false;
        };
        if pocket_ui::fsutil::write_atomic(target, &bytes).is_err() {
            return false;
        }
        let bak = pocket_ui::fsutil::backup_path(target);
        if pocket_ui::fsutil::write_atomic(&bak, &bytes).is_err() {
            return false;
        }
    }
    if mark_core_options_migrated(settings_dir, system, legacy_path).is_err() {
        return false;
    }
    true
}

/// Where a game from the Mobile view starts when nothing is saved: as large as fits (the touch pad needs the room).
pub const MOBILE_START: [(&str, &str); 1] = [("scaling", "aspect")];

/// `MOBILE_START` as the values a Mobile game is handed.
pub fn mobile_start() -> BTreeMap<String, String> {
    MOBILE_START.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

impl Settings {
    /// The game's settings in `data` (the folder holding `game-settings`): `game` names its file (the Handheld view's ROM,
    /// whose stem Linux uses; the player's stable key for a Mobile game). `handed`: what the starting view says the game
    /// uses where no file of these has a value.
    pub fn load(data: &Path, system: &str, game: &Path, handed: BTreeMap<String, String>) -> Self {
        let files = pocket_ui::game_settings::Files::new(data, system, game);
        let mut s = Self {
            scaling: 0, frame: 0, over_game: false, resolution: None, earlier: None,
            ff_speed: Default::default(), rewind: false, hotkeys: Default::default(), video: Default::default(),
            files, level: pocket_ui::game_settings::Level::Defaults, own: BTreeMap::new(), inherited_keys: BTreeSet::new(), handed,
            settings_dir: data.to_path_buf(),
            legacy_options: None,
        };
        s.read_files();
        s.derive();
        s
    }
    /// The values the game's and the console's files have, whose they are, and which of them the game takes from its console.
    fn read_files(&mut self) {
        (self.own, self.level) = self.files.read();
        let game_file_keys: BTreeMap<String, String> =
            pocket_ui::fsutil::read_json_or_backup(&self.files.game_file()).unwrap_or_default();
        self.inherited_keys = pocket_ui::game_settings::INHERIT_BY_KEY
            .iter()
            .filter(|k| self.own.contains_key(**k) && !game_file_keys.contains_key(**k))
            .map(|k| (*k).to_string())
            .collect();
    }
    /// Associates the system's legacy `core-options` path so `restore_defaults` marks it migrated and prevents a
    /// previously failed migration from re-importing stale values on the next start.
    pub fn with_legacy_options(mut self, legacy_path: PathBuf) -> Self {
        self.legacy_options = Some(legacy_path);
        self
    }
    /// The value in use for `key`: the file's, else the view's, else None (Linux's default).
    pub fn value(&self, key: &str) -> Option<&str> {
        self.own.get(key).or_else(|| self.handed.get(key)).map(String::as_str)
    }
    /// Linux's values in use (`effective`), for the Picture page's rows (`pause_options::picture_settings`).
    pub fn values(&self) -> BTreeMap<String, String> {
        self.effective()
    }
    /// Linux's `pairs` from a row of the Picture page, kept as Keep for says.
    pub fn set_values(&mut self, pairs: &[(&'static str, String)]) -> Result<(), String> {
        self.set(pairs)
    }
    fn effective(&self) -> BTreeMap<String, String> {
        let mut v = self.handed.clone();
        v.extend(self.own.iter().map(|(k, v)| (k.clone(), v.clone())));
        v
    }
    /// The indexes and the drawing values from the values in use.
    fn derive(&mut self) {
        // A value the player has no choice for draws as the one its row shows (`option_table::android_reading`).
        let mut values = self.effective();
        for key in ["scaling", "frame"] {
            if let Some(v) = values.get_mut(key) {
                *v = pocket_ui::option_table::android_reading(key, v).to_string();
            }
        }
        let core_colour = self.video.core_colour;
        self.video = pocket_ui::video::VideoSettings::from_values(&values);
        self.video.core_colour = core_colour;
        use pocket_ui::video::{FrameMode, Scaling};
        self.scaling = match self.video.scaling {
            Scaling::Aspect => 0,
            Scaling::Fullscreen => 2,
            Scaling::Native | Scaling::IntegerSmaller => 1,
        };
        self.frame = match self.video.frame {
            FrameMode::None | FrameMode::Ambient => 0,
            FrameMode::Crt => 2,
            _ => 1,
        };
        self.over_game = self.value(pause_options::OVER_GAME_KEY).is_some_and(|v| v != "off");
        self.resolution = self.value(pocket_ui::render_scale::KEY).and_then(|v| v.parse::<u8>().ok()).filter(|f| (1..=4).contains(f));
        self.earlier = self.value(pocket_ui::timeline_policy::KEY).map(|v| v == "on");
        self.ff_speed = self.value(pocket_ui::play_speed::FF_KEY).map(pocket_ui::play_speed::FastForward::parse).unwrap_or_default();
        self.rewind = self.value(pocket_ui::play_speed::REWIND_KEY) == Some("on");
        self.hotkeys = pocket_ui::android_hotkeys::HotkeyConfig::from_lookup(|k| self.value(k));
    }
    /// Saved `opt.<key>` core options from this game's or console's settings file, without the `opt.` prefix.
    pub fn core_options(&self) -> Vec<(String, String)> {
        pocket_ui::core_options::saved_from(&self.own)
    }
    /// One saved `opt.<key>` core option, if explicitly set for this game or console.
    pub fn core_option(&self, key: &str) -> Option<String> {
        self.own.get(&format!("{}{}", pocket_ui::core_options::KEY_PREFIX, key)).cloned()
    }
    /// Sets (`Some(value)`) or removes (`None`, back to recommended default) one `opt.<key>` core option and persists it
    /// at the active Keep-for level (this game or every game of the console), matching Linux's `emu_menu`.
    pub fn set_core_option(&mut self, key: &str, value: Option<&str>) -> Result<(), String> {
        let full = format!("{}{}", pocket_ui::core_options::KEY_PREFIX, key);
        let prev = match value {
            Some(v) => self.own.insert(full.clone(), v.to_string()),
            None => self.own.remove(&full),
        };
        let res = self.keep_own();
        if res.is_err() {
            match prev {
                Some(v) => {
                    self.own.insert(full, v);
                }
                None => {
                    self.own.remove(&full);
                }
            }
        }
        res
    }
    /// Persists a user-selected `value` for `option` at the active Keep-for level:
    /// removes `opt.<key>` only when `value` matches that scope's default (`option.default` for this game,
    /// `option.system_default()` for every game of the console), so an explicit console-wide choice matching the
    /// current game's profile is never discarded.
    pub fn keep_core_option(&mut self, option: &FileOption, value: &str) -> Result<(), String> {
        let is_default = option.is_default_for_scope(value, !self.for_game());
        self.set_core_option(&option.key, (!is_default).then_some(value))
    }
    /// Options › Controls' choices (`ctl.*`, `controls::ControlsChange`), in the same file as the picture's, kept as Keep
    /// for says, as Linux's pause menu keeps them (`emu_menu::control_step`): `set` entries where they differ from the
    /// console's own, `remove` the ones back to it; `reset` takes every `ctl.*` out (Reset controls).
    pub fn set_controls(&mut self, set: &[(String, String)], remove: &[String], reset: bool) -> Result<(), String> {
        if reset {
            self.own.retain(|k, _| !k.starts_with(pocket_ui::controls::KEY_PREFIX));
        }
        for k in remove {
            self.own.remove(k);
        }
        for (k, v) in set {
            self.own.insert(k.clone(), v.clone());
        }
        self.keep_own()
    }
    /// Sets Linux's `pairs` and keeps them where Keep for says, as pocket-core's pause menu does (`GameSettings::keep`).
    fn set(&mut self, pairs: &[(&'static str, String)]) -> Result<(), String> {
        let console = self.level == pocket_ui::game_settings::Level::Console;
        for (k, v) in pairs {
            self.own.insert(k.to_string(), v.clone());
            if !console {
                self.inherited_keys.remove(*k);
            }
        }
        self.keep_own()
    }
    /// Values to persist in the game file: strips untouched console-inherited keys so overriding
    /// one per-game setting never freezes other console keys (such as other hotkey bindings).
    fn game_save_map(&self) -> BTreeMap<String, String> {
        let mut map = self.own.clone();
        for key in &self.inherited_keys {
            map.remove(key);
        }
        map
    }
    /// The values of this game or its console kept where Keep for says.
    fn keep_own(&mut self) -> Result<(), String> {
        // Written now, not by the card writer (`Files::keep`): the player is a process of its own that may end with the
        // menu, and a refused write says so in the menu (`SETTING_FAILED`).
        let console = self.level == pocket_ui::game_settings::Level::Console;
        let map = if console { self.own.clone() } else { self.game_save_map() };
        let (ok, level) = self.files.keep_now(self.level, &map);
        self.level = level;
        if ok && self.files.is_unclear() {
            // They couldn't be read when the game started, and the change went to what is really saved: shown as that.
            self.read_files();
        }
        self.derive();
        if ok { Ok(()) } else { Err(pocket_ui::save_trouble::SETTING_FAILED.into()) }
    }
    /// Keep for: this game (true; also while nothing is saved, as Linux's) or every game of the console.
    pub fn for_game(&self) -> bool {
        self.level != pocket_ui::game_settings::Level::Console
    }
    /// Records whether the running core already applies its own colour correction so GBA shader colour correction
    /// steps back instead of applying a second pass (`VideoSettings::core_colour`, matching Linux's `pocket-core`).
    pub fn set_core_colour(&mut self, on: bool) {
        self.video.core_colour = on;
    }
    /// Updates [`set_core_colour`] from the core's live options snapshot.
    pub fn sync_core_colour(&mut self, options: &[FileOption]) {
        self.set_core_colour(pocket_ui::video_settings::core_corrects_colour(options));
    }
    /// The shader variant the picture is drawn with: the Look's, the GBA screen's colours with LCD grid, SimpleTex or Pixel Transparency.
    pub fn variant(&self, system: &str) -> pocket_ui::video_program::Variant {
        let v = &self.video;
        (v.sharpness, v.effect, v.lcd_colours(system))
    }
    /// Over the game on or off, kept as the picture's choices are.
    pub fn set_over_game(&mut self, on: bool) -> Result<(), String> {
        self.set(&[(pause_options::OVER_GAME_KEY, pause_options::OVER_GAME_VALUES[usize::from(on)].to_string())])
    }
    /// Options → Picture → Resolution as the core gets it at this start (`render_scale::for_start`, what pocket-core gives
    /// it on Linux): `range` is this handheld's for the console (`render_scale::here`), `core` the core's library.
    pub fn start_resolution(&self, range: Option<pocket_ui::render_scale::Range>, core: &Path) -> Option<pocket_ui::render_scale::StartOption> {
        let chosen = self.resolution.map(|f| f.to_string());
        pocket_ui::render_scale::for_start(range, &pocket_ui::core_options::core_id(core), chosen.as_deref())
    }
    /// Resolution chosen (a factor, 1 = Original); the core gets it at the next start.
    pub fn set_resolution(&mut self, factor: u8) -> Result<(), String> {
        self.set(&[(pocket_ui::render_scale::KEY, factor.clamp(1, 4).to_string())])
    }
    /// Earlier states on or off.
    pub fn set_earlier(&mut self, on: bool) -> Result<(), String> {
        self.set(&[(pocket_ui::timeline_policy::KEY, if on { "on" } else { "off" }.to_string())])
    }
    /// Fast-forward speed chosen, kept as the other rows are.
    pub fn set_ff_speed(&mut self, speed: pocket_ui::play_speed::FastForward) -> Result<(), String> {
        self.set(&[(pocket_ui::play_speed::FF_KEY, speed.value())])
    }
    /// Rewind on or off.
    pub fn set_rewind(&mut self, on: bool) -> Result<(), String> {
        self.set(&[(pocket_ui::play_speed::REWIND_KEY, if on { "on" } else { "off" }.to_string())])
    }
    /// Fast-forward button or chord, kept per game or per console.
    pub fn set_ff_trigger(&mut self, trigger: pocket_ui::android_hotkeys::FfTrigger) -> Result<(), String> {
        self.set(&[(pocket_ui::android_hotkeys::FF_TRIGGER_KEY, trigger.value().to_string())])
    }
    /// Fast-forward mode (`Toggle` or `Hold`), kept per game or per console.
    pub fn set_ff_mode(&mut self, mode: pocket_ui::android_hotkeys::FfMode) -> Result<(), String> {
        self.set(&[(pocket_ui::android_hotkeys::FF_MODE_KEY, mode.value().to_string())])
    }
    /// Rewind button or chord, kept per game or per console.
    pub fn set_rw_trigger(&mut self, trigger: pocket_ui::android_hotkeys::RwTrigger) -> Result<(), String> {
        self.set(&[(pocket_ui::android_hotkeys::RW_TRIGGER_KEY, trigger.value().to_string())])
    }
    /// Whether Earlier keeps its moments for `system`: the choice, else Linux's starting value for the console.
    pub fn earlier_on(&self, system: &str) -> bool {
        self.earlier.unwrap_or_else(|| pocket_ui::timeline_policy::default_on(system))
    }
    /// Restore defaults: the console's and the game's files go, every row is back to where it starts (Linux's
    /// `GameSettings::restore_defaults`).
    pub fn restore_defaults(&mut self) -> Result<(), String> {
        self.files.restore_defaults();
        self.own.clear();
        self.inherited_keys.clear();
        self.level = pocket_ui::game_settings::Level::Defaults;
        self.derive();
        if let Some(ref legacy) = self.legacy_options {
            let backup = pocket_ui::fsutil::backup_path(legacy);
            let has_legacy = !matches!(std::fs::symlink_metadata(legacy), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                || !matches!(std::fs::symlink_metadata(&backup), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
            if has_legacy {
                mark_core_options_migrated(&self.settings_dir, self.files.system(), legacy).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    /// The Mobile view's sheet rows (`ROWS`): Linux's Screen scaling, Screen frame and Look with Linux's values and words for
    /// the console (`pause_options::setting_choices`), Keep for last.
    pub fn options(&self) -> Vec<FileOption> {
        let system = self.files.system();
        let values = self.effective();
        let mut out: Vec<FileOption> = SHEET.iter().map(|key| {
            let setting = pocket_ui::option_table::setting(key).expect("a Picture setting");
            let choices = pause_options::setting_choices(key, system, None);
            let current = pause_options::setting_value_of(key, system, None, &values);
            let label = |v: &str| pocket_ui::option_table::label_in(setting, v, true).to_string();
            FileOption {
                key: format!("picture.{key}"), label: setting.name.into(),
                current: label(current), default: choices.first().map_or(String::new(), |c| label(c.value)),
                values: choices.iter().map(|c| FileValue { value: label(c.value), label: label(c.value) }).collect(),
                ..FileOption::default()
            }
        }).collect();
        let keep = [pause_options::keep_label(false), pause_options::keep_label(true)];
        out.push(FileOption {
            key: "picture.keep".into(), label: "Keep for".into(), current: keep[usize::from(self.for_game())].into(), default: keep[0].into(),
            values: keep.iter().map(|s| FileValue { value: (*s).into(), label: (*s).into() }).collect(), ..FileOption::default()
        });
        out
    }
    /// A row of the Mobile sheet one step on (`SHEET`'s rows, then 3 Keep for): Linux's next value of the row.
    pub fn change(&mut self, row: usize, delta: i32) -> Result<(), String> {
        if let Some(key) = SHEET.get(row) {
            let pairs = pause_options::setting_step(key, self.files.system(), None, &self.effective(), delta);
            return self.set(&pairs);
        }
        if row == SHEET.len() {
            // Keep for: the values in use move to the other side (`GameSettings::keep_elsewhere`).
            let was_for_game = self.for_game();
            let ok = if was_for_game {
                self.files.save_for_console(&self.own)
            } else {
                // Moving from Console to Game: console-level INHERIT_BY_KEY values remain inherited
                // until explicitly modified for this game. What the game has apart from its console stays its own.
                let game: BTreeMap<String, String> = pocket_ui::fsutil::read_json_or_backup(&self.files.game_file()).unwrap_or_default();
                let mut next_inherited = self.inherited_keys.clone();
                for key in pocket_ui::game_settings::INHERIT_BY_KEY {
                    if self.own.contains_key(*key) && !game.contains_key(*key) {
                        next_inherited.insert((*key).to_string());
                    }
                }
                let mut map = self.own.clone();
                for key in &next_inherited {
                    map.remove(key);
                }
                let saved = self.files.save_for_game(&map);
                if saved {
                    self.inherited_keys = next_inherited;
                }
                saved
            };
            if !ok {
                return Err(pocket_ui::save_trouble::SETTING_FAILED.into());
            }
            if was_for_game {
                self.inherited_keys.clear();
            }
            self.level = if was_for_game { pocket_ui::game_settings::Level::Console } else { pocket_ui::game_settings::Level::Game };
            if self.files.is_unclear() {
                self.read_files();
                self.derive();
            }
        }
        Ok(())
    }
    /// The frame these settings ask for, as pocket-core picks it (`VideoSettings::fixed_style`, Auto the console's own by
    /// `bezel::style_for`): with its finish (`frame_pocket`, `frame_clamshell`, `frame_brick`) and the TV's cabinet
    /// (`frame_tv`). Ambient (drawn live from the picture on Linux) is none here. The same pictures Linux draws, by the same code.
    pub fn frame_style(&self, system: &str) -> Option<Style> {
        self.frame_style_for(system, false)
    }
    /// Like [`frame_style`], with `split` true when a dual-screen game (DS, GBA DS or 3DS) shows one screen on the
    /// main display: console/handheld modes draw the console's Top-Lid frame with no centre hinge, while explicit TV,
    /// Arcade and Glow styles stay as chosen and None/Ambient stay off.
    pub fn frame_style_for(&self, system: &str, split: bool) -> Option<Style> {
        use pocket_ui::video::FrameMode;
        if split {
            return match self.video.frame {
                FrameMode::None | FrameMode::Ambient => None,
                FrameMode::Auto | FrameMode::Console | FrameMode::Twin | FrameMode::Wide | FrameMode::Clamshell => {
                    Some(bezel::top_lid_style(system, self.video.frame, self.video.frame_clamshell))
                }
                _ => self.video.fixed_style(system),
            };
        }
        match self.video.frame {
            FrameMode::None | FrameMode::Ambient => None,
            FrameMode::Auto => Some(bezel::style_for(system)),
            _ => self.video.fixed_style(system),
        }
    }
    /// How much of the player's height an upright phone keeps for the touch pad: the picture and its frame stand above it.
    fn room_h(size: (i32, i32), touch: bool) -> i32 {
        let (w, h) = size;
        if w < h && touch { (h - 510).max(h / 2) } else { h }
    }
    /// The space around the picture a frame needs, on every side: 8 % of the room's shorter side (the overlay is laid out
    /// at about 2.2 px per dp, so a phone's 411 dp are about 900), enough for a handheld's body to show, little enough that the
    /// picture keeps about four fifths of its size.
    fn frame_margin(size: (i32, i32), touch: bool) -> i32 {
        ((size.0.min(Self::room_h(size, touch)) as f32 * 0.08) as i32).max(24)
    }
    pub fn rect(&self, size: (i32, i32), physical: (i32, i32), native: (u32, u32), reported: f64, touch: bool) -> Area {
        self.rect_for(size, physical, native, reported, touch, false)
    }
    fn rect_for(&self, size: (i32, i32), physical: (i32, i32), native: (u32, u32), reported: f64, touch: bool, split: bool) -> Area {
        let (w, h) = size;
        let portrait = w < h;
        let room_h = Self::room_h(size, touch);
        let aspect = if reported.is_finite() && (0.05..20.0).contains(&reported) { reported } else { native.0 as f64 / native.1.max(1) as f64 };
        // Console frame (`frames_v2`): place the picture inside the console's window within the room the touch pad
        // leaves (above the pad in portrait, full height in landscape), quantized on physical pixels so integer scales
        // stay crisp and the console frame never overlaps touch controls. In dual-screen split, the Top-Lid frame fills
        // only the space around the single screen instead of shrinking it for a full-body console silhouette.
        if !split && self.video.frame == pocket_ui::video::FrameMode::Console && self.scaling != 2 {
            let scaling = match self.scaling { 0 => Scaling::Aspect, _ => Scaling::Native };
            let phys_w = physical.0.max(1) as u32;
            let phys_room_h = ((room_h as i64 * physical.1.max(1) as i64) / h.max(1) as i64).max(1) as u32;
            let design = pocket_ui::frames_v2::design(pocket_ui::frames_v2::Variant::Console, self.files.system(), self.video.frame_gb);
            let r = pocket_ui::frames_v2::console_rect(design, scaling, phys_w, phys_room_h, native.0, native.1, aspect as f32);
            let sx = w as f64 / phys_w as f64;
            let sy = room_h as f64 / phys_room_h as f64;
            let x = (r.x as f64 * sx).round() as i32;
            let y = (r.y as f64 * sy).round() as i32;
            let gw = (r.w as f64 * sx).round().max(1.0) as i32;
            let gh = (r.h as f64 * sy).round().max(1.0) as i32;
            return Area::new(x.clamp(0, (w - 1).max(0)), y.clamp(0, (room_h - 1).max(0)), gw.min(w.max(1)), gh.min(room_h.max(1)));
        }
        let margin = if self.frame == 0 { 0 } else { Self::frame_margin(size, touch) };
        let (rw, rh) = ((w - margin * 2).max(1), (room_h - margin * 2).max(1));
        let (iw, ih) = if self.scaling == 2 { (rw, rh) } else {
            let mut ih = (rh as f64).min(rw as f64 / aspect);
            if self.scaling == 1 {
                // Quantize on physical scanlines, not density-independent menu pixels. Retain
                // display aspect for non-square-pixel cores; small panels fall back to Fit.
                let py = physical.1 as f64 / h.max(1) as f64;
                let step = native.1.max(1) as f64;
                let multiple = (ih * py / step).floor();
                if multiple >= 1.0 { ih = multiple * step / py; }
            }
            ((ih * aspect).round().max(1.0) as i32, ih.round().max(1.0) as i32)
        };
        // A frame stands even above and below the picture; without one an upright phone keeps it at the top.
        let y = if portrait && self.frame == 0 { margin } else { (room_h - ih) / 2 };
        Area::new((w - iw) / 2, y, iw, ih)
    }
    /// Where the game's picture goes on a `window` (physical pixels) whose safe part is `view` (physical: left, bottom,
    /// width, height, as GL's viewport) with the overlay laid out on `logical`.
    ///
    /// With the touch pad on the screen the picture keeps to the safe area, where the pad is (`rect`). With a controller
    /// (built in or attached, no touch pad) it is placed on the whole screen exactly as pocket-core places it on Linux
    /// (`video::VideoSettings::picture_rect`, physical pixels): `Console` places the picture inside `frames_v2::console_rect`,
    /// every other frame uses `dest_rect` and fills only what the picture leaves.
    pub fn place(&self, window: (i32, i32), view: (i32, i32, i32, i32), logical: (i32, i32), native: (u32, u32), reported: f64, touch: bool) -> Space {
        self.place_for(window, view, logical, native, reported, touch, false)
    }
    /// Like [`place`], with `split` true when a dual-screen game shows one screen on the main display: keeps the
    /// full single-screen geometry (`dest_rect`) so the Top-Lid frame fills the pillarboxes without shrinking the
    /// active screen.
    pub fn place_for(&self, window: (i32, i32), view: (i32, i32, i32, i32), logical: (i32, i32), native: (u32, u32), reported: f64, touch: bool, split: bool) -> Space {
        if touch || window.0 <= 0 || window.1 <= 0 {
            return Space { size: logical, view, game: self.rect_for(logical, (view.2, view.3), native, reported, touch, split) };
        }
        let scaling = match self.scaling { 0 => Scaling::Aspect, 2 => Scaling::Fullscreen, _ => Scaling::Native };
        let aspect = if reported.is_finite() && (0.05..20.0).contains(&reported) { reported as f32 } else { 0.0 };
        let r = if !split && self.video.frame == pocket_ui::video::FrameMode::Console && scaling != Scaling::Fullscreen {
            let design = pocket_ui::frames_v2::design(pocket_ui::frames_v2::Variant::Console, self.files.system(), self.video.frame_gb);
            pocket_ui::frames_v2::console_rect(design, scaling, window.0 as u32, window.1 as u32, native.0, native.1, aspect)
        } else {
            dest_rect(scaling, window.0 as u32, window.1 as u32, native.0, native.1, aspect)
        };
        Space { size: window, view: (0, 0, window.0, window.1), game: Area::new(r.x as i32, r.y as i32, r.w as i32, r.h as i32) }
    }
    /// The part of the player the frame may fill (logical pixels): above the pad on an upright phone, between the pad's two
    /// sides across, the whole screen with no pad. `pad` is where the pad reaches (`touch_pad_extent`: the inset from each side and
    /// the top of its highest button). Never smaller than the picture: where the pad reaches over the picture it lies over the
    /// frame too, as it does over the picture.
    pub fn frame_room(size: (i32, i32), touch: bool, game: Area, pad: (i32, i32)) -> Area {
        let (w, h) = size;
        if !touch { return Area::new(0, 0, w, h); }
        if w < h {
            let bottom = Self::room_h(size, true).min(pad.1 - 8).max(game.y + game.h);
            return Area::new(0, 0, w, bottom);
        }
        let x = pad.0.min(game.x).max(0);
        Area::new(x, 0, w - 2 * x, h)
    }
    /// The frame for a picture at `game` in `room` (both logical, in the `size` the player's overlay is laid out on),
    /// placed on the viewport `view` = (left, bottom, width, height) the player draws in: the picture's pixels are the very
    /// ones `Graphics::present` gives the picture, the room is only inside the viewport, so a system bar, a notch or a
    /// gesture zone (the viewport's insets) is never under the frame.
    pub fn frame_plan(&self, system: &str, size: (i32, i32), view: (i32, i32, i32, i32), room: Area, game: Area, native_w: u32) -> Option<Placed> {
        self.frame_plan_for(system, size, view, room, game, native_w, false)
    }
    /// Like [`frame_plan`], with `split` true when a dual-screen game shows one screen on the main display
    /// (`frame_style_for`).
    pub fn frame_plan_for(&self, system: &str, size: (i32, i32), view: (i32, i32, i32, i32), room: Area, game: Area, native_w: u32, split: bool) -> Option<Placed> {
        let style = self.frame_style_for(system, split)?;
        let (vw, vh) = (view.2.max(1) as i64, view.3.max(1) as i64);
        let (lw, lh) = (size.0.max(1) as i64, size.1.max(1) as i64);
        // The same arithmetic as `Graphics::present`'s viewports: x, y from the bottom, width, height.
        let phys = |a: Area| ((a.x as i64 * vw / lw) as i32, (vh - (a.y + a.h) as i64 * vh / lh) as i32, (a.w as i64 * vw / lw) as i32, (a.h as i64 * vh / lh) as i32);
        let (gx, gy, gw, gh) = phys(game);
        let (rx, ry, rw, rh) = phys(room);
        // Rounding must never leave the picture outside its room.
        let (x0, y0) = (rx.min(gx).max(0), ry.min(gy).max(0));
        let (x1, y1) = ((rx + rw).max(gx + gw).min(view.2), (ry + rh).max(gy + gh).min(view.3));
        let (w, h) = ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
        let hole = Rect { x: (gx - x0).max(0) as u32, y: (y1 - gy - gh).max(0) as u32, w: gw.max(1) as u32, h: gh.max(1) as u32 };
        if hole.x == 0 && hole.y == 0 && hole.w >= w && hole.h >= h {
            return None;
        }
        Some(Placed { style, room: (x0, y0, w, h), hole, px: gw.max(1) as f32 / native_w.max(1) as f32 })
    }
}
