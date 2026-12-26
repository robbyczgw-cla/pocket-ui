//! Which emulator plays a game, and the RetroArch settings of the games RetroArch plays.
//!
//! ROCKNIX keeps the player's choice where EmulationStation (ES) puts it, in `system.cfg`
//! (`/storage/.config/system/configs/system.cfg`):
//!
//! * per system `<system>.emulator=<emulator>` and `<system>.core=<core>`,
//! * per game `<system>["<file name>"].emulator` / `.core` (ES `FileData::getConfigurationName`: the file name with
//!   `=` and `#` taken out),
//!
//! and lists what a system can run with in es_systems.cfg: `<emulators><emulator name="retroarch"><cores><core
//! default="true">mgba</core>…`. ES resolves the pair (ES `SystemData::getEmulator/getCore`,
//! `FileData::getEmulator/getCore`) and starts `runemu.sh <rom> -P<system> --core=<core> --emulator=<emulator>`;
//! runemu.sh itself never reads the keys. pocket-ui does the same resolving here (`resolve`), with its own host on
//! top: `pocket-core` is one more emulator for the systems it hosts, written as `<system>.emulator=pocket-core`
//! (ES ignores a name its list doesn't have and falls back to its default, so the two never disagree about a
//! RetroArch or standalone choice).
//!
//! The RetroArch settings (`RA_SETTINGS`) are the keys ROCKNIX's setsettings.sh reads at every RetroArch start through
//! `get_setting <key> <system> <file>`: the game's key, the system's, then `system.<key>`, `<key>` and `global.<key>`.
//!
//! Everything here is plain data and text, so every path has a test; the App reads the files on threads
//! (`preload`, `app_emu_choice.rs`) and writes with `write_system_cfg`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// ROCKNIX's settings file, read by ES, runemu.sh and setsettings.sh.
pub const SYSTEM_CFG: &str = "/storage/.config/system/configs/system.cfg";
/// [`SYSTEM_CFG`], or the file `POCKETUI_SYSTEM_CFG` names (the journey tests): where Runs on reads and keeps its choices.
pub fn system_cfg_path() -> PathBuf {
    named_system_cfg().unwrap_or_else(|| SYSTEM_CFG.into())
}
/// The file `POCKETUI_SYSTEM_CFG` names, if it names one.
fn named_system_cfg() -> Option<PathBuf> {
    std::env::var_os("POCKETUI_SYSTEM_CFG").filter(|p| !p.is_empty()).map(PathBuf::from)
}
/// The copy ROCKNIX ships: what "Restore defaults" goes back to (`set_setting` starts from it, too).
pub const SHIPPED_CFG: &str = "/usr/config/system/configs/system.cfg";
/// The emulator name pocket-ui's own host has in system.cfg.
pub const POCKET_CORE: &str = "pocket-core";

// ---- what a system can run with ---------------------------------------------------------------------------------

/// One `<emulator>` of a system in es_systems.cfg, with its cores in order and the one marked `default="true"`.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct EsEmulator {
    pub name: String,
    pub cores: Vec<String>,
    pub default_core: Option<usize>,
}

/// An emulator and its core, as runemu.sh takes them (`--emulator=`, `--core=`); `pocket-core` and the libretro core
/// for pocket-ui's own host.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Runner {
    pub emulator: String,
    pub core: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PocketCore,
    RetroArch,
    Standalone,
}

impl Runner {
    pub fn new(emulator: &str, core: &str) -> Runner {
        Runner {
            emulator: emulator.to_string(),
            core: core.to_string(),
        }
    }

    pub fn kind(&self) -> Kind {
        match self.emulator.as_str() {
            POCKET_CORE => Kind::PocketCore,
            "retroarch" => Kind::RetroArch,
            _ => Kind::Standalone,
        }
    }

    pub fn is_pocket_core(&self) -> bool {
        self.kind() == Kind::PocketCore
    }
}

/// ES `SystemData::getDefaultEmulator` and `getDefaultCore`: the emulator with a core marked default (else the first
/// emulator), and that core (else its first).
pub fn es_default(emulators: &[EsEmulator]) -> Option<Runner> {
    let emu = emulators.iter().find(|e| e.default_core.is_some()).or_else(|| emulators.first())?;
    Some(Runner::new(&emu.name, default_core(emu)))
}

fn default_core(emu: &EsEmulator) -> &str {
    emu.default_core
        .and_then(|i| emu.cores.get(i))
        .or_else(|| emu.cores.first())
        .map_or("", String::as_str)
}

fn emulator<'a>(emulators: &'a [EsEmulator], name: &str) -> Option<&'a EsEmulator> {
    emulators.iter().find(|e| e.name == name)
}

/// Every emulator/core pair of es_systems.cfg, in its order.
pub fn es_pairs(emulators: &[EsEmulator]) -> Vec<Runner> {
    let mut out = Vec::new();
    for e in emulators {
        if e.cores.is_empty() {
            out.push(Runner::new(&e.name, ""));
        }
        for c in &e.cores {
            out.push(Runner::new(&e.name, c));
        }
    }
    out
}

/// The `<emulators>` of one `<system>` node of es_systems.cfg.
pub fn parse_emulators(system: roxmltree::Node) -> Vec<EsEmulator> {
    system
        .descendants()
        .filter(|n| n.has_tag_name("emulator"))
        .filter_map(|e| {
            let name = e.attribute("name")?.trim().to_string();
            let mut emu = EsEmulator { name, ..Default::default() };
            for c in e.descendants().filter(|n| n.has_tag_name("core")) {
                let Some(core) = c.text().map(str::trim).filter(|t| !t.is_empty()) else {
                    continue;
                };
                if c.attribute("default") == Some("true") && emu.default_core.is_none() {
                    emu.default_core = Some(emu.cores.len());
                }
                emu.cores.push(core.to_string());
            }
            Some(emu)
        })
        .collect()
}

// ---- system.cfg ------------------------------------------------------------------------------------------------

/// system.cfg as `key → value`, the way ES's `SystemConf::loadSystemConf` reads it: `key=value` lines, the first `=`
/// splits, comments (`#`, `;`) and empty values are skipped, a key given twice keeps its last value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cfg {
    map: HashMap<String, String>,
}

impl Cfg {
    pub fn parse(text: &str) -> Cfg {
        let mut map = HashMap::new();
        for line in text.lines() {
            if line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            if !k.is_empty() && !v.is_empty() {
                map.insert(k.to_string(), v.to_string());
            }
        }
        Cfg { map }
    }

    /// Only the emulator and core keys: what a launch needs (`preload`).
    pub fn choices_only(text: &str) -> Cfg {
        let mut c = Cfg::parse(text);
        c.map.retain(|k, _| k.ends_with(".emulator") || k.ends_with(".core"));
        c
    }

    pub fn read(path: &Path) -> Cfg {
        Cfg::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    /// The value of `key`, or None when unset, empty or "auto" (ES writes no line for AUTO, and treats a stray
    /// "auto" as unset).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(|v| v.trim()).filter(|v| !v.is_empty() && *v != "auto")
    }

    /// Applies edits as `write_system_cfg` makes them on the file: None removes the key.
    pub fn apply(&mut self, edits: &[(String, Option<String>)]) {
        for (k, v) in edits {
            match v {
                Some(v) if !v.is_empty() => {
                    self.map.insert(k.clone(), v.clone());
                }
                _ => {
                    self.map.remove(k);
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The emulator/core keys set, for the log at start ("gba.core=gpsp").
    pub fn choice_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .map
            .iter()
            .filter(|(k, _)| k.ends_with(".emulator") || k.ends_with(".core"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        v.sort();
        v
    }
}

/// ES's name for a game's keys: `<system>["<file name>"]`, with `=` and `#` taken out of the name.
pub fn game_config_name(system: &str, file: &str) -> String {
    let file: String = file.chars().filter(|c| *c != '=' && *c != '#').collect();
    format!("{system}[\"{file}\"]")
}

/// Which level of system.cfg a key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Console,
    Game,
}

/// The key of `name` ("emulator", "ratio") at `level` for this system and file.
pub fn key(system: &str, file: Option<&str>, level: Level, name: &str) -> String {
    match (level, file) {
        (Level::Game, Some(f)) => format!("{}.{name}", game_config_name(system, f)),
        _ => format!("{system}.{name}"),
    }
}

// ---- resolving -------------------------------------------------------------------------------------------------

/// What `resolve` needs to know about a system and a game besides system.cfg.
pub struct Ctx<'a> {
    pub system: &'a str,
    /// es_systems.cfg's emulators for the system.
    pub emulators: &'a [EsEmulator],
    /// The libretro core pocket-core plays the system with here: hosted and verified, its BIOS in place where the
    /// default emulator does without one, and pocket-core installed (`hostsys::route`, `HOST_CORES`). None: pocket-core
    /// is not a choice for this system.
    pub pocket_core: Option<&'a str>,
    /// Other verified pocket-core choices, e.g. bundled H700 gpSP beside mGBA.
    pub pocket_cores: &'static [&'static str],
    /// pocket-core takes this game's file (a file type its core opens, or a zip or 7z it unpacks). True for the system as a whole.
    pub file_ok: bool,
    /// pocket-core couldn't start this game before (`fallback.json`): it goes to the next choice down.
    pub fell_back: bool,
    /// What stands in for es_systems' default where that can't run (PICO-8 without the official binary:
    /// RetroArch's fake08, `hostsys::default_emulator`).
    pub default_override: Option<(&'a str, &'a str)>,
    /// Nobody chose: ROCKNIX's default before pocket-core, which stays a choice (`hostsys::rocknix_first`: PSP on the
    /// RK3326, 0.8.1).
    pub rocknix_first: bool,
}

impl Ctx<'_> {
    /// pocket-core may play this game.
    fn pocket_ok(&self) -> bool {
        self.pocket_core.is_some() && self.file_ok && !self.fell_back
    }

    fn pocket(&self) -> Option<Runner> {
        self.pocket_core.map(|c| Runner::new(POCKET_CORE, c))
    }

    /// ROCKNIX's own default for the system, without pocket-core.
    fn es_default(&self) -> Runner {
        match self.default_override {
            Some((e, c)) => Runner::new(e, c),
            None => es_default(self.emulators).unwrap_or_default(),
        }
    }
}

/// Where the runner of a game came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    /// This game's own choice.
    Game,
    /// The console's choice.
    Console,
    /// Nobody chose: pocket-core where it hosts the system, else ROCKNIX's default.
    Default,
    /// pocket-core was the choice (or the default), but it couldn't start this game before: ROCKNIX's default.
    Fallback,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub runner: Runner,
    pub from: From,
}

/// The pair chosen at one level, the ES way, or None when nothing (valid) is chosen there.
///
/// * `pocket-core`: pocket-ui's host, with the core it uses for the system (only where it hosts the system).
/// * An emulator of the system's list: the chosen core when that emulator has it, else the emulator's default core.
///   (ES itself takes the next level's core when a game names an emulator without a core, which can pair an
///   emulator with another emulator's core; pocket-ui keeps the pair valid instead.)
/// * Only a core (ES writes both, people editing by hand may not): that core under `base`'s emulator when it has
///   it (ES `getCore`: the core is looked up under the emulator in use).
/// * Anything else (a name es_systems.cfg doesn't list, "auto"): nothing chosen, as in ES.
#[cfg(not(feature = "brick"))]
fn chosen(ctx: &Ctx, cfg: &Cfg, emu_key: &str, core_key: &str, base: &Runner) -> Option<Runner> {
    let emu = cfg.get(emu_key);
    let core = cfg.get(core_key);
    match emu {
        Some(POCKET_CORE) => match core.filter(|c| ctx.pocket_cores.contains(c)) {
            Some(c) if ctx.pocket_core.is_some() => Some(Runner::new(POCKET_CORE, c)),
            _ => ctx.pocket(),
        },
        Some("hakux") if ctx.default_override == Some(("hakux", "hakux")) => Some(Runner::new("hakux", "hakux")),
        Some(name) => {
            let e = emulator(ctx.emulators, name)?;
            let core = core.filter(|c| e.cores.iter().any(|x| x == c)).unwrap_or_else(|| default_core(e));
            Some(Runner::new(&e.name, core))
        }
        None => {
            let core = core?;
            let e = emulator(ctx.emulators, &base.emulator)?;
            e.cores.iter().any(|x| x == core).then(|| Runner::new(&e.name, core))
        }
    }
}

#[cfg(feature = "brick")]
fn chosen(ctx: &Ctx, cfg: &Cfg, emu_key: &str, core_key: &str, base: &Runner) -> Option<Runner> {
    let emu = cfg.get(emu_key);
    let core = cfg.get(core_key);
    match emu {
        // pocket-core with one of its cores that es_systems.cfg lists for it (the TrimUI Brick card: mGBA beside gpSP); else its own.
        Some(POCKET_CORE) => match core.filter(|c| ctx.pocket_cores.contains(c) || emulator(ctx.emulators, POCKET_CORE).is_some_and(|e| e.cores.iter().any(|x| x == c))) {
            Some(c) if ctx.pocket_core.is_some() => Some(Runner::new(POCKET_CORE, c)),
            _ => ctx.pocket(),
        },
        Some("hakux") if ctx.default_override == Some(("hakux", "hakux")) => Some(Runner::new("hakux", "hakux")),
        Some(name) => {
            let e = emulator(ctx.emulators, name)?;
            let core = core.filter(|c| e.cores.iter().any(|x| x == c)).unwrap_or_else(|| default_core(e));
            Some(Runner::new(&e.name, core))
        }
        None => {
            let core = core?;
            let e = emulator(ctx.emulators, &base.emulator)?;
            e.cores.iter().any(|x| x == core).then(|| Runner::new(&e.name, core))
        }
    }
}

/// The console's own choice, if it made one that means something here.
pub fn console_choice(ctx: &Ctx, cfg: &Cfg) -> Option<Runner> {
    let base = ctx.es_default();
    chosen(
        ctx,
        cfg,
        &key(ctx.system, None, Level::Console, "emulator"),
        &key(ctx.system, None, Level::Console, "core"),
        &base,
    )
}

/// The game's own choice.
pub fn game_choice(ctx: &Ctx, cfg: &Cfg, file: &str) -> Option<Runner> {
    let base = console_choice(ctx, cfg).filter(|r| !r.is_pocket_core()).unwrap_or_else(|| ctx.es_default());
    let f = Some(file);
    chosen(
        ctx,
        cfg,
        &key(ctx.system, f, Level::Game, "emulator"),
        &key(ctx.system, f, Level::Game, "core"),
        &base,
    )
}

/// The emulator and core a game (`file`, its file name) or the system as a whole (None) starts with: the game's
/// choice, else the console's, else the default (pocket-core where it hosts the system, else ROCKNIX's default). A
/// pocket-core choice the game can't take (a file type its core doesn't open, a game pocket-core couldn't start) goes to the next level down.
pub fn resolve(ctx: &Ctx, cfg: &Cfg, file: Option<&str>) -> Resolved {
    let mut blocked = false;
    let game = file.and_then(|f| game_choice(ctx, cfg, f));
    for (choice, from) in [(game, From::Game), (console_choice(ctx, cfg), From::Console)] {
        if let Some(r) = choice {
            if r.is_pocket_core() && !ctx.pocket_ok() {
                blocked |= ctx.fell_back;
                continue;
            }
            return Resolved { runner: r, from };
        }
    }
    if let Some(runner) = file.and_then(|f| game_default(ctx, f)) {
        return Resolved { runner, from: From::Default };
    }
    if ctx.pocket_ok() && !ctx.rocknix_first {
        return Resolved {
            runner: ctx.pocket().expect("pocket_ok"),
            from: From::Default,
        };
    }
    let from = if blocked || (!ctx.rocknix_first && ctx.fell_back && ctx.pocket_core.is_some() && ctx.file_ok) {
        From::Fallback
    } else {
        From::Default
    };
    Resolved {
        runner: ctx.es_default(),
        from,
    }
}

/// A saved choice `resolve` had to pass over: what it named, so the start can say so (`swap_note`) instead of quietly
/// playing the game with something else (25.11.2026: Xbox went to a crashing xemu for months without a word).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// The chosen emulator isn't here (not in es_systems.cfg's list, or pocket-core / hakuX not installed).
    Emulator(String),
    /// The chosen core isn't one of the chosen emulator's here: the emulator plays with its own default core.
    Core(String),
    /// pocket-core was chosen, but it doesn't open this kind of file (the extension, without the dot).
    FileType(String),
}

/// Whether pocket-core plays `core` here: its own core for the system, a verified extra one (`pocket_cores`), or on the
/// Brick one es_systems.cfg lists for it (`chosen`'s Brick arm).
fn pocket_has(ctx: &Ctx, core: &str) -> bool {
    let listed = cfg!(feature = "brick") && emulator(ctx.emulators, POCKET_CORE).is_some_and(|e| e.cores.iter().any(|x| x == core));
    ctx.pocket_core == Some(core) || ctx.pocket_cores.contains(&core) || listed
}

/// The first saved choice (the game's, then the console's) that `resolve` can't honour here, or None when the choice it
/// honours is the first one set (or nothing is set). Mirrors `chosen`; a pocket-core choice a failed start passed over
/// (`fell_back`) is no drop: `fallback::notice` says that one.
pub fn dropped_choice(ctx: &Ctx, cfg: &Cfg, file: Option<&str>) -> Option<Dropped> {
    let mut levels = Vec::new();
    if let Some(f) = file {
        levels.push((key(ctx.system, Some(f), Level::Game, "emulator"), key(ctx.system, Some(f), Level::Game, "core"), true));
    }
    levels.push((key(ctx.system, None, Level::Console, "emulator"), key(ctx.system, None, Level::Console, "core"), false));
    for (emu_key, core_key, game) in levels {
        let (emu, core) = (cfg.get(&emu_key), cfg.get(&core_key));
        let dropped = match (emu, core) {
            (None, None) => continue,
            (Some(POCKET_CORE), core) => {
                if ctx.pocket_core.is_none() {
                    Some(Dropped::Emulator(POCKET_CORE.into()))
                } else if let Some(c) = core.filter(|c| !pocket_has(ctx, c)) {
                    Some(Dropped::Core(c.into()))
                } else if ctx.fell_back {
                    return None;
                } else if !ctx.file_ok {
                    let ext = file.and_then(|f| Path::new(f).extension()).map(|e| e.to_string_lossy().to_lowercase());
                    Some(Dropped::FileType(ext.unwrap_or_default()))
                } else {
                    None
                }
            }
            (Some("hakux"), _) if ctx.default_override == Some(("hakux", "hakux")) => None,
            (Some(name), core) => match emulator(ctx.emulators, name) {
                None => Some(Dropped::Emulator(name.into())),
                Some(e) => core.filter(|c| !e.cores.iter().any(|x| x == c)).map(|c| Dropped::Core(c.into())),
            },
            (None, Some(c)) => {
                let base = if game { console_choice(ctx, cfg).filter(|r| !r.is_pocket_core()) } else { None }.unwrap_or_else(|| ctx.es_default());
                let listed = emulator(ctx.emulators, &base.emulator).is_some_and(|e| e.cores.iter().any(|x| x == c));
                (!listed).then(|| Dropped::Core(c.into()))
            }
        };
        return dropped;
    }
    None
}

/// Shipped per-game runner defaults, below explicit game/console choices. ROCKNIX's PPSSPP libretro build uses
/// system FFmpeg: Jeanne's opening movie can loop forever in av_read_frame, with the host waiting in retro_run.
/// Its standalone build uses bundled FFmpeg and passes that scene. GPU readback and CPU/I/O options do not help.
/// Keep this in the resolver so the shelf, Continue and Runs on all agree; never write a player preference.
pub fn game_default(ctx: &Ctx, file: &str) -> Option<Runner> {
    if ctx.system != "psp" { return None; }
    let stem = Path::new(file).file_stem()?.to_string_lossy().to_lowercase();
    let words: Vec<_> = stem.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect();
    let title = format!(" {} ", words.join(" "));
    let serial = words.contains(&"ucus98700") || words.windows(2).any(|w| w == ["ucus", "98700"]);
    if !title.contains(" jeanne d arc ") && !serial { return None; }
    let emu = emulator(ctx.emulators, "ppsspp")?;
    emu.cores.iter().any(|c| c == "ppsspp-sa").then(|| Runner::new("ppsspp", "ppsspp-sa"))
}

/// The default of the system as a whole (what "Restore defaults" and an unset console give): pocket-core where it
/// hosts the system (unless `rocknix_first`), else ROCKNIX's default.
pub fn system_default(ctx: &Ctx) -> Runner {
    ctx.pocket().filter(|_| !ctx.rocknix_first).unwrap_or_else(|| ctx.es_default())
}

/// What the player can pick for this system or game, in this order: pocket-core (where it hosts the system and
/// takes the file), then es_systems.cfg's pairs.
#[cfg(not(feature = "brick"))]
pub fn choices(ctx: &Ctx) -> Vec<Runner> {
    let mut v = Vec::new();
    if let (Some(p), true) = (ctx.pocket(), ctx.file_ok) {
        v.push(p);
    }
    if ctx.pocket_core.is_some() && ctx.file_ok {
        for core in ctx.pocket_cores {
            let r = Runner::new(POCKET_CORE, core);
            if !v.contains(&r) { v.push(r); }
        }
    }
    v.extend(es_pairs(ctx.emulators));
    if let Some((e, c)) = ctx.default_override {
        let r = Runner::new(e, c);
        if !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

#[cfg(feature = "brick")]
pub fn choices(ctx: &Ctx) -> Vec<Runner> {
    let mut v = Vec::new();
    if let (Some(p), true) = (ctx.pocket(), ctx.file_ok) {
        v.push(p);
    }
    if ctx.pocket_core.is_some() && ctx.file_ok {
        for core in ctx.pocket_cores {
            let r=Runner::new(POCKET_CORE,core);
            if !v.contains(&r) {v.push(r);}
        }
    }
    // es_systems.cfg may list pocket-core's own cores too (the TrimUI Brick card: gpSP and mGBA for GBA); each runner once.
    for r in es_pairs(ctx.emulators) {
        if !v.contains(&r) {
            v.push(r);
        }
    }
    if let Some((e, c)) = ctx.default_override {
        let r = Runner::new(e, c);
        if !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

/// Whether ROCKNIX can start this pair on this Pocket: RetroArch needs the core's library (runemu.sh loads
/// `/tmp/cores/<core>_libretro.so`, an overlay of `/usr/lib/libretro` and `/storage/cores`); a standalone emulator its
/// start script (runemu.sh runs `/usr/bin/start_<core without its last -part>.sh`, Mednafen `start_mednafen.sh`,
/// GameCube and Wii Dolphin's own two). pocket-core is there when it is offered; on PaperPlaneOS, whose cores are a package
/// of their own that need not hold every core the list of systems names, with the core's file. `exists` stands in for the
/// file system in tests.
pub fn installed(r: &Runner, system: &str, exists: impl Fn(&Path) -> bool) -> bool {
    if crate::device::darkos_port() && r.emulator == "darkos" { return true; }
    match r.kind() {
        #[cfg(feature = "brick")]
        Kind::PocketCore if crate::paperplane::host() => exists(&crate::store::core_path(&r.core)),
        Kind::PocketCore => true,
        Kind::RetroArch => {
            let so = format!("{}_libretro.so", r.core);
            ["/tmp/cores", "/usr/lib/libretro", "/storage/cores"]
                .iter()
                .any(|d| exists(&Path::new(d).join(&so)))
        }
        // hakuX is started by pocket-ui itself: its core in pocket-ui's folder and ROCKNIX's RetroArch.
        Kind::Standalone if r.emulator == "hakux" => exists(&crate::hakux::core_path())
            && exists(&Path::new(crate::hakux::DIR).join(crate::hakux::INFO_FILE))
            && exists(Path::new(crate::hakux::RETROARCH)),
        // BaseOS H700 runs official PICO-8 through our bundled pico8-run wrapper when pico8_64 + pico8.dat are present.
        Kind::Standalone if r.emulator == "pico-8" && crate::device::baseos_host() => {
            exists(&crate::pico8_splore::baseos_launcher_path())
                && crate::hostsys::bios_dir()
                    .parent()
                    .is_some_and(|roms| crate::pico8_splore::find_baseos_install(roms).is_some())
        }
        Kind::Standalone => {
            let script = match (r.emulator.as_str(), system) {
                ("mednafen", _) => "start_mednafen.sh".to_string(),
                ("flycast", _) if r.core == "flycast2022-sa" => "start_flycast.sh".to_string(),
                (_, "gamecube" | "triforce") => "start_dolphin_gc.sh".to_string(),
                (_, "wii" | "wiiware") => "start_dolphin_wii.sh".to_string(),
                _ => {
                    let c = r.core.rsplit_once('-').map_or(r.core.as_str(), |(head, _)| head);
                    format!("start_{c}.sh")
                }
            };
            exists(&Path::new("/usr/bin").join(script))
        }
    }
}

/// The selected external player and its launcher must both exist. The paths are the ones
/// ROCKNIX's runemu.sh and its start scripts use. Unlisted standalone emulators still need their
/// launcher script. Ports and shell games run the game file itself.
pub fn rocknix_external_ready(runner: &Runner, system: &str, exists: impl Fn(&Path) -> bool) -> bool {
    if matches!(system, "ports" | "windows" | "shell" | "setup") { return true; }
    if !installed(runner, system, &exists) { return false; }
    let executable = match runner.emulator.as_str() {
        "retroarch" => "/usr/bin/retroarch",
        "armsx2" => "/usr/share/armsx2-sa/armsx2-qt",
        "dolphin" if runner.core.contains("-qt-") => "/usr/bin/dolphin-emu",
        "dolphin" => "/usr/bin/dolphin-emu-nogui",
        "azahar" => "/usr/bin/azahar",
        "ppsspp" => "/usr/bin/ppsspp",
        "xemu" => "/usr/bin/xemu",
        // AURKNIX's start_flycast.sh runs `/usr/bin/${core%-*}`: flycast2022 for this core (MiniLoong Pocket 1).
        "flycast" if runner.core == "flycast2022-sa" => "/usr/bin/flycast2022",
        _ => return true,
    };
    exists(Path::new(executable))
}

// ---- names -----------------------------------------------------------------------------------------------------

/// A libretro core as people know it; distinct for the variants a list shows side by side.
pub fn core_label(core: &str) -> String {
    let known = match core {
        "mgba" => "mGBA",
        "gpsp" => "gpSP",
        "armgba" => "armGBA",
        "gba_ds" => "GBA DS",
        "vbam" => "VBA-M",
        "vba_next" => "VBA Next",
        "beetle_gba" => "Beetle GBA",
        "skyemu" => "SkyEmu",
        "gambatte" => "Gambatte",
        "sameboy" => "SameBoy",
        "gearboy" => "Gearboy",
        "tgbdual" => "TGB Dual",
        "DoubleCherryGB" => "DoubleCherryGB",
        "mesen-s" => "Mesen-S",
        "mesen" => "Mesen",
        "supersnes9x" => "SuperSnes9x",
        "snes9x" => "Snes9x",
        "snes9x2010" => "Snes9x 2010",
        "snes9x2002" => "Snes9x 2002",
        "snes9x2005_plus" => "Snes9x 2005 Plus",
        "bsnes" => "bsnes",
        "bsnes_hd_beta" => "bsnes HD beta",
        "bsnes_mercury_accuracy" => "bsnes-mercury Accuracy",
        "bsnes_mercury_balanced" => "bsnes-mercury Balanced",
        "bsnes_mercury_performance" => "bsnes-mercury Performance",
        "bsnes2014_accuracy" => "bsnes 2014 Accuracy",
        "bsnes2014_balanced" => "bsnes 2014 Balanced",
        "bsnes2014_performance" => "bsnes 2014 Performance",
        "beetle_supafaust" => "Beetle Supafaust",
        "nestopia" => "Nestopia",
        "fceumm" => "FCEUmm",
        "quicknes" => "QuickNES",
        "genesis_plus_gx" => "Genesis Plus GX",
        "genesis_plus_gx_wide" => "Genesis Plus GX Wide",
        "picodrive" => "PicoDrive",
        "gearsystem" => "Gearsystem",
        "smsplus" => "SMS Plus",
        "beetle_pce_fast" | "mednafen_pce_fast" => "Beetle PCE Fast",
        "beetle_pce" => "Beetle PCE",
        "beetle_supergrafx" => "Beetle SuperGrafx",
        "beetle_vb" => "Beetle VB",
        "geargrafx" => "Geargrafx",
        "beetle_ngp" => "Beetle NeoPop",
        "race" => "RACE",
        "beetle_wswan" => "Beetle WonderSwan",
        "handy" => "Handy",
        "beetle_lynx" => "Beetle Lynx",
        "gearlynx" => "Gearlynx",
        "stella" => "Stella",
        "prosystem" => "ProSystem",
        "pokemini" => "PokeMini",
        "pcsx_rearmed" => "PCSX ReARMed",
        "pcsx_rearmed32" => "PCSX ReARMed 32-bit",
        "beetle_psx" => "Beetle PSX",
        "duckstation" => "DuckStation",
        "swanstation" => "SwanStation",
        "fbneo" => "FinalBurn Neo",
        "fbalpha2012" => "FB Alpha 2012",
        "fbalpha2019" => "FB Alpha 2019",
        "mame" => "MAME",
        "mame2003_plus" => "MAME 2003-Plus",
        "mame2010" => "MAME 2010",
        "mame2015" => "MAME 2015",
        "mupen64plus_next" => "Mupen64Plus-Next",
        "parallel_n64" => "ParaLLEl N64",
        "ppsspp" => "PPSSPP",
        "flycast" => "Flycast",
        "flycast2021" => "Flycast 2021",
        "nodosumi" => "Nodosumi",
        "dsperate" => "DSperate",
        "melondsds" => "melonDS DS",
        "melonds" => "melonDS",
        "desmume" => "DeSmuME",
        "yabasanshiro" => "YabaSanshiro",
        "yabause" => "Yabause",
        "beetle_saturn" => "Beetle Saturn",
        "kronos" => "Kronos",
        "dosbox_pure" => "DOSBox Pure",
        "dosbox_core" => "DOSBox Core",
        "scummvm" => "ScummVM",
        "fake08" => "FAKE-08",
        "tic80" => "TIC-80",
        "dolphin" => "Dolphin",
        "azahar" => "Azahar",
        "puae" => "PUAE",
        "puae2021" => "PUAE 2021",
        "uae4arm" => "UAE4ARM",
        "np2kai" => "Neko Project II Kai",
        "vice_x64" => "VICE x64",
        "fuse" => "Fuse",
        "cap32" => "Caprice32",
        "neocd" => "NeoCD",
        "geolith" => "Geolith",
        "opera" => "Opera",
        "bluemsx" => "blueMSX",
        "fmsx" => "fMSX",
        "virtualjaguar" => "Virtual Jaguar",
        "hatari" => "Hatari",
        "atari800" => "Atari800",
        "a5200" => "a5200",
        "gearcoleco" => "Gearcoleco",
        "freeintv" => "FreeIntv",
        "vecx" => "vecx",
        "prboom" => "PrBoom",
        "daphne" => "Daphne",
        "ffmpeg" => "FFmpeg",
        other => return other.replace('_', " "),
    };
    known.to_string()
}

/// A standalone emulator as people know it, from es_systems.cfg's emulator name.
pub fn emulator_label(emulator: &str) -> String {
    let known = match emulator {
        "retroarch" => "RetroArch",
        POCKET_CORE => "pocket-core",
        "darkos" => "dArkOS",
        "mednafen" => "Mednafen",
        "vicesa" => "VICE",
        "hatarisa" => "Hatari",
        "AdvanceMame" => "AdvanceMAME",
        "hypseus-singe" => "Hypseus Singe",
        "gzdoom" => "GZDoom",
        "nanoboyadvance" => "NanoBoyAdvance",
        "skyemu" => "SkyEmu",
        "dsperate" => "DSPerate",
        "daedalusx64" => "DaedalusX64",
        "bigpemu" => "BigPEmu",
        "amiberry" => "Amiberry",
        "OpenBOR" => "OpenBOR",
        "touchhle" => "touchHLE",
        "scummvm-sa" => "ScummVM",
        "pico-8" => "PICO-8",
        "aethersx2" => "AetherSX2",
        "rpcs3" => "RPCS3",
        "vita3k" => "Vita3K",
        "cemu" => "Cemu",
        "xemu" => "xemu",
        "hakux" => "hakuX (RetroArch)",
        "supermodel" => "Supermodel",
        "mplayer" => "MPlayer",
        "drastic" => "DraStic",
        _ => return crate::consoles::emulator_name(emulator),
    };
    known.to_string()
}

/// "pocket-core · mGBA", "RetroArch · gpSP", "Standalone · PPSSPP"; a standalone emulator with more than one way to
/// start (Dolphin's Qt version, Mednafen's cores) adds which: "Standalone · Dolphin (Qt)".
pub fn label(r: &Runner, emulators: &[EsEmulator]) -> String {
    match r.kind() {
        Kind::PocketCore => format!("pocket-core · {}", core_label(&r.core)),
        Kind::RetroArch => format!("RetroArch · {}", core_label(&r.core)),
        Kind::Standalone => {
            let name = emulator_label(&r.emulator);
            let several = emulator(emulators, &r.emulator).is_some_and(|e| e.cores.len() > 1);
            if several && !r.core.is_empty() {
                let variant = if r.core.contains("-qt") {
                    "Qt".to_string()
                } else {
                    r.core.trim_end_matches("-sa").to_string()
                };
                format!("Standalone · {name} ({variant})")
            } else {
                format!("Standalone · {name}")
            }
        }
    }
}

/// What the choice means in pocket-ui, one or two short sentences for the page.
pub fn note(r: &Runner, system: &str) -> String {
    if system=="nds"&&r.kind()==Kind::PocketCore {
        return "Saved moments stay with the emulator that made them. Choose melonDS to load existing melonDS moments. In-game saves are shared.".into();
    }
    // armGBA keeps its own moments (`armgba`): the line says so before the player switches.
    if r.kind()==Kind::PocketCore && r.core==crate::armgba::CORE {
        return "pocket-ui's own host with armGBA: continues where you left off, eight save slots, Options and achievements. \
             Saved moments stay with the emulator that made them; in-game saves are shared."
            .into();
    }
    if r.kind()==Kind::PocketCore && r.core==crate::armgba::GBA_DS_CORE {
        return "pocket-ui's own player with GBA DS: shows game maps and status on the second screen on dual-screen handhelds. \
             Saved moments stay with the emulator that made them; in-game saves are shared."
            .into();
    }
    match r.kind() {
        // ScummVM, PICO-8, TIC-80: pocket-core runs them without save states, so no slots and no continuing
        // (`hostsys::HostSystem::no_states`, the pause menu's line: `pause_saves`).
        Kind::PocketCore if crate::hostsys::find(system).is_some_and(|h| h.no_states.is_some()) => {
            "pocket-ui's own host, with Options. No save states for these games: save in the game before you quit.".to_string()
        }
        Kind::PocketCore => "pocket-ui's own host: continues at once where you left off, eight save slots, Options, run-ahead, \
             fast switching and achievements."
            .to_string(),
        Kind::RetroArch => "ROCKNIX's RetroArch: one save, Quit saves the moment. Starts slower; no pocket-ui slots, Options, run-ahead, \
             fast switching or achievements."
            .to_string(),
        Kind::Standalone => {
            let name = emulator_label(&r.emulator);
            match crate::standalone::Emu::detect(system, &r.emulator, &r.core) {
                // Azahar has its quick slot and no shortcut for another (docs/user/pause-menu.md "The 3DS has one slot").
                Some(crate::standalone::Emu::Azahar) => {
                    format!("{name} on its own, with pocket-ui's Save (one slot), Load, Options and continuing where you left off.")
                }
                Some(crate::standalone::Emu::Hakux) => {
                    "Xbox games in RetroArch with the hakuX core. Experimental: Continue and Quit from pocket-ui's menu, saves in the game, no save states yet."
                        .to_string()
                }
                Some(_) => format!("{name} on its own, with pocket-ui's Save, Load, Options and continuing where you left off."),
                // PPSSPP has pocket-ui's Options only (`emu_settings::PSP`): its states stay its own.
                None if crate::emu_settings::options_emu(system, &r.emulator, &r.core).is_some() => {
                    format!("{name} on its own, with its own saves and pocket-ui's Options. Save in the game before you quit: pocket-ui can't continue it.")
                }
                None => {
                    format!("{name} on its own, with its own saves and settings. Save in the game before you quit: pocket-ui can't continue it.")
                }
            }
        }
    }
}

// ---- RetroArch settings ------------------------------------------------------------------------------------------

pub struct RaChoice {
    /// What system.cfg holds (ES's values).
    pub value: &'static str,
    pub label: &'static str,
}

pub struct RaSetting {
    /// The key after `<system>.` (setsettings.sh's `game_setting <key>`).
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub choices: &'static [RaChoice],
    /// The value setsettings.sh ends up with when no level sets one.
    pub unset: &'static str,
    /// Systems setsettings.sh switches it off for (its NO_REWIND / NO_RUNAHEAD): the row isn't shown there.
    pub not_for: &'static [&'static str],
    /// Only these systems have the row (empty: every system).
    pub only: &'static [&'static str],
    /// pocket-ui applies it at the start itself (not setsettings.sh): phone games' D-pad (`j2me_keys`) and screen size
    /// (`j2me_size`).
    pub own: bool,
}

const fn ch(value: &'static str, label: &'static str) -> RaChoice {
    RaChoice { value, label }
}

/// setsettings.sh's NO_REWIND.
const NO_REWIND: &[&str] = &[
    "atomiswave",
    "dreamcast",
    "mame",
    "n64",
    "naomi",
    "neogeocd",
    "odyssey2",
    "psp",
    "pspminis",
    "saturn",
    "sega32x",
    "zxspectrum",
];
/// setsettings.sh's NO_RUNAHEAD.
const NO_RUNAHEAD: &[&str] = &["atomiswave", "dreamcast", "n64", "naomi", "neogeocd", "psp", "saturn", "sega32x"];
const ON_OFF: &[RaChoice] = &[ch("0", "Off"), ch("1", "On")];
/// The shader row's "none"; the presets come from the Pocket (`shader_presets`).
pub const SHADER_NONE: &str = "none";

/// The RetroArch settings the page offers, in its order. setsettings.sh turns them into retroarch.cfg lines at every
/// RetroArch start (`set_aspectratio`, `set_integerscale`, `set_filtering`, `set_shader`, `set_rewind`,
/// `set_runahead`, `set_autosave`).
pub const RA_SETTINGS: &[RaSetting] = &[
    RaSetting {
        key: "ratio",
        name: "Aspect ratio",
        desc: "The shape of the picture. Core provided is what the emulator reports.",
        // setsettings.sh's CORE_RATIOS names; RetroArch's aspect_ratio_index follows from them.
        choices: &[
            ch("core", "Core provided"),
            ch("4/3", "4:3"),
            ch("3/2", "3:2"),
            ch("16/9", "16:9"),
            ch("squarepixel", "Square pixels"),
            ch("full", "Full screen"),
        ],
        unset: "core",
        not_for: &[],
        only: &[],
        own: false,
    },
    RaSetting {
        key: "integerscale",
        name: "Integer scaling",
        desc: "Scales by whole numbers only: every pixel the same size, with black borders.",
        choices: ON_OFF,
        unset: "0",
        not_for: &[],
        only: &[],
        own: false,
    },
    RaSetting {
        key: "smooth",
        name: "Smoothing",
        desc: "Bilinear filtering: softer pixel edges.",
        choices: ON_OFF,
        unset: "0",
        not_for: &[],
        only: &[],
        own: false,
    },
    RaSetting {
        key: "shaderset",
        name: "Shader",
        desc: "A RetroArch shader preset over the picture, from ROCKNIX's shaders on this Pocket.",
        choices: &[ch(SHADER_NONE, "None")],
        unset: SHADER_NONE,
        not_for: &[],
        only: &[],
        own: false,
    },
    RaSetting {
        key: "rewind",
        name: "Rewind",
        desc: "Keeps a history to play backwards: hold HOME + L2. Costs processor time.",
        choices: ON_OFF,
        unset: "0",
        not_for: NO_REWIND,
        only: &[],
        own: false,
    },
    RaSetting {
        key: "runahead",
        name: "Run-ahead",
        desc: "RetroArch's own run-ahead: the game responds 1 or 2 frames sooner, at the cost of processor time.",
        choices: &[ch("0", "Off"), ch("1", "1 frame"), ch("2", "2 frames")],
        unset: "0",
        not_for: NO_RUNAHEAD,
        only: &[],
        own: false,
    },
    RaSetting {
        key: "autosave",
        name: "Auto save and load",
        desc: "Saves the moment when the game ends and loads it at the next start. Off: pocket-ui can't continue the game where you left off.",
        choices: &[ch("1", "On"), ch("0", "Off")],
        unset: "0",
        not_for: &[],
        only: &[],
        own: false,
    },
    RaSetting {
        key: crate::j2me_keys::KEY,
        name: "D-pad",
        desc: "Arrow keys suit most phone games. Some games only take the number keys 2, 4, 6 and 8: then the D-pad presses those and Y is 5.",
        choices: &[ch(crate::j2me_keys::ARROWS, "Arrow keys"), ch(crate::j2me_keys::NUMBERS, "Number keys 2 4 6 8")],
        unset: crate::j2me_keys::ARROWS,
        not_for: &[],
        only: &["j2me"],
        own: true,
    },
    RaSetting {
        key: crate::dpad_stick_rocknix::KEY,
        name: "D-pad",
        desc: "Left stick: the D-pad moves the left stick, for games that need one. Automatic does that on a handheld without sticks.",
        choices: &[ch(crate::dpad_stick_rocknix::AUTO, "Automatic"), ch(crate::dpad_stick_rocknix::STICK, "Left stick"), ch(crate::dpad_stick_rocknix::DPAD, "D-pad")],
        unset: crate::dpad_stick_rocknix::AUTO,
        not_for: &[],
        only: crate::dpad_stick_rocknix::SYSTEMS,
        own: true,
    },
    RaSetting {
        key: crate::j2me_size::KEY,
        name: "Screen size",
        desc: "The phone screen the game was made for. Automatic reads it from the game.",
        choices: &[
            ch(crate::j2me_size::AUTO, "Automatic"),
            ch("128x128", "128 × 128"),
            ch("128x160", "128 × 160"),
            ch("176x208", "176 × 208"),
            ch("176x220", "176 × 220"),
            ch("208x208", "208 × 208"),
            ch("240x320", "240 × 320"),
            ch("320x240", "320 × 240"),
            ch("240x400", "240 × 400"),
            ch("360x640", "360 × 640"),
            ch("640x360", "640 × 360"),
        ],
        unset: crate::j2me_size::AUTO,
        not_for: &[],
        only: &["j2me"],
        own: true,
    },
];

impl RaSetting {
    pub fn applies(&self, system: &str) -> bool {
        !self.not_for.contains(&system) && (self.only.is_empty() || self.only.contains(&system))
    }

    /// The label of `value`: a choice's, a shader's file name, else the value as ES wrote it ("8/7").
    pub fn value_label(&self, value: &str) -> String {
        if let Some(c) = self.choices.iter().find(|c| c.value == value) {
            return c.label.to_string();
        }
        if self.key == "shaderset" {
            return shader_label(value);
        }
        value.replace('/', ":")
    }
}

/// Every key below a console's own: `system.<key>`, `<key>`, `global.<key>`, in get_setting's order.
pub fn below_console(cfg: &Cfg, name: &str) -> Option<String> {
    [format!("system.{name}"), name.to_string(), format!("global.{name}")]
        .iter()
        .find_map(|k| cfg.get(k).map(str::to_string))
}

/// What setsettings.sh gets for `s` at the console level (the game's key left out).
pub fn console_value(cfg: &Cfg, system: &str, s: &RaSetting) -> String {
    cfg.get(&key(system, None, Level::Console, s.key))
        .map(str::to_string)
        .or_else(|| below_console(cfg, s.key))
        .unwrap_or_else(|| s.unset.to_string())
}

/// What setsettings.sh gets for `s` for this game (get_setting with the file name), or for the console.
pub fn effective_value(cfg: &Cfg, system: &str, file: Option<&str>, s: &RaSetting) -> String {
    file.and_then(|f| cfg.get(&key(system, Some(f), Level::Game, s.key)).map(str::to_string))
        .unwrap_or_else(|| console_value(cfg, system, s))
}

/// Whether ROCKNIX's `get_setting` can find a per-game key for this file name (`emu_settings::es_findable`): if not,
/// RetroArch settings for this game would never be read, so the page keeps them for the console only.
pub fn findable(file: &str) -> bool {
    crate::emu_settings::es_findable(file)
}

// ---- shader presets ----------------------------------------------------------------------------------------------

/// Where ROCKNIX's RetroArch finds shaders: an overlay of the shipped shader packages and `/storage/shaders`
/// (retroarch's tmp-shaders.mount). setsettings.sh passes `--set-shader /tmp/shaders/<value>`.
pub const SHADER_DIR: &str = "/tmp/shaders";
/// The device's profile says which kind of preset its RetroArch takes (`UI_SHADER`, SM8250: slangp).
const UI_SHADER_PROFILE: &str = "/storage/.config/profile.d/091-ui_shader";

/// The presets the page offers, by file name without the extension, in this order: a short list of the well-known
/// CRT, LCD and sharp-scaling presets. ROCKNIX ships hundreds (ES lists them all, from `/usr/bin/getshaders`); a
/// list that long can't be stepped through with Left and Right, so only these are offered, and a preset chosen in
/// ES is kept and shown.
const SHADER_PICKS: &[&str] = &[
    "zfast-crt",
    "zfast_crt_standard",
    "crt-geom",
    "fake-crt-geom",
    "crt-easymode",
    "crt-lottes",
    "crt-pi",
    "scanline",
    "snes_scanline",
    "lcd-grid-v2",
    "zfast-lcd",
    "zfast_lcd_standard",
    "gameboy",
    "dot",
    "gba-color",
    "sharp-bilinear-simple",
];

/// The presets of `SHADER_PICKS` under `root`, as setsettings.sh's values (the path under `/tmp/shaders`), at most
/// one per name (the shortest path), in `SHADER_PICKS` order. `exts`: the preset kinds RetroArch takes here.
pub fn scan_shaders(root: &Path, exts: &[&str]) -> Vec<String> {
    let mut found: HashMap<&'static str, String> = HashMap::new();
    let mut stack = vec![(root.to_path_buf(), 0u32)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 4 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or_default();
            if !exts.contains(&ext) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            let Some(pick) = SHADER_PICKS.iter().find(|p| **p == stem) else { continue };
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().into_owned();
            let better = found
                .get(pick)
                .is_none_or(|old| rel.len() < old.len() || (rel.len() == old.len() && rel < *old));
            if better {
                found.insert(pick, rel);
            }
        }
    }
    SHADER_PICKS.iter().filter_map(|p| found.remove(p)).collect()
}

/// "crt-geom" for "crt/crt-geom.slangp".
pub fn shader_label(value: &str) -> String {
    if value == SHADER_NONE {
        return "None".to_string();
    }
    let name = value.rsplit('/').next().unwrap_or(value);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_string()
}

/// The preset kinds the device's RetroArch takes: its `UI_SHADER`, else both.
fn shader_exts() -> Vec<&'static str> {
    let profile = std::fs::read_to_string(UI_SHADER_PROFILE).unwrap_or_default();
    if profile.contains("\"slangp\"") {
        vec!["slangp"]
    } else if profile.contains("\"glslp\"") {
        vec!["glslp"]
    } else {
        vec!["slangp", "glslp"]
    }
}

static SHADERS: Mutex<Option<Arc<Vec<String>>>> = Mutex::new(None);

/// Starts finding the presets on a thread, once (the page asks when it opens; a few thousand files on the card).
pub fn find_shaders_in_background() {
    {
        let mut s = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
        if s.is_some() {
            return;
        }
        // Taken: a second page opening doesn't start another walk.
        *s = Some(Arc::new(Vec::new()));
    }
    let _ = std::thread::Builder::new().name("shader-presets".into()).spawn(|| {
        let started = std::time::Instant::now();
        let found = scan_shaders(Path::new(SHADER_DIR), &shader_exts());
        println!("emulator choice: {} shader presets in {:?}", found.len(), started.elapsed());
        *SHADERS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(found));
    });
}

/// The presets found so far (empty until the thread is done).
pub fn shader_presets() -> Arc<Vec<String>> {
    SHADERS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Tests and snapshots: the presets as given.
pub fn set_shader_presets(v: Vec<String>) {
    *SHADERS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(v));
}

// ---- the cache the launch reads ----------------------------------------------------------------------------------

static CHOICES: RwLock<Option<Arc<Cfg>>> = RwLock::new(None);

/// The emulator and core keys system.cfg has now.
fn saved_choices() -> Cfg {
    Cfg::choices_only(&std::fs::read_to_string(system_cfg_path()).unwrap_or_default())
}

/// Reads system.cfg's emulator and core keys on a thread at start, so neither a launch nor the shelf reads the file
/// on the UI thread. Logs what it found: a choice made earlier in EmulationStation is honoured from now on.
pub fn preload() {
    crate::h700_gba::preload();
    let _ = std::thread::Builder::new().name("emu-choices".into()).spawn(|| {
        let started = std::time::Instant::now();
        let cfg = Arc::new(saved_choices());
        let lines = cfg.choice_lines();
        let mut slot = CHOICES.write().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(cfg);
        }
        println!(
            "emulator choices from system.cfg ({:?}): {}",
            started.elapsed(),
            if lines.is_empty() { "none".to_string() } else { lines.join(", ") }
        );
    });
}

/// The emulator and core keys: the preloaded ones, or (only if a game starts before the thread is done) read now.
/// Read once per pocket-ui run: a hand edit of system.cfg's `.emulator`/`.core` lines (Samba, SSH) counts after a restart
/// (docs/user/options.md "Runs on"). Deliberately no mtime check here: the shelves call this for many games at once, and the
/// other writers are covered (the Runs on page updates the cache, `apply_to_cache`; EmulationStation runs only after
/// pocket-ui has exited, and the next start reads the file anew).
pub fn cached() -> Arc<Cfg> {
    if let Some(c) = CHOICES.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return c.clone();
    }
    let cfg = Arc::new(saved_choices());
    *CHOICES.write().unwrap_or_else(|e| e.into_inner()) = Some(cfg.clone());
    cfg
}

/// The page saved: the next launch sees the edits at once, before the file is written. Where nothing was read yet, they go
/// onto what the file says, as [`cached`] would have it: a save would else drop every other choice until the next start.
pub fn apply_to_cache(edits: &[(String, Option<String>)]) {
    let mut slot = CHOICES.write().unwrap_or_else(|e| e.into_inner());
    let mut cfg = slot.as_deref().cloned().unwrap_or_else(saved_choices);
    cfg.apply(edits);
    cfg.map.retain(|k, _| k.ends_with(".emulator") || k.ends_with(".core"));
    *slot = Some(Arc::new(cfg));
}

/// Tests and snapshots: the keys as given.
pub fn set_cached(cfg: Cfg) {
    *CHOICES.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(cfg));
}

// ---- writing system.cfg -------------------------------------------------------------------------------------------

/// ROCKNIX's shell functions (`set_setting`, `wait_lock`, `J_CONF`, `J_CONF_LOCK`).
pub const FUNCTIONS: &str = "/etc/profile.d/001-functions";

/// The shell side of `write_system_cfg`. `$1` the functions file, `$2`/`$3` the file and lock to use instead of
/// ROCKNIX's (tests; empty on the device), then key/value pairs; an empty value removes the key.
///
/// Why not `set_setting` for each key: its `del_setting` deletes with `sed "/^<key>=/d"`, and a per-game key
/// (`gba["Game (USA).gba"].core`) is a bracket expression to sed, so the old line stays and a second one is added.
/// This does what set_setting does (start from the shipped file when there is none, take ROCKNIX's lock with its own
/// `wait_lock`, drop the old line, append `key=value`), matching the key as text.
const WRITE_SCRIPT: &str = r#". "$1" >/dev/null 2>&1 || exit 2
[ -n "$2" ] && J_CONF=$2
[ -n "$3" ] && J_CONF_LOCK=$3
shift 3
if [ ! -e "$J_CONF" ]; then
  mkdir -p "${J_CONF%/*}"
  cp -f /usr/config/system/configs/system.cfg "$J_CONF" 2>/dev/null || : >"$J_CONF"
fi
wait_lock
tmp="$J_CONF.pocket-ui.$$"
cp "$J_CONF" "$tmp" || exit 3
while [ $# -ge 2 ]; do
  K=$1 V=$2
  shift 2
  K="$K" awk 'index($0, ENVIRON["K"] "=") != 1' "$tmp" >"$tmp.n" && mv "$tmp.n" "$tmp" || exit 4
  [ -n "$V" ] && printf '%s=%s\n' "$K" "$V" >>"$tmp"
done
# Persist the file AND its renamed directory entry, without flushing unrelated
# dirty files from other processes. Report an I/O failure instead of a false save.
mv "$tmp" "$J_CONF" || exit 5
parent=${J_CONF%/*}
[ "$parent" != "$J_CONF" ] || parent=.
sync "$J_CONF" "$parent" || exit 6
rm -f "$J_CONF_LOCK"
"#;

/// Writes `edits` into system.cfg (None or "" removes the key) the way ROCKNIX's `set_setting` would, under its
/// lock `/tmp/.system.cfg.lock`. Blocking: call it on a thread. `functions`, `file`, `lock`: ROCKNIX's when None.
///
/// SYSTEM-CFG WRITER: feat/rescue-path builds the one locked system.cfg writer for pocket-ui. When that lands, the
/// main session switches this call over to it (the edits are plain key/value pairs; removal is a None).
pub fn write_system_cfg(edits: &[(String, Option<String>)], functions: Option<&Path>, file: Option<&Path>, lock: Option<&Path>) -> Result<(), String> {
    if edits.is_empty() {
        return Ok(());
    }
    let s = |p: Option<&Path>| p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(WRITE_SCRIPT).arg("pocket-ui-system-cfg");
    cmd.arg(functions.map_or_else(|| FUNCTIONS.to_string(), |p| p.to_string_lossy().into_owned()));
    cmd.arg(s(file)).arg(s(lock));
    for (k, v) in edits {
        if k.contains('\n') || v.as_deref().is_some_and(|v| v.contains('\n')) {
            return Err(format!("{k}: a line break can't go into system.cfg"));
        }
        cmd.arg(k).arg(v.as_deref().unwrap_or(""));
    }
    let out = crate::proc::run_with_timeout(&mut cmd, std::time::Duration::from_secs(20)).map_err(|e| format!("system.cfg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "system.cfg: the writer ended with {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The Brick's card has no ROCKNIX shell functions (`FUNCTIONS`), so `write_system_cfg`'s script ends at once with status 2 there:
/// the same edit (a key matched as text, the old line dropped, `key=value` appended) through `system_cfg` instead, under the
/// same lock. Blocking: call it on a thread.
#[cfg(feature = "brick")]
pub fn write_system_cfg_brick(edits: &[(String, Option<String>)], file: &Path) -> Result<(), String> {
    if let Some((k, _)) = edits.iter().find(|(k, v)| k.contains('\n') || v.as_deref().is_some_and(|v| v.contains('\n'))) {
        return Err(format!("{k}: a line break can't go into system.cfg"));
    }
    crate::system_cfg::SystemCfg::at(file).edit(|old| Some(edited_cfg(old, edits))).map(|_| ()).map_err(|e| format!("system.cfg: {e}"))
}

/// `text` with `edits` made as `WRITE_SCRIPT` makes them: every line starting with `key=` goes, a value is appended.
#[cfg(feature = "brick")]
fn edited_cfg(text: &str, edits: &[(String, Option<String>)]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (k, v) in edits {
        let prefix = format!("{k}=");
        lines.retain(|l| !l.starts_with(&prefix));
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
            lines.push(format!("{k}={v}"));
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// The choices cache read again from the file: a save that did not reach it must not seem to hold until the next start.
#[cfg(feature = "brick")]
pub fn reload_cache() {
    let cfg = Arc::new(saved_choices());
    *CHOICES.write().unwrap_or_else(|e| e.into_inner()) = Some(cfg);
}

/// Whether this host writes system.cfg itself (`write_system_cfg_brick`) rather than through ROCKNIX's shell functions:
/// the Brick, BaseOS and PaperPlaneOS cards have no `/etc/profile.d/001-functions`, so the shell writer ends with status 2 there and a
/// choice would live only in the cache until the next start.
#[cfg(feature = "brick")]
pub fn native_writer_here() -> bool {
    crate::card_host::here_or_brick()
}

/// Writes `edits` into `file` with the writer this host takes (`native_writer_here`). Blocking: call it on a thread.
#[cfg(feature = "brick")]
pub fn write_here(edits: &[(String, Option<String>)], file: &Path) -> Result<(), String> {
    if native_writer_here() {
        write_system_cfg_brick(edits, file)
    } else {
        write_system_cfg(edits, None, Some(file), None)
    }
}

/// `write_system_cfg` on a thread of its own, for the UI.
pub fn write_in_background(edits: Vec<(String, Option<String>)>) {
    let _ = background_writer(edits, None);
}

/// [`write_in_background`]'s thread; `functions` as in [`write_system_cfg`].
fn background_writer(edits: Vec<(String, Option<String>)>, functions: Option<PathBuf>) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("system-cfg".into()).spawn(move || {
        let started = std::time::Instant::now();
        // A file only where `POCKETUI_SYSTEM_CFG` names one: else the functions' own J_CONF says where system.cfg is.
        match write_system_cfg(&edits, functions.as_deref(), named_system_cfg().as_deref(), None) {
            Ok(()) => println!("emulator choice: wrote {} system.cfg key(s) in {:?}", edits.len(), started.elapsed()),
            Err(e) => eprintln!("emulator choice: {e}"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn ds_choices_and_per_game_override_do_not_depend_on_the_cards_old_list() {
        let ctx=Ctx {system:"nds",emulators:&[],pocket_core:Some("dsperate"),pocket_cores:crate::ds::CORES,file_ok:true,fell_back:false,default_override:None,rocknix_first:false};
        let choices=choices(&ctx);
        assert!(choices.contains(&Runner::new(POCKET_CORE,"dsperate")));
        assert!(choices.contains(&Runner::new(POCKET_CORE,"melondsds")));
        let cfg=Cfg::parse("nds.emulator=pocket-core\nnds.core=dsperate\nnds[\"Game.nds\"].emulator=pocket-core\nnds[\"Game.nds\"].core=melondsds");
        assert_eq!(resolve(&ctx,&cfg,Some("Game.nds")).runner,Runner::new(POCKET_CORE,"melondsds"));
        assert_eq!(resolve(&ctx,&cfg,Some("Other.nds")).runner,Runner::new(POCKET_CORE,"dsperate"));
    }

    /// RG DS Plus (two screens): a DS game nobody chose a runner for starts in ROCKNIX's DraStic, which plays it over both
    /// screens; pocket-core's DS cores stay in Runs on, and a choice of them is kept. One-screen handhelds as before.
    #[test]
    fn ds_on_two_screens_starts_in_drastic_and_pocket_core_stays_a_choice() {
        let emus = vec![EsEmulator { name: "drastic".into(), cores: vec!["drastic-sa".into()], default_core: Some(0) }];
        let two = crate::hostsys::two_screens_rocknix_first("nds", Some(crate::device::Model::RgDsPlus));
        let ctx = Ctx { system: "nds", emulators: &emus, pocket_core: Some("dsperate"), pocket_cores: crate::ds::CORES, file_ok: true, fell_back: false, default_override: None, rocknix_first: two };
        let none = Cfg::parse("");
        assert_eq!(resolve(&ctx, &none, Some("Game.nds")).runner, Runner::new("drastic", "drastic-sa"));
        assert!(choices(&ctx).contains(&Runner::new(POCKET_CORE, "dsperate")), "still a choice");
        let chosen = Cfg::parse("nds.emulator=pocket-core\nnds.core=dsperate");
        assert_eq!(resolve(&ctx, &chosen, Some("Game.nds")).runner, Runner::new(POCKET_CORE, "dsperate"));
        let one = Ctx { rocknix_first: crate::hostsys::two_screens_rocknix_first("nds", Some(crate::device::Model::MiniV2)), ..ctx };
        assert_eq!(resolve(&one, &none, Some("Game.nds")).runner, Runner::new(POCKET_CORE, "dsperate"), "one screen: as before");
    }

    #[test]
    fn jeanne_boots_with_standalone_by_default_but_keeps_explicit_runner_choices() {
        let emus = vec![EsEmulator { name: "ppsspp".into(), cores: vec!["ppsspp-sa".into()], default_core: Some(0) },
                        EsEmulator { name: "retroarch".into(), cores: vec!["ppsspp".into()], default_core: None }];
        let c = ctx("psp", &emus, Some("ppsspp"));
        for file in ["Jeanne d'Arc (USA).chd", "Jeanne d’Arc.iso", "Jeanne_d_Arc.cso", "UCUS-98700.chd"] {
            assert_eq!(resolve(&c, &Cfg::default(), Some(file)).runner, Runner::new("ppsspp", "ppsspp-sa"));
        }
        for file in ["Valkyria Chronicles II.chd", "NotJeanne d'Arc.chd", "UCUS987000.iso"] {
            assert_eq!(resolve(&c, &Cfg::default(), Some(file)).runner, Runner::new(POCKET_CORE, "ppsspp"));
        }
        let file = "Jeanne d'Arc (USA).chd";
        assert_eq!(resolve(&c, &Cfg::parse("psp.emulator=pocket-core"), Some(file)).from, From::Console);
        let cfg = Cfg::parse("psp[\"Jeanne d'Arc (USA).chd\"].emulator=retroarch\npsp[\"Jeanne d'Arc (USA).chd\"].core=ppsspp");
        assert_eq!(resolve(&c, &cfg, Some(file)).runner, Runner::new("retroarch", "ppsspp"));
        assert_eq!(resolve(&ctx("gba", &emus, Some("mgba")), &Cfg::default(), Some(file)).runner, Runner::new(POCKET_CORE, "mgba"));
        assert_eq!(resolve(&ctx("psp", &emus[1..], Some("ppsspp")), &Cfg::default(), Some(file)).runner, Runner::new(POCKET_CORE, "ppsspp"));
    }

    /// 0.8.1: PSP built in on the H700 and RK3566 handhelds too. There (`hostsys::route_on` with the small chip, not
    /// `rocknix_first`) a PSP game nobody chose a runner for starts in pocket-core; standalone PPSSPP is still offered, and a
    /// console or game set to it (or to RetroArch's PPSSPP) keeps it: only the default moved.
    #[test]
    fn psp_on_a_small_chip_defaults_to_pocket_core_and_keeps_a_chosen_standalone() {
        let emus = vec![EsEmulator { name: "ppsspp".into(), cores: vec!["ppsspp-sa".into()], default_core: Some(0) },
                        EsEmulator { name: "retroarch".into(), cores: vec!["ppsspp".into()], default_core: None }];
        let small = crate::hostsys::route_on("psp", Path::new("/nonexistent/bios"), true);
        let c = ctx("psp", &emus, small);
        let fresh = resolve(&c, &Cfg::default(), Some("Lumines (USA).iso"));
        assert_eq!((fresh.runner, fresh.from), (Runner::new(POCKET_CORE, "ppsspp"), From::Default));
        assert!(choices(&c).contains(&Runner::new("ppsspp", "ppsspp-sa")), "standalone stays in Runs on");
        let console = Cfg::parse("psp.emulator=ppsspp\npsp.core=ppsspp-sa");
        let kept = resolve(&c, &console, Some("Lumines (USA).iso"));
        assert_eq!((kept.runner, kept.from), (Runner::new("ppsspp", "ppsspp-sa"), From::Console));
        assert_eq!(dropped_choice(&c, &console, Some("Lumines (USA).iso")), None, "no swap note: it plays what was chosen");
        let game = Cfg::parse("psp[\"Lumines (USA).iso\"].emulator=retroarch\npsp[\"Lumines (USA).iso\"].core=ppsspp");
        assert_eq!(resolve(&c, &game, Some("Lumines (USA).iso")).runner, Runner::new("retroarch", "ppsspp"));
        assert_eq!(resolve(&c, &game, Some("Other.iso")).runner, Runner::new(POCKET_CORE, "ppsspp"), "the other games stay built in");
        assert_eq!(resolve(&c, &Cfg::default(), Some("Jeanne d'Arc (USA).chd")).runner, Runner::new("ppsspp", "ppsspp-sa"), "Jeanne's movie");
    }

    /// 0.8.1 (30.11.2026): on the RK3326 (R36S, `hostsys::rocknix_first`) a PSP game nobody chose a runner for
    /// starts in standalone PPSSPP (also after Restore defaults, which clears the saved keys); pocket-core stays in Runs on, and a game or console set
    /// to it plays built in. The H700 and RK3566 keep the built-in default (the test above).
    #[test]
    fn psp_on_the_r36s_defaults_to_standalone_and_keeps_pocket_core_a_choice() {
        let emus = vec![EsEmulator { name: "ppsspp".into(), cores: vec!["ppsspp-sa".into()], default_core: Some(0) },
                        EsEmulator { name: "retroarch".into(), cores: vec!["ppsspp".into()], default_core: None }];
        let routed = crate::hostsys::route_on("psp", Path::new("/nonexistent/bios"), true);
        let r36s = crate::device::Model::Rk3326(&crate::device_model::RK3326_BOARDS[0]);
        let c = Ctx { rocknix_first: crate::hostsys::rocknix_first_on("psp", Some(r36s)), ..ctx("psp", &emus, routed) };
        let sa = Runner::new("ppsspp", "ppsspp-sa");
        let fresh = resolve(&c, &Cfg::default(), Some("Lumines (USA).iso"));
        assert_eq!((fresh.runner, fresh.from), (sa.clone(), From::Default));
        assert_eq!(resolve(&c, &Cfg::default(), None).runner, sa, "the console as a whole");
        assert_eq!(system_default(&c), sa, "the system default (Restore defaults clears the keys: the resolve above)");
        let offered = choices(&c);
        assert!(offered.contains(&Runner::new(POCKET_CORE, "ppsspp")) && offered.contains(&sa), "Runs on offers both: {offered:?}");
        let console = Cfg::parse("psp.emulator=pocket-core\npsp.core=ppsspp");
        let kept = resolve(&c, &console, Some("Lumines (USA).iso"));
        assert_eq!((kept.runner, kept.from), (Runner::new(POCKET_CORE, "ppsspp"), From::Console), "a saved built-in choice wins");
        assert_eq!(dropped_choice(&c, &console, Some("Lumines (USA).iso")), None);
        let game = Cfg::parse("psp[\"Lumines (USA).iso\"].emulator=pocket-core");
        assert_eq!(resolve(&c, &game, Some("Lumines (USA).iso")).runner, Runner::new(POCKET_CORE, "ppsspp"));
        assert_eq!(resolve(&c, &game, Some("Other.iso")).runner, sa, "the other games keep the default");
        let failed = Ctx { fell_back: true, ..c };
        assert_eq!(resolve(&failed, &Cfg::default(), Some("Lumines (USA).iso")).from, From::Default, "no fallback note: standalone was the default");
    }

    /// es_systems.cfg as ROCKNIX 20261001 generates it for the Mini V2 (SM8250), three systems.
    const ES_SYSTEMS: &str = r#"<systemList>
  <system><name>gba</name><emulators>
    <emulator name="retroarch"><cores><core default="true">mgba</core><core>vbam</core><core>vba_next</core><core>beetle_gba</core><core>skyemu</core><core>gpsp</core></cores></emulator>
    <emulator name="nanoboyadvance"><cores><core>nanoboyadvance-sa</core></cores></emulator>
    <emulator name="mednafen"><cores><core>gba</core></cores></emulator>
    <emulator name="skyemu"><cores><core>skyemu-sa</core></cores></emulator>
  </emulators></system>
  <system><name>nds</name><emulators>
    <emulator name="melonds"><cores><core default="true">melonds-sa</core></cores></emulator>
    <emulator name="drastic"><cores><core>drastic-sa</core></cores></emulator>
    <emulator name="retroarch"><cores><core>melonds</core><core>melondsds</core><core>desmume</core></cores></emulator>
  </emulators></system>
  <system><name>gamecube</name><emulators>
    <emulator name="dolphin"><cores><core default="true">dolphin-sa-gc</core><core>dolphin-qt-gc</core></cores></emulator>
    <emulator name="retroarch"><cores><core>dolphin</core></cores></emulator>
  </emulators></system>
</systemList>"#;

    fn emulators(system: &str) -> Vec<EsEmulator> {
        let doc = roxmltree::Document::parse(ES_SYSTEMS).unwrap();
        let node = doc
            .descendants()
            .find(|n| n.has_tag_name("system") && n.children().any(|c| c.has_tag_name("name") && c.text() == Some(system)))
            .unwrap();
        parse_emulators(node)
    }

    fn ctx<'a>(system: &'a str, emus: &'a [EsEmulator], pocket: Option<&'a str>) -> Ctx<'a> {
        Ctx {
            system,
            emulators: emus,
            pocket_core: pocket,
            pocket_cores: &[],
            file_ok: true,
            fell_back: false,
            default_override: None,
            rocknix_first: false,
        }
    }

    fn run(r: &Resolved) -> (&str, &str, From) {
        (r.runner.emulator.as_str(), r.runner.core.as_str(), r.from)
    }

    #[test]
    fn es_systems_lists_are_read_with_their_defaults() {
        let gba = emulators("gba");
        assert_eq!(gba.len(), 4);
        assert_eq!(gba[0].cores.len(), 6);
        assert_eq!(es_default(&gba), Some(Runner::new("retroarch", "mgba")));
        // The default emulator is the one with a default core, not the first (NDS: standalone melonDS).
        assert_eq!(es_default(&emulators("nds")), Some(Runner::new("melonds", "melonds-sa")));
        assert_eq!(es_pairs(&emulators("nds")).len(), 5);
        assert_eq!(es_default(&[]), None);
    }

    // ROCKNIX H700: the Brick lists gpSP/mGBA in its own es_systems.cfg (`pocket_cores_listed_in_es_systems_are_choices_once_each`).
    #[cfg(not(feature = "brick"))]
    #[test]
    fn h700_gba_stays_in_our_player_with_both_cores_and_honours_saved_choices() {
        let gba = emulators("gba");
        let c = Ctx { pocket_cores: crate::h700_gba::CORES, ..ctx("gba", &gba, Some("gpsp")) };
        assert_eq!(resolve(&c, &Cfg::default(), Some("Alien Hominid.gba")).runner, Runner::new(POCKET_CORE, "gpsp"));
        for core in ["mgba", "gpsp"] {
            assert!(choices(&c).contains(&Runner::new(POCKET_CORE, core)));
            let cfg = Cfg::parse(&format!("gba.emulator=pocket-core\ngba.core={core}"));
            assert_eq!(run(&resolve(&c, &cfg, Some("Alien Hominid.gba"))), (POCKET_CORE, core, From::Console));
            let cfg = Cfg::parse(&format!("gba.emulator=pocket-core\ngba.core=gpsp\ngba[\"Alien Hominid.gba\"].emulator=pocket-core\ngba[\"Alien Hominid.gba\"].core={core}"));
            assert_eq!(run(&resolve(&c, &cfg, Some("Alien Hominid.gba"))), (POCKET_CORE, core, From::Game));
        }
        let legacy = Ctx { pocket_core: Some("mgba"), ..c };
        assert_eq!(resolve(&legacy, &Cfg::default(), Some("Alien Hominid.gba")).runner, Runner::new(POCKET_CORE, "mgba"));
        let cfg = Cfg::parse("gba.emulator=retroarch\ngba.core=mgba");
        assert_eq!(run(&resolve(&legacy, &cfg, Some("Alien Hominid.gba"))), ("retroarch", "mgba", From::Console));
    }

    /// 01.12.2026: armGBA is a choice beside the usual core, for a console or for one game; a saved armGBA on a
    /// handheld without it is named at the start (`swap_note`), never dropped quietly. 05.12.2026 ("armGBA ok"): it
    /// is the Game Boy Advance default where the handheld says so (`h700_gba::armgba_default`, the Brick), and gpSP and
    /// mGBA stay choices there; the other handhelds keep their usual core until measured.
    #[test]
    fn armgba_is_a_choice_beside_the_usual_core_and_the_gba_default_where_the_handheld_says_so() {
        const NONE: &[&str] = &[];
        for (system, usual, extra) in [("gba", "mgba", NONE), ("gba", "gpsp", crate::h700_gba::CORES), ("gb", "gambatte", NONE), ("gbc", "gambatte", NONE)] {
            // The fixture lists GBA's ROCKNIX emulators; the Game Boy ones don't change pocket-core's list.
            let emus = if system == "gba" { emulators(system) } else { Vec::new() };
            let c = Ctx { pocket_cores: crate::armgba::with_armgba(extra), ..ctx(system, &emus, Some(usual)) };
            let (game, other) = ("Game.gba", "Other.gba");
            assert_eq!(run(&resolve(&c, &Cfg::default(), Some(game))), (POCKET_CORE, usual, From::Default), "{system}: the default stays");
            assert!(choices(&c).contains(&Runner::new(POCKET_CORE, "armgba")), "{system}");
            assert!(choices(&c).contains(&Runner::new(POCKET_CORE, usual)), "{system}");
            let cfg = Cfg::parse(&format!("{system}.emulator=pocket-core\n{system}.core=armgba\n"));
            assert_eq!(run(&resolve(&c, &cfg, Some(game))), (POCKET_CORE, "armgba", From::Console), "{system}");
            let cfg = Cfg::parse(&format!("{system}[\"{game}\"].emulator=pocket-core\n{system}[\"{game}\"].core=armgba\n"));
            assert_eq!(run(&resolve(&c, &cfg, Some(game))), (POCKET_CORE, "armgba", From::Game), "{system}");
            assert_eq!(run(&resolve(&c, &cfg, Some(other))), (POCKET_CORE, usual, From::Default), "{system}: the other games stay");
            assert_eq!(dropped_choice(&c, &cfg, Some(game)), None);
        }
        assert_eq!(label(&Runner::new(POCKET_CORE, "armgba"), &[]), "pocket-core · armGBA");
        assert!(note(&Runner::new(POCKET_CORE, "armgba"), "gba").contains("in-game saves are shared"));
        let gba = emulators("gba");
        let without = ctx("gba", &gba, Some("mgba"));
        let cfg = Cfg::parse("gba[\"Game.gba\"].emulator=pocket-core\ngba[\"Game.gba\"].core=armgba\n");
        assert_eq!(resolve(&without, &cfg, Some("Game.gba")).runner, Runner::new(POCKET_CORE, "mgba"));
        assert_eq!(dropped_choice(&without, &cfg, Some("Game.gba")), Some(Dropped::Core("armgba".into())));
        assert!(!choices(&without).contains(&Runner::new(POCKET_CORE, "armgba")));
        // The Brick: armGBA the default, gpSP and mGBA (its card's cores) chosen for the console or a game.
        let brick = Ctx { pocket_cores: crate::armgba::with_armgba(crate::h700_gba::CORES), ..ctx("gba", &gba, Some("armgba")) };
        assert_eq!(run(&resolve(&brick, &Cfg::default(), Some("Game.gba"))), (POCKET_CORE, "armgba", From::Default));
        for core in ["gpsp", "mgba"] {
            assert!(choices(&brick).contains(&Runner::new(POCKET_CORE, core)), "{core}");
            let cfg = Cfg::parse(&format!("gba[\"Game.gba\"].emulator=pocket-core\ngba[\"Game.gba\"].core={core}\n"));
            assert_eq!(run(&resolve(&brick, &cfg, Some("Game.gba"))), (POCKET_CORE, core, From::Game), "{core}");
            assert_eq!(dropped_choice(&brick, &cfg, Some("Game.gba")), None, "{core}");
        }
    }

    /// 25.11.2026 (Xbox to xemu for months, AUDIT-071): every saved choice the resolver passes over is named, so the start
    /// can say so (`swap_note`); a choice it honours, or none at all, says nothing.
    #[cfg(not(feature = "brick"))]
    #[test]
    fn a_saved_choice_the_resolver_passes_over_is_named() {
        let gba = emulators("gba");
        let game = "Alien Hominid.gba";
        let g = |k: &str, v: &str| format!("gba[\"{game}\"].{k}={v}");
        // An H700 without pocket-ui's gpSP: pocket-core plays mGBA only, a saved gpSP goes.
        let no_gpsp = ctx("gba", &gba, Some("mgba"));
        let cfg = Cfg::parse("gba.emulator=pocket-core\ngba.core=gpsp");
        assert_eq!(resolve(&no_gpsp, &cfg, Some(game)).runner, Runner::new(POCKET_CORE, "mgba"));
        assert_eq!(dropped_choice(&no_gpsp, &cfg, Some(game)), Some(Dropped::Core("gpsp".into())));
        let with_gpsp = Ctx { pocket_cores: crate::h700_gba::CORES, ..ctx("gba", &gba, Some("gpsp")) };
        assert_eq!(dropped_choice(&with_gpsp, &cfg, Some(game)), None, "honoured");
        // An emulator es_systems.cfg doesn't list (any more): the console's default plays.
        let cfg = Cfg::parse(&g("emulator", "gone-emu"));
        assert_eq!(dropped_choice(&no_gpsp, &cfg, Some(game)), Some(Dropped::Emulator("gone-emu".into())));
        // A core the chosen emulator doesn't have: its own default core.
        let cfg = Cfg::parse("gba.emulator=retroarch\ngba.core=nonesuch");
        assert_eq!(resolve(&no_gpsp, &cfg, Some(game)).runner, Runner::new("retroarch", "mgba"));
        assert_eq!(dropped_choice(&no_gpsp, &cfg, Some(game)), Some(Dropped::Core("nonesuch".into())));
        // pocket-core chosen, but not installed (no program): RetroArch plays.
        let cfg = Cfg::parse("gba.emulator=pocket-core");
        assert_eq!(dropped_choice(&ctx("gba", &gba, None), &cfg, Some(game)), Some(Dropped::Emulator(POCKET_CORE.into())));
        // pocket-core chosen for a file it doesn't open.
        let rar = Ctx { file_ok: false, ..ctx("gba", &gba, Some("mgba")) };
        assert_eq!(resolve(&rar, &cfg, Some("Zelda.RAR")).runner, Runner::new("retroarch", "mgba"));
        assert_eq!(dropped_choice(&rar, &cfg, Some("Zelda.RAR")), Some(Dropped::FileType("rar".into())));
        assert_eq!(dropped_choice(&rar, &Cfg::default(), Some("Zelda.RAR")), None, "nobody chose pocket-core: its file types are the route");
        // A failed start passed over it: `fallback::notice` says that, not this.
        let fell = Ctx { fell_back: true, ..ctx("gba", &gba, Some("mgba")) };
        assert_eq!(dropped_choice(&fell, &cfg, Some(game)), None);
        // The game's choice counts first: valid there, the console's broken one doesn't matter; broken there, it is named.
        let cfg = Cfg::parse(&format!("{}\ngba.emulator=gone-emu", g("emulator", "retroarch")));
        assert_eq!(dropped_choice(&no_gpsp, &cfg, Some(game)), None);
        let cfg = Cfg::parse(&format!("{}\ngba.emulator=retroarch", g("emulator", "gone-emu")));
        assert_eq!(resolve(&no_gpsp, &cfg, Some(game)).from, From::Console);
        assert_eq!(dropped_choice(&no_gpsp, &cfg, Some(game)), Some(Dropped::Emulator("gone-emu".into())));
        assert_eq!(dropped_choice(&no_gpsp, &Cfg::default(), Some(game)), None, "nothing chosen");
        assert_eq!(dropped_choice(&no_gpsp, &Cfg::parse("gba.emulator=auto"), Some(game)), None, "auto is nothing chosen");
    }

    #[test]
    fn nothing_chosen_is_pocket_core_where_it_hosts_else_rocknix_default() {
        let gba = emulators("gba");
        let cfg = Cfg::default();
        assert_eq!(
            run(&resolve(&ctx("gba", &gba, Some("mgba")), &cfg, Some("Zelda.gba"))),
            ("pocket-core", "mgba", From::Default)
        );
        assert_eq!(
            run(&resolve(&ctx("gba", &gba, None), &cfg, Some("Zelda.gba"))),
            ("retroarch", "mgba", From::Default)
        );
        // A file type pocket-core's core doesn't open.
        let c = Ctx {
            file_ok: false,
            ..ctx("gba", &gba, Some("mgba"))
        };
        assert_eq!(run(&resolve(&c, &cfg, Some("Zelda.rar"))), ("retroarch", "mgba", From::Default));
        // PICO-8 without the official binary: RetroArch's fake08 stands in for the default.
        let pico = vec![
            EsEmulator {
                name: "pico-8".into(),
                cores: vec!["pico8".into()],
                default_core: Some(0),
            },
            EsEmulator {
                name: "retroarch".into(),
                cores: vec!["fake08".into()],
                default_core: None,
            },
        ];
        let c = Ctx {
            default_override: Some(("retroarch", "fake08")),
            ..ctx("pico-8", &pico, None)
        };
        assert_eq!(run(&resolve(&c, &cfg, Some("cart.p8"))), ("retroarch", "fake08", From::Default));
    }

    #[test]
    fn a_choice_made_in_emulationstation_is_honoured() {
        let gba = emulators("gba");
        let c = ctx("gba", &gba, Some("mgba"));
        // What ES's "Per system advanced configuration" writes.
        let cfg = Cfg::parse("gba.emulator=retroarch\ngba.core=gpsp\n");
        assert_eq!(run(&resolve(&c, &cfg, Some("Zelda.gba"))), ("retroarch", "gpsp", From::Console));
        assert_eq!(
            run(&resolve(&c, &cfg, None)),
            ("retroarch", "gpsp", From::Console),
            "the console page says so too"
        );
        // And its game options, for one game (the file name, = and # taken out).
        let cfg = Cfg::parse("gba.emulator=retroarch\ngba.core=gpsp\ngba[\"Metroid 1 (USA).gba\"].emulator=mednafen\ngba[\"Metroid 1 (USA).gba\"].core=gba\n");
        assert_eq!(run(&resolve(&c, &cfg, Some("Metroid #1 (USA).gba"))), ("mednafen", "gba", From::Game));
        assert_eq!(run(&resolve(&c, &cfg, Some("Other.gba"))), ("retroarch", "gpsp", From::Console));
        assert_eq!(game_config_name("gba", "A=B #2.gba"), "gba[\"AB 2.gba\"]");
        // AUTO is no line; a stray "auto" is no choice either.
        let cfg = Cfg::parse("gba.emulator=auto\ngba.core=auto\n");
        assert_eq!(run(&resolve(&c, &cfg, Some("Zelda.gba"))).2, From::Default);
    }

    #[test]
    fn choices_are_checked_like_es_checks_them() {
        let gba = emulators("gba");
        let c = ctx("gba", &gba, Some("mgba"));
        let r = |cfg: &str| {
            run(&resolve(&c, &Cfg::parse(cfg), Some("Zelda.gba"))).0.to_string() + "/" + &resolve(&c, &Cfg::parse(cfg), Some("Zelda.gba")).runner.core
        };
        assert_eq!(r("gba.emulator=retroarch\n"), "retroarch/mgba", "an emulator without a core: its default core");
        assert_eq!(
            r("gba.emulator=retroarch\ngba.core=nosuchcore\n"),
            "retroarch/mgba",
            "a core it doesn't have: its default"
        );
        assert_eq!(r("gba.core=vbam\n"), "retroarch/vbam", "a core alone: under the default emulator (ES getCore)");
        assert_eq!(
            r("gba.core=nanoboyadvance-sa\n"),
            "pocket-core/mgba",
            "not a core of the default emulator: nothing chosen"
        );
        assert_eq!(
            r("gba.emulator=nosuchemulator\ngba.core=x\n"),
            "pocket-core/mgba",
            "a name es_systems.cfg doesn't list: ignored, as ES does"
        );
        assert_eq!(r("gba.emulator=skyemu\n"), "skyemu/skyemu-sa");
        // A game naming only an emulator gets that emulator's default core (ES would pair it with the console's).
        assert_eq!(
            r("gba.emulator=retroarch\ngba.core=vbam\ngba[\"Zelda.gba\"].emulator=mednafen\n"),
            "mednafen/gba"
        );
        // A game naming only a core: under the console's emulator.
        assert_eq!(r("gba.emulator=retroarch\ngba.core=vbam\ngba[\"Zelda.gba\"].core=gpsp\n"), "retroarch/gpsp");
        // `.cores` is ROCKNIX's CPU-core key, not a choice.
        assert_eq!(Cfg::choices_only("gba.cores=big\ngba.core=vbam\n").choice_lines(), ["gba.core=vbam"]);
    }

    #[cfg(feature = "brick")]
    #[test]
    fn pocket_cores_listed_in_es_systems_are_choices_once_each() {
        // The TrimUI Brick card's es_systems.cfg: pocket-core with gpSP (its default) and mGBA for GBA.
        let doc = roxmltree::Document::parse(r#"<systemList><system><name>gba</name><emulators><emulator name="pocket-core"><cores><core default="true">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>"#).unwrap();
        let emus = parse_emulators(doc.descendants().find(|n| n.has_tag_name("system")).unwrap());
        let c = Ctx { system: "gba", emulators: &emus, pocket_core: Some("gpsp"), pocket_cores: &[], file_ok: true, fell_back: false, default_override: None, rocknix_first: false };
        assert_eq!(choices(&c), [Runner::new(POCKET_CORE, "gpsp"), Runner::new(POCKET_CORE, "mgba")]);
        let cfg = Cfg::parse("gba[\"Monomyth.gba\"].emulator=pocket-core\ngba[\"Monomyth.gba\"].core=mgba\n");
        assert_eq!(resolve(&c, &cfg, Some("Monomyth.gba")).runner, Runner::new(POCKET_CORE, "mgba"), "a game set to mGBA starts with it");
        assert_eq!(resolve(&c, &cfg, Some("Other.gba")).runner, Runner::new(POCKET_CORE, "gpsp"), "the others stay with gpSP");
    }

    #[test]
    fn pocket_core_choices_follow_what_pocket_core_can_take() {
        let gba = emulators("gba");
        let cfg = Cfg::parse("gba.emulator=retroarch\ngba.core=vbam\ngba[\"Zelda.gba\"].emulator=pocket-core\ngba[\"Zelda.gba\"].core=mgba\n");
        let c = ctx("gba", &gba, Some("mgba"));
        assert_eq!(
            run(&resolve(&c, &cfg, Some("Zelda.gba"))),
            ("pocket-core", "mgba", From::Game),
            "one game on pocket-core, the console on RetroArch"
        );
        assert_eq!(run(&resolve(&c, &cfg, Some("Other.gba"))), ("retroarch", "vbam", From::Console));
        // The game's pocket-core can't take the file: the console's choice.
        let z = Ctx {
            file_ok: false,
            ..ctx("gba", &gba, Some("mgba"))
        };
        assert_eq!(run(&resolve(&z, &cfg, Some("Zelda.gba"))), ("retroarch", "vbam", From::Console));
        // pocket-core not installed (or the system not hosted): a pocket-core line means nothing.
        let none = ctx("gba", &gba, None);
        assert_eq!(run(&resolve(&none, &cfg, Some("Zelda.gba"))), ("retroarch", "vbam", From::Console));
        // pocket-core couldn't start the game before: the next level down, said as such.
        let fb = Ctx {
            fell_back: true,
            ..ctx("gba", &gba, Some("mgba"))
        };
        assert_eq!(run(&resolve(&fb, &Cfg::default(), Some("Zelda.gba"))), ("retroarch", "mgba", From::Fallback));
        let console_pc = Cfg::parse("gba.emulator=pocket-core\ngba.core=mgba\n");
        assert_eq!(run(&resolve(&fb, &console_pc, Some("Zelda.gba"))), ("retroarch", "mgba", From::Fallback));
        assert_eq!(
            run(&resolve(&fb, &cfg, Some("Zelda.gba"))),
            ("retroarch", "vbam", From::Console),
            "a RetroArch choice stays one"
        );
        // What can be picked: pocket-core first (not for a file it can't take), then es_systems.cfg's pairs.
        let list = choices(&c);
        assert_eq!(list[0], Runner::new("pocket-core", "mgba"));
        assert_eq!(list.len(), 1 + 6 + 3);
        assert_eq!(choices(&z).len(), 9);
    }

    #[test]
    fn resolving_costs_microseconds() {
        // The launch path resolves once per start; it must not cost the start anything measurable (< 1 ms).
        let gba = emulators("gba");
        let mut text = String::new();
        for i in 0..300 {
            text.push_str(&format!("sys{i}.emulator=retroarch\nsys{i}.core=x\ngba[\"Game {i}.gba\"].core=vbam\n"));
        }
        let cfg = Cfg::choices_only(&text);
        let c = ctx("gba", &gba, Some("mgba"));
        let started = crate::testutil::clock::CpuInstant::now();
        for i in 0..1000 {
            let _ = resolve(&c, &cfg, Some(&format!("Game {i}.gba")));
        }
        let each = started.elapsed() / 1000;
        assert!(each < std::time::Duration::from_micros(200), "{each:?} per resolve");
    }

    #[test]
    fn installed_looks_where_runemu_looks() {
        let have = |paths: &'static [&'static str]| move |p: &Path| paths.iter().any(|x| Path::new(x) == p);
        let fs = have(&[
            "/usr/lib/libretro/mgba_libretro.so",
            "/storage/cores/vbam_libretro.so",
            "/usr/bin/start_melonds.sh",
            "/usr/bin/start_mednafen.sh",
            "/usr/bin/start_flycast.sh",
            "/usr/bin/start_dolphin_gc.sh",
            "/usr/bin/start_x64sc.sh",
        ]);
        assert!(installed(&Runner::new("retroarch", "mgba"), "gba", fs));
        assert!(installed(&Runner::new("retroarch", "vbam"), "gba", fs), "a core the player added");
        assert!(!installed(&Runner::new("retroarch", "gpsp"), "gba", fs));
        assert!(installed(&Runner::new("melonds", "melonds-sa"), "nds", fs), "start_<core without -sa>.sh");
        assert!(!installed(&Runner::new("drastic", "drastic-sa"), "nds", fs));
        assert!(installed(&Runner::new("mednafen", "gba"), "gba", fs));
        assert!(installed(&Runner::new("flycast", "flycast2022-sa"), "dreamcast", fs), "AURKNIX flycast2022-sa uses start_flycast.sh");
        assert!(!installed(&Runner::new("flycast", "flycast_other-sa"), "dreamcast", fs), "other flycast core names keep core-derived lookup");
        let aurknix = |p: &Path| ["/usr/bin/start_flycast.sh", "/usr/bin/flycast2022"].iter().any(|f| p == Path::new(f));
        assert!(rocknix_external_ready(&Runner::new("flycast", "flycast2022-sa"), "dreamcast", aurknix), "AURKNIX: launcher and flycast2022");
        let no_program = |p: &Path| p == Path::new("/usr/bin/start_flycast.sh");
        assert!(!rocknix_external_ready(&Runner::new("flycast", "flycast2022-sa"), "dreamcast", no_program), "the launcher alone is not enough");
        assert!(
            installed(&Runner::new("dolphin", "dolphin-qt-gc"), "gamecube", fs),
            "GameCube: Dolphin's own script"
        );
        assert!(installed(&Runner::new("vicesa", "x64sc"), "c64", fs));
        assert!(installed(&Runner::new("pocket-core", "mgba"), "gba", fs));
    }

    #[test]
    fn missing_standalone_program_does_not_count_as_installed_when_its_script_remains() {
        for (system, emulator, core, script, binary) in [
            ("ps2", "armsx2", "armsx2-sa", "start_armsx2.sh", "/usr/share/armsx2-sa/armsx2-qt"),
            ("gamecube", "dolphin", "dolphin-qt-gc", "start_dolphin_gc.sh", "/usr/bin/dolphin-emu"),
            ("wii", "dolphin", "dolphin-sa-wii", "start_dolphin_wii.sh", "/usr/bin/dolphin-emu-nogui"),
            ("3ds", "azahar", "azahar-sa", "start_azahar.sh", "/usr/bin/azahar"),
            ("psp", "ppsspp", "ppsspp-sa", "start_ppsspp.sh", "/usr/bin/ppsspp"),
            ("xbox", "xemu", "xemu-sa", "start_xemu.sh", "/usr/bin/xemu"),
        ] {
            let runner = Runner::new(emulator, core);
            let script = Path::new("/usr/bin").join(script);
            let binary = Path::new(binary);
            assert!(rocknix_external_ready(&runner, system, |p| p == script || p == binary), "{system}");
            assert!(!rocknix_external_ready(&runner, system, |p| p == script), "{system}: missing program");
            assert!(!rocknix_external_ready(&runner, system, |p| p == binary), "{system}: missing launcher");
        }
    }

    #[test]
    fn labels_say_what_will_run() {
        let gc = emulators("gamecube");
        assert_eq!(label(&Runner::new("pocket-core", "mgba"), &[]), "pocket-core · mGBA");
        assert_eq!(label(&Runner::new("retroarch", "gpsp"), &[]), "RetroArch · gpSP");
        assert_eq!(label(&Runner::new("ppsspp", "ppsspp-sa"), &[]), "Standalone · PPSSPP");
        assert_eq!(label(&Runner::new("dolphin", "dolphin-qt-gc"), &gc), "Standalone · Dolphin (Qt)");
        assert_eq!(label(&Runner::new("dolphin", "dolphin-sa-gc"), &gc), "Standalone · Dolphin (dolphin-sa-gc)");
        assert_eq!(label(&Runner::new("retroarch", "bsnes2014_balanced"), &[]), "RetroArch · bsnes 2014 Balanced");
        assert_eq!(label(&Runner::new("retroarch", "some_new_core"), &[]), "RetroArch · some new core");
        assert!(note(&Runner::new("dolphin", "dolphin-sa-gc"), "gamecube").contains("pocket-ui's Save, Load, Options"));
        assert!(note(&Runner::new("ppsspp", "ppsspp-sa"), "psp").contains("with its own saves"));
        assert!(note(&Runner::new("retroarch", "mgba"), "gba").contains("no pocket-ui slots, Options"));
        // What the Runs on page says is what the pause menu does: no slots for ScummVM, one for Azahar (`pause_saves`).
        assert!(note(&Runner::new(POCKET_CORE, "scummvm"), "scummvm").contains("No save states"));
        assert!(!note(&Runner::new(POCKET_CORE, "scummvm"), "scummvm").contains("eight save slots"));
        assert!(note(&Runner::new(POCKET_CORE, "gambatte"), "gb").contains("eight save slots"));
    }

    #[test]
    fn retroarch_values_are_read_like_get_setting() {
        let cfg = Cfg::parse("global.ratio=core\ngba.ratio=3/2\ngba[\"Zelda.gba\"].ratio=16/9\nsystem.integerscale=1\nrewind=1\nglobal.rewind=0\n");
        let s = |k: &str| RA_SETTINGS.iter().find(|s| s.key == k).unwrap();
        assert_eq!(effective_value(&cfg, "gba", Some("Zelda.gba"), s("ratio")), "16/9");
        assert_eq!(effective_value(&cfg, "gba", Some("Other.gba"), s("ratio")), "3/2");
        assert_eq!(effective_value(&cfg, "snes", None, s("ratio")), "core");
        assert_eq!(effective_value(&cfg, "gba", None, s("integerscale")), "1", "system.<key> before global.");
        assert_eq!(effective_value(&cfg, "gba", None, s("rewind")), "1", "<key> before global.");
        assert_eq!(effective_value(&cfg, "gba", None, s("smooth")), "0", "unset: what setsettings.sh ends up with");
        assert_eq!(s("ratio").value_label("8/7"), "8:7", "a ratio set in ES");
        assert_eq!(s("shaderset").value_label("crt/crt-geom.slangp"), "crt-geom");
        assert!(!s("rewind").applies("n64") && s("rewind").applies("segacd"));
        assert!(!s("runahead").applies("saturn"));
    }

    #[test]
    fn shader_presets_are_found_by_name() {
        let root = TestDir::new("shaders");
        for f in [
            "crt/crt-geom.slangp",
            "crt/shaders/crt-geom/crt-geom.slangp",
            "handheld/lcd-grid-v2.slangp",
            "crt/crt-royale.slangp",
            "zfast_crt_standard.glslp",
            "misc/readme.txt",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        assert_eq!(scan_shaders(&root, &["slangp"]), ["crt/crt-geom.slangp", "handheld/lcd-grid-v2.slangp"]);
        assert_eq!(
            scan_shaders(&root, &["slangp", "glslp"]),
            ["zfast_crt_standard.glslp", "crt/crt-geom.slangp", "handheld/lcd-grid-v2.slangp"]
        );
    }

    /// A stand-in for ROCKNIX's 001-functions with its `wait_lock` (same lock protocol, test paths).
    // `sync` records its barrier instead of running: with uutils coreutils `sync FILE` is a sync(2) of the
    // whole shared disk and outlasted the writer's 20 s limit under gate load (09.11.).
    const FUNCTIONS_STUB: &str = r#"J_CONF=/nonexistent/system.cfg
J_CONF_LOCK=/nonexistent/lock
sync() { printf '%s\n' "$*" >>"${J_CONF}.synced"; }
wait_lock() {
  while true; do
    if (set -o noclobber; echo "$$" > "${J_CONF_LOCK}") 2>/dev/null; then
      trap 'rc=$?; [ "$(cat "${J_CONF_LOCK}" 2>/dev/null)" = "$$" ] && rm -f "${J_CONF_LOCK}"; exit "${rc}"' INT TERM EXIT
      break
    else
      : > "$J_CONF.waiting"
      sleep 0.01
    fi
  done
}
"#;

    #[test]
    fn system_cfg_round_trip_keeps_everything_else_and_reads_back() {
        let dir = TestDir::new("syscfg");
        let (funcs, file, lock) = (dir.join("001-functions"), dir.join("system.cfg"), dir.join("lock"));
        std::fs::write(&funcs, FUNCTIONS_STUB).unwrap();
        let before = "# a comment\naudio.volume=60\ngba.ratio=3/2\ngba[\"Zelda (USA) [!].gba\"].core=gpsp\ngba[\"Zelda (USA) [!].gba\"].emulator=retroarch\nwifi.enabled=1\n";
        std::fs::write(&file, before).unwrap();
        let game = game_config_name("gba", "Zelda (USA) [!].gba");
        let edits = vec![
            (format!("{game}.core"), Some("vbam".to_string())),
            (format!("{game}.emulator"), Some("retroarch".to_string())),
            ("gba.ratio".to_string(), None),
            ("gba.emulator".to_string(), Some("pocket-core".to_string())),
            ("gba.core".to_string(), Some("mgba".to_string())),
        ];
        write_system_cfg(&edits, Some(&funcs), Some(&file), Some(&lock)).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!lock.exists(), "the lock is released");
        assert_eq!(
            std::fs::read_to_string(dir.join("system.cfg.synced")).unwrap(),
            format!("{} {}\n", file.display(), dir.display()),
            "the file and its folder reach the card before the lock is given back"
        );
        assert_eq!(
            text.matches("].core=").count(),
            1,
            "the per-game line is replaced, not doubled (set_setting's sed would): {text}"
        );
        assert!(
            text.starts_with("# a comment\naudio.volume=60\n") && text.contains("wifi.enabled=1\n"),
            "{text}"
        );
        assert!(!text.contains("gba.ratio"));
        let cfg = Cfg::parse(&text);
        assert_eq!(cfg.get(&format!("{game}.core")), Some("vbam"));
        assert_eq!(cfg.get("gba.emulator"), Some("pocket-core"));
        // ROCKNIX's get_setting (as emu_settings::es_get reads it) and ES (Cfg) agree.
        assert_eq!(
            crate::emu_settings::es_get(&text, "gba", "Zelda (USA) [!].gba", "core").as_deref(),
            Some("vbam")
        );
        // And the cache gets the same edits.
        let mut cached = Cfg::choices_only(before);
        cached.apply(&edits);
        assert_eq!(cached.choice_lines(), Cfg::choices_only(&text).choice_lines());
        // A held lock is waited for, not broken.
        std::fs::write(&lock, "1").unwrap();
        let (l2, f2, fu2) = (lock.clone(), file.clone(), funcs.clone());
        let writer = std::thread::spawn(move || write_system_cfg(&[("x.y".into(), Some("1".into()))], Some(&fu2), Some(&f2), Some(&l2)));
        crate::testutil::clock::wait_for(|| file.with_extension("cfg.waiting").exists(), std::time::Duration::from_secs(20), "writer encountered held lock");
        assert!(
            !std::fs::read_to_string(&file).unwrap().contains("x.y=1"),
            "waits while the lock is someone else's"
        );
        std::fs::remove_file(&lock).unwrap();
        writer.join().unwrap().unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("x.y=1\n"));
        assert!(write_system_cfg(&[("a\nb".into(), Some("1".into()))], Some(&funcs), Some(&file), Some(&lock)).is_err());
    }

    /// `POCKETUI_SYSTEM_CFG` names the file on every path: the first game's start before the preload thread is done
    /// (`cached`) and the shell writer, whose functions name the regular file. That one is neither read nor written.
    #[cfg(feature = "brick")]
    #[test]
    fn the_named_system_cfg_is_the_only_one_read_and_written() {
        const AT: &str = "SYSTEM_CFG_TEST_DIR";
        let dir = TestDir::new("named-syscfg");
        crate::paperplane::check_hosts_with(|cmd, host| {
            let at = dir.join(host);
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("regular.cfg"), "wifi.enabled=1\ngba.emulator=retroarch\ngba.core=vbam\n").unwrap();
            std::fs::write(at.join("named.cfg"), "audio.volume=60\ngba.emulator=pocket-core\ngba.core=gpsp\n").unwrap();
            let stub = FUNCTIONS_STUB.replace("/nonexistent/system.cfg", at.join("regular.cfg").to_str().unwrap()).replace("/nonexistent/lock", at.join("lock").to_str().unwrap());
            std::fs::write(at.join("001-functions"), stub).unwrap();
            cmd.env(AT, &at).env("POCKETUI_SYSTEM_CFG", at.join("named.cfg"));
        }, |host| {
            let at = PathBuf::from(std::env::var_os(AT).unwrap());
            let regular = std::fs::read(at.join("regular.cfg")).unwrap();
            // Nothing was read before in this process.
            assert_eq!(cached().get("gba.core"), Some("gpsp"), "{host}: a cold cache");
            background_writer(vec![("gba.core".into(), Some("mgba".into()))], Some(at.join("001-functions"))).unwrap().join().unwrap();
            assert_eq!(std::fs::read_to_string(at.join("named.cfg")).unwrap(), "audio.volume=60\ngba.emulator=pocket-core\ngba.core=mgba\n", "{host}");
            assert_eq!(std::fs::read(at.join("regular.cfg")).unwrap(), regular, "{host}: the regular file stays");
            reload_cache();
            assert_eq!(cached().get("gba.core"), Some("mgba"), "{host}: read again");
        });
    }

    /// Without `POCKETUI_SYSTEM_CFG` (or with an empty one) the shell writer edits the file ROCKNIX's functions name, wherever that is.
    #[cfg(feature = "brick")]
    #[test]
    fn without_a_named_system_cfg_the_functions_say_which_file() {
        const AT: &str = "SYSTEM_CFG_TEST_DIR";
        let dir = TestDir::new("functions-syscfg");
        for named in [None, Some("")] {
            crate::paperplane::check_hosts_with(|cmd, host| {
                let at = dir.join(format!("{host}-{}", named.is_some()));
                std::fs::create_dir_all(&at).unwrap();
                std::fs::write(at.join("moved.cfg"), "wifi.enabled=1\ngba.core=vbam\n").unwrap();
                let stub = FUNCTIONS_STUB.replace("/nonexistent/system.cfg", at.join("moved.cfg").to_str().unwrap()).replace("/nonexistent/lock", at.join("lock").to_str().unwrap());
                std::fs::write(at.join("001-functions"), stub).unwrap();
                cmd.env(AT, &at).env_remove("POCKETUI_SYSTEM_CFG");
                if let Some(v) = named { cmd.env("POCKETUI_SYSTEM_CFG", v); }
            }, |host| {
                let at = PathBuf::from(std::env::var_os(AT).unwrap());
                assert_eq!(system_cfg_path(), Path::new(SYSTEM_CFG), "{host}");
                background_writer(vec![("gba.core".into(), Some("mgba".into()))], Some(at.join("001-functions"))).unwrap().join().unwrap();
                assert_eq!(std::fs::read_to_string(at.join("moved.cfg")).unwrap(), "wifi.enabled=1\ngba.core=mgba\n", "{host}");
            });
        }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_writes_a_choice_without_rocknix_functions_and_keeps_everything_else() {
        let dir = TestDir::new("brick-cfg-write");
        let file = dir.join("system.cfg");
        std::fs::write(&file, "audio.volume=60\ngba.core=gpsp\ngba[\"Game (USA).gba\"].core=gpsp\nwifi.enabled=1\n").unwrap();
        let edits = vec![("gba[\"Game (USA).gba\"].core".to_string(), Some("mgba".to_string())), ("gba[\"Game (USA).gba\"].emulator".to_string(), Some("pocket-core".to_string()))];
        write_system_cfg_brick(&edits, &file).expect("written without /etc/profile.d/001-functions");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, "audio.volume=60\ngba.core=gpsp\nwifi.enabled=1\ngba[\"Game (USA).gba\"].core=mgba\ngba[\"Game (USA).gba\"].emulator=pocket-core\n");
        let cfg = Cfg::choices_only(&text);
        assert_eq!(cfg.map.get("gba[\"Game (USA).gba\"].core").map(String::as_str), Some("mgba"), "it reads back");
        // Removing goes too, and a value with a line break is refused before anything is written.
        write_system_cfg_brick(&[("gba.core".to_string(), None)], &file).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("gba.core=gpsp"));
        assert!(write_system_cfg_brick(&[("x".to_string(), Some("a\nb".to_string()))], &file).is_err());
    }

    /// Every card without ROCKNIX's shell functions writes a Runs on choice itself, so the next start finds it. A write that
    /// fails is an error the page shows, never a choice that only this run knows.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn choice_survives_restart() {
        crate::paperplane::check_hosts(|h| {
            let card = matches!(h, "paperplane" | "baseos" | "brick-card");
            assert_eq!(native_writer_here(), card);
            if card {
                let dir = TestDir::new("choice-restart");
                let file = dir.join("system.cfg");
                std::fs::write(&file, "audio.volume=60\nn64.core=mupen64plus_next\n").unwrap();
                let edits = [("n64.core".to_string(), Some("parallel_n64".to_string()))];
                write_here(&edits, &file).expect("written without ROCKNIX's shell functions");
                // The next start knows only what the file says (`preload`).
                set_cached(Cfg::default());
                assert_eq!(cached().get("n64.core"), None);
                let text = std::fs::read_to_string(&file).unwrap();
                set_cached(Cfg::choices_only(&text));
                assert_eq!(cached().get("n64.core"), Some("parallel_n64"), "{text}");
                assert!(text.starts_with("audio.volume=60\n"), "{text}");
                let blocked = dir.join("a-file");
                std::fs::write(&blocked, b"").unwrap();
                assert!(write_here(&edits, &blocked.join("system.cfg")).is_err(), "a choice that was not saved says so");
            }
        });
    }

    /// BaseOS has no ROCKNIX shell functions: a Runs on choice goes through the native writer and is there for the next
    /// process (a restart), not only in this run's cache. Red before: BaseOS took the shell writer, which ended with status 2.
    #[cfg(feature = "brick")]
    #[test]
    fn a_baseos_core_choice_is_written_natively_and_survives_a_restart() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_EMU_WRITE";
        if let Ok(file) = std::env::var(CHILD) {
            let file = Path::new(&file);
            assert!(native_writer_here(), "BaseOS writes system.cfg itself");
            let edits = vec![
                ("n64.core".to_string(), Some("parallel_n64".to_string())),
                ("psx[\"Game (USA).chd\"].core".to_string(), Some("swanstation".to_string())),
                ("psx[\"Game (USA).chd\"].emulator".to_string(), Some("pocket-core".to_string())),
                ("gba.core".to_string(), None),
            ];
            write_here(&edits, file).expect("saved on BaseOS");
            return;
        }
        let dir = TestDir::new("baseos-emu-write");
        let file = dir.join("system.cfg");
        std::fs::write(&file, "audio.volume=60\ngba.core=gpsp\nn64.core=mupen64plus_next\n").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["emu_choice::tests::a_baseos_core_choice_is_written_natively_and_survives_a_restart", "--exact", "--nocapture"])
            .env(CHILD, &file)
            .env("POCKETUI_HOST", "baseos")
            .env_remove("POCKETUI_DEVICE")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        // What the next start reads (`preload`): the new choices, the removed key gone, the rest kept.
        let text = std::fs::read_to_string(&file).unwrap();
        let cfg = Cfg::choices_only(&text);
        assert_eq!(cfg.map.get("n64.core").map(String::as_str), Some("parallel_n64"), "{text}");
        assert_eq!(cfg.map.get("psx[\"Game (USA).chd\"].core").map(String::as_str), Some("swanstation"), "{text}");
        assert!(!cfg.map.contains_key("gba.core"), "{text}");
        assert!(text.starts_with("audio.volume=60\n"), "{text}");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_brick_save_that_cannot_be_written_says_so() {
        let dir = TestDir::new("brick-cfg-fail");
        // A folder where the file should be: nothing can be written there.
        let file = dir.join("system.cfg");
        std::fs::create_dir_all(file.join("x")).unwrap();
        assert!(write_system_cfg_brick(&[("gba.core".to_string(), Some("mgba".to_string()))], &file).is_err());
    }

    #[test]
    fn a_system_cfg_sync_failure_is_reported_and_releases_its_lock() {
        let dir = TestDir::new("syscfg-sync-failure");
        let (funcs, file, lock) = (dir.join("001-functions"), dir.join("system.cfg"), dir.join("lock"));
        std::fs::write(&funcs, format!("{FUNCTIONS_STUB}\nsync() {{ return 1; }}\n")).unwrap();
        std::fs::write(&file, "audio.volume=60\n").unwrap();
        let error = write_system_cfg(&[("gba.core".into(), Some("mgba".into()))], Some(&funcs), Some(&file), Some(&lock)).unwrap_err();
        assert!(error.contains("writer ended"), "a failed flush is not a successful settings save: {error}");
        assert!(!lock.exists(), "the failed writer releases its lock for the next attempt");
    }

    #[test]
    fn extra_baseos_cores_have_clean_display_labels() {
        for (id, want) in [
            ("np2kai", "Neko Project II Kai"),
            ("genesis_plus_gx", "Genesis Plus GX"),
            ("puae", "PUAE"),
            ("vice_x64", "VICE x64"),
            ("bluemsx", "blueMSX"),
            ("fuse", "Fuse"),
            ("cap32", "Caprice32"),
            ("hatari", "Hatari"),
            ("mame2003_plus", "MAME 2003-Plus"),
            ("opera", "Opera"),
        ] {
            assert_eq!(core_label(id), want, "{id}");
        }
    }

}
