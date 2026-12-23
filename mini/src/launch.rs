//! Starting a game the way Allium's own launcher does: write the game's facts to `<allium>/state/current_game`
//! (Allium's `GameInfo`, JSON) and replace this process with the emulator (`exec`). Allium's daemon (alliumd) started
//! us; the game becomes its child in our place, so its in-game menu, saving on power-off, resume, sleep, the lid and
//! the play time keep working. When the game ends, alliumd starts the launcher again: us.
//!
//! Allium's daemon adds the play time to the game's row in its index (`allium.db`) when the game ends, and stops on
//! an error there, which reboots the device into the same game: so the hand-over is used only for games the index
//! knows (alliumdb.rs). Another game starts as a bare emulator (Allium starts apps that way): it plays and saves, but
//! has no in-game menu, no resume after power-off and no play time in Allium (ours is still kept). Opening its folder
//! once in Allium's own list (MENU) puts it into the index.
//!
//! Which core: Allium's own tables on the card (`.allium/config/consoles.toml`: a folder's console and its cores in
//! order; `cores.toml`: a core's RetroArch name or own launch script), so a card set up for Allium starts every game
//! as Allium would.
//!
//! On OnionOS (`os.rs`) games start the way OnionOS's own apps start them instead: [`Onion`].

use std::path::{Path, PathBuf};

#[derive(serde::Deserialize, Default)]
struct Consoles {
    #[serde(default)]
    consoles: Vec<Console>,
}

#[derive(serde::Deserialize)]
struct Console {
    #[serde(default)]
    cores: Vec<String>,
    #[serde(default)]
    patterns: Vec<String>,
    #[serde(default)]
    extensions: Vec<String>,
}

#[derive(serde::Deserialize, Default)]
struct Cores {
    #[serde(default)]
    cores: std::collections::HashMap<String, Core>,
}

#[derive(serde::Deserialize)]
struct Core {
    retroarch: Option<String>,
    path: Option<PathBuf>,
    /// The core needs swap (Allium's GameInfo::load turns it on before the start).
    #[serde(default)]
    swap: bool,
}

/// What Allium's daemon reads back (crates/common/src/game_info.rs): the same field names.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct GameInfo {
    pub name: String,
    pub path: PathBuf,
    pub core: String,
    pub command: String,
    pub args: Vec<String>,
    pub has_menu: bool,
    pub needs_swap: bool,
    pub image: Option<PathBuf>,
    pub guides: Vec<PathBuf>,
    /// RFC 3339, UTC (chrono's serde form).
    pub start_time: String,
}

/// Allium's index as read: its rows by path, or why it could not be read; None: not read yet.
pub type Index = std::rc::Rc<std::cell::RefCell<Option<Result<std::collections::HashMap<Vec<u8>, crate::alliumdb::Row>, String>>>>;

pub struct Allium {
    pub base: PathBuf,
    /// Allium's index (`$ALLIUM_DATABASE`, else `Saves/CurrentProfile/allium.db` on the card).
    pub db: PathBuf,
    consoles: Consoles,
    cores: Cores,
    /// Allium's index by path, read once (`read_index`; else at the first start); the shelf reads it too (plays, stars,
    /// the last state's screenshot).
    pub index: Index,
}

/// How a game was started (for the log and the tests).
#[derive(Debug, PartialEq, Eq)]
pub enum Way {
    /// Allium's game info written: in-game menu, resume, play time.
    Handover,
    /// Only the emulator: the index does not know the game (or the config says so).
    Bare(String),
}

impl Allium {
    /// Allium's folder: `$ALLIUM_BASE_DIR`, else `.allium` on the card at `sd`.
    pub fn new(sd: &Path) -> Self {
        let base = std::env::var_os("ALLIUM_BASE_DIR").map(PathBuf::from).unwrap_or_else(|| sd.join(".allium"));
        let read = |f: &str| std::fs::read_to_string(base.join("config").join(f)).unwrap_or_default();
        let consoles = toml::from_str(&read("consoles.toml")).unwrap_or_else(|e| {
            crate::log(&format!("allium: consoles.toml: {e}"));
            Consoles::default()
        });
        let cores = toml::from_str(&read("cores.toml")).unwrap_or_else(|e| {
            crate::log(&format!("allium: cores.toml: {e}"));
            Cores::default()
        });
        let db = std::env::var_os("ALLIUM_DATABASE").map(PathBuf::from).unwrap_or_else(|| sd.join("Saves/CurrentProfile/allium.db"));
        Self { base, db, consoles, cores, index: Default::default() }
    }

    /// What was read, for the log at start.
    pub fn describe(&self) -> String {
        let version = std::fs::read_to_string(self.base.join("version.txt")).map(|v| v.trim().to_string()).unwrap_or_else(|_| "unknown".into());
        let index = match &*self.index.borrow() {
            Some(Ok(set)) => format!("{} games", set.len()),
            Some(Err(e)) => format!("not readable ({e})"),
            None => "read after the first picture".to_string(),
        };
        format!(
            "allium: version {version}, base {}, {} consoles, {} cores, index {} {index}",
            self.base.display(),
            self.consoles.consoles.len(),
            self.cores.cores.len(),
            self.db.display()
        )
    }

    /// Reads Allium's index and last session timestamps in one open; returns the log line and sessions map.
    pub fn read_index_and_sessions(&self) -> (String, std::collections::HashMap<Vec<u8>, i64>) {
        let t = std::time::Instant::now();
        match crate::alliumdb::rows_and_sessions(&self.db) {
            Ok((set, sessions)) => {
                let note = format!("allium index: {} games in {} ms ({})", set.len(), t.elapsed().as_millis(), self.db.display());
                *self.index.borrow_mut() = Some(Ok(set));
                (note, sessions)
            }
            Err(e) => {
                let note = format!("allium index: not readable ({e}): every game starts bare");
                *self.index.borrow_mut() = Some(Err(e));
                (note, Default::default())
            }
        }
    }

    /// Reads Allium's index into memory (once); what it found, for the log.
    pub fn read_index(&self) -> String {
        self.read_index_and_sessions().0
    }

    /// A game Allium's index does not know yet gets its row, as Allium's own list writes it just before a start
    /// (`alliumdb::add_game`): then alliumd records its play time, its in-game menu works and a power-off resumes it.
    /// Nothing is written with `POCKET_MINI_HANDOVER=bare`, an index not read, or one this can't write safely (then the
    /// game starts bare, as before, and the log says why). The note for the log.
    pub fn ensure_indexed(&self, info: &GameInfo, mode: crate::config::Handover) -> Option<String> {
        if mode == crate::config::Handover::Bare {
            return None;
        }
        if self.index.borrow().is_none() {
            self.read_index();
        }
        let key = info.path.display().to_string();
        if matches!(&*self.index.borrow(), Some(Ok(rows)) if rows.contains_key(key.as_bytes())) {
            return None;
        }
        if !matches!(&*self.index.borrow(), Some(Ok(_))) {
            return Some("allium index: not readable, not written".into());
        }
        let image = info.image.as_ref().map(|p| p.display().to_string());
        Some(match crate::alliumdb::add_game(&self.db, &info.name, &key, image.as_deref()) {
            Ok(added) => {
                if let Some(Ok(rows)) = &mut *self.index.borrow_mut() {
                    rows.insert(key.clone().into_bytes(), crate::alliumdb::Row { play_count: 1, last_played: 1, ..Default::default() });
                }
                format!("allium index: {} {key}", if added { "added" } else { "already had" })
            }
            Err(e) => format!("allium index: not written ({e}): {key} starts bare"),
        })
    }

    /// How `info` should start under `mode`: the hand-over when Allium's index has the game's row.
    pub fn way(&self, info: &GameInfo, mode: crate::config::Handover) -> Way {
        use crate::config::Handover;
        match mode {
            Handover::Allium => Way::Handover,
            Handover::Bare => Way::Bare("config says bare".into()),
            Handover::Auto => {
                if self.index.borrow().is_none() {
                    self.read_index();
                }
                match &*self.index.borrow() {
                    Some(Ok(rows)) if rows.contains_key(info.path.display().to_string().as_bytes()) => Way::Handover,
                    Some(Ok(_)) => Way::Bare(format!("not in Allium's index {}", self.db.display())),
                    Some(Err(e)) => Way::Bare(format!("Allium's index not readable: {e}")),
                    None => Way::Bare("Allium's index not read".into()),
                }
            }
        }
    }

    /// The core for a game: the first core of the console whose pattern names one of the game's folders (Allium matches
    /// folder names, nearest first), or whose extensions take the file.
    fn core_for(&self, rom: &Path) -> Option<&str> {
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        for dir in rom.ancestors().skip(1) {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else { break };
            if let Some(c) = self.consoles.consoles.iter().find(|c| c.patterns.iter().any(|p| p == name)) {
                return c.cores.first().map(String::as_str);
            }
        }
        self.consoles.consoles.iter().find(|c| c.extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext))).and_then(|c| c.cores.first().map(String::as_str))
    }

    /// The RetroArch core Allium would start `rom` with (`cores.toml`'s `retroarch` name of the console's first core),
    /// or None when its core is a launch script of its own (a standalone emulator): the built-in player (`core`) plays
    /// only games Allium plays in RetroArch.
    pub fn retroarch_core(&self, rom: &Path) -> Option<String> {
        self.cores.cores.get(self.core_for(rom)?)?.retroarch.clone()
    }

    /// Allium's games folder: `$ALLIUM_GAMES_DIR`, else `Roms` on the card.
    fn games_dir(&self) -> PathBuf {
        std::env::var_os("ALLIUM_GAMES_DIR").map(PathBuf::from).unwrap_or_else(|| self.base.parent().unwrap_or(Path::new("/")).join("Roms"))
    }

    pub fn game_info(&self, title: &str, rom: &Path, image: Option<&Path>, now: &str) -> Option<GameInfo> {
        let core_name = self.core_for(rom)?;
        let core = self.cores.cores.get(core_name)?;
        let needs_swap = core.swap;
        let (command, args, has_menu) = match (&core.retroarch, &core.path) {
            (Some(ra), _) => (self.base.join("cores/retroarch/launch.sh").display().to_string(), vec![ra.clone(), rom.display().to_string()], true),
            (None, Some(path)) => (path.display().to_string(), vec![rom.display().to_string()], false),
            (None, None) => return None,
        };
        Some(GameInfo {
            name: title.to_string(),
            path: rom.to_path_buf(),
            core: core_name.to_string(),
            command,
            args,
            has_menu,
            needs_swap,
            image: image.map(Path::to_path_buf),
            // The game's guides for Allium's in-game menu, found as Allium's own list finds them (`guides`).
            guides: crate::guides::allium(rom, &self.games_dir()),
            start_time: now.to_string(),
        })
    }

    /// What Allium's launcher gets for `rom`: its game info, or why it cannot start, in the words of the start's page.
    /// A game whose file is gone is "Game not found" whether or not its console has a core set up: the launcher is
    /// never run for a file that is not there, and the page then says what the Game check finds.
    pub fn plan(&self, title: &str, rom: &Path, image: Option<&Path>, now: &str) -> Result<GameInfo, &'static str> {
        match self.game_info(title, rom, image, now) {
            Some(info) if rom.is_file() => Ok(info),
            _ => Err(no_start_reason(crate::os::Os::Allium, &self.base, rom)),
        }
    }

    /// Starts the game the `way` given: writes Allium's game info for the hand-over, turns swap on if the core needs it
    /// (Allium does that when it reads the game info; for a bare start it is ours to do), gives the emulator alliumd's
    /// stdout back (`orig_fd`), and becomes the emulator. Returns only when that failed. `dry`: only says what it would do.
    pub fn start(&self, info: &GameInfo, way: &Way, dry: bool, orig_fd: Option<i32>) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        let json = match serde_json::to_string(info) {
            Ok(j) => j,
            Err(e) => return std::io::Error::other(e),
        };
        crate::log(&format!("start: {way:?} {json}"));
        if dry {
            return std::io::Error::other("POCKET_MINI_DRY=1: not started");
        }
        match way {
            Way::Handover => {
                let state = self.base.join("state");
                let _ = std::fs::create_dir_all(&state);
                // Written whole, then put in place: alliumd never reads half a file.
                let tmp = state.join("current_game.pocket-mini");
                if let Err(e) = std::fs::write(&tmp, &json).and_then(|_| std::fs::rename(&tmp, state.join("current_game"))) {
                    return e;
                }
            }
            Way::Bare(_) => {
                if info.needs_swap {
                    let on = self.base.join("scripts/swap-on.sh");
                    let r = std::process::Command::new(&on).status();
                    crate::log(&format!("start: {} -> {r:?}", on.display()));
                }
            }
        }
        restore_stdio(orig_fd);
        let e = std::process::Command::new(&info.command).args(&info.args).exec();
        if matches!(way, Way::Handover) {
            // Not started: no game info may stay behind, or alliumd would "resume" it at the next boot.
            let _ = std::fs::remove_file(self.base.join("state/current_game"));
        }
        e
    }
}

/// Why the system's own launcher has nothing to start `rom` with, in the words of the start's page: a game that is
/// gone is "Game not found" (never blamed on a missing emulator), else the system has no emulator set up for it.
pub fn no_start_reason(os: crate::os::Os, sd: &Path, rom: &Path) -> &'static str {
    match os {
        crate::os::Os::Onion => Onion::new(sd).refusal(rom),
        _ if !rom.is_file() => "Game not found",
        _ => "Allium has no emulator set up for this game",
    }
}

/// Starting a game on OnionOS the way its own apps (Random Game, AdvanceMENU) do. OnionOS's runtime
/// (`.tmp_update/runtime.sh`) runs whatever `.tmp_update/cmd_to_run.sh` holds: our app is started that way too. An app
/// that leaves a game's line there and the flag `/tmp/quick_switch`, and ends, has that game started next, with the
/// system's own launch script `Emu/<SYSTEM>/launch.sh` (its core, its per-game core choice, play time, the in-game
/// menu, resume). After the game, OnionOS's own menu comes back, as after any app.
///
/// Which system: the `Emu/*/config.json` whose `rompath` holds the game (the nearest folder, its `extlist` taking the
/// file when two share one). No other file of OnionOS is touched; a game without a system, a missing launch script or a
/// path the command line cannot carry safely is not started, and the log says why.
pub struct Onion {
    pub sd: PathBuf,
    emus: Vec<Emu>,
}

/// One of OnionOS's systems: `Emu/<NAME>/config.json`.
#[derive(Debug)]
struct Emu {
    name: String,
    launch: PathBuf,
    roms: PathBuf,
    exts: Vec<String>,
}

#[derive(serde::Deserialize)]
struct EmuConfig {
    launch: Option<String>,
    rompath: Option<String>,
    #[serde(default)]
    extlist: String,
}

/// `a/b/../c` as `a/c`, without asking the card (OnionOS's paths are relative to the system's folder).
fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The flag OnionOS's runtime reads after an app ended: start what `cmd_to_run.sh` holds (`/tmp`, or
/// `$POCKET_MINI_TMP` as in launch.sh).
fn quick_switch_flag() -> PathBuf {
    std::env::var_os("POCKET_MINI_TMP").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join("quick_switch")
}

impl Onion {
    /// OnionOS's systems on the card at `sd` (`Emu/*/config.json`).
    pub fn new(sd: &Path) -> Onion {
        let mut emus = Vec::new();
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(sd.join("Emu")).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        dirs.sort();
        for dir in dirs {
            let Ok(text) = std::fs::read_to_string(dir.join("config.json")) else { continue };
            let Ok(c) = serde_json::from_str::<EmuConfig>(&text) else { continue };
            let (Some(launch), Some(rompath)) = (c.launch, c.rompath) else { continue };
            emus.push(Emu {
                name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                launch: lexical(&dir.join(launch)),
                roms: lexical(&dir.join(rompath)),
                exts: c.extlist.split('|').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).collect(),
            });
        }
        Onion { sd: sd.to_path_buf(), emus }
    }

    /// What was read, for the log at start.
    pub fn describe(&self) -> String {
        format!("onion: {} systems in {}", self.emus.len(), self.sd.join("Emu").display())
    }

    /// The system that starts `rom`: the nearest `rompath` above it; of two with the same, the one whose extensions
    /// take the file.
    fn emu_for(&self, rom: &Path) -> Option<&Emu> {
        let rom = lexical(rom);
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        for dir in rom.ancestors().skip(1) {
            let mut here = self.emus.iter().filter(|e| e.roms == dir).peekable();
            if here.peek().is_none() {
                continue;
            }
            let here: Vec<&Emu> = here.collect();
            return here.iter().find(|e| e.exts.contains(&ext)).or(here.first()).copied();
        }
        None
    }

    /// The launch script of the system that starts `rom` (`Emu/<SYSTEM>/launch.sh`), when there is one.
    pub fn launch_script(&self, rom: &Path) -> Option<PathBuf> {
        self.emu_for(rom).map(|e| e.launch.clone())
    }

    /// Why OnionOS cannot start `rom`, in the words of the start's page: the game file gone comes first (no emulator is
    /// blamed for a game that is not there), then no system with a launch script for it, else the start itself failed.
    pub fn refusal(&self, rom: &Path) -> &'static str {
        if !rom.is_file() {
            return "Game not found";
        }
        match self.emu_for(rom) {
            Some(e) if e.launch.is_file() => "OnionOS could not start the game",
            _ => "OnionOS has no emulator set up for this game",
        }
    }

    /// The line for `cmd_to_run.sh` that starts `rom`, as OnionOS's own apps write it, or why there is none.
    pub fn command(&self, rom: &Path) -> Result<String, String> {
        let emu = self.emu_for(rom).ok_or_else(|| format!("no OnionOS system in {} has {}", self.sd.join("Emu").display(), rom.display()))?;
        if !emu.launch.is_file() {
            return Err(format!("{} has no launch script {}", emu.name, emu.launch.display()));
        }
        if !rom.is_file() {
            return Err(format!("{} is not on the card", rom.display()));
        }
        // OnionOS's runtime reads the game's path back between `" "` and the last quote, taking a `:` for a launch
        // script of its own: nothing that changes either (`"`, `:`, a line break). Every path is a literal word for the
        // shell ([`sh_word`]): nothing in it is ever expanded or run.
        for p in [&emu.launch, &rom.to_path_buf()] {
            let s = p.to_str().ok_or_else(|| format!("{} is not UTF-8", p.display()))?;
            if s.chars().any(|c| matches!(c, '"' | ':' | '\n' | '\r' | '\0')) {
                return Err(format!("{s} has a character the start line cannot carry"));
            }
        }
        let padsp = self.sd.join("miyoo/app/../lib/libpadsp.so");
        let padsp = padsp.to_str().ok_or_else(|| format!("{} is not UTF-8", padsp.display()))?;
        let (launch, rom) = (emu.launch.to_str().unwrap_or_default(), rom.to_str().unwrap_or_default());
        Ok(format!("LD_PRELOAD={} {} {}", sh_quote(padsp), sh_word(launch), sh_word(rom)))
    }

    /// Leaves `rom`'s start for OnionOS's runtime: `cmd_to_run.sh`, then the quick-switch flag. The caller ends right
    /// after `Ok` (the runtime starts the game once this app is gone). `dry`: only says what it would do.
    pub fn start(&self, rom: &Path, dry: bool) -> Result<(), String> {
        let line = self.command(rom)?;
        crate::log(&format!("start: OnionOS {line}"));
        if dry {
            return Err("POCKET_MINI_DRY=1: not started".into());
        }
        let dir = self.sd.join(".tmp_update");
        let cmd = dir.join("cmd_to_run.sh");
        // Written whole beside it, then renamed over it: the shell running the old one (this app's own start) goes on
        // reading its own copy, never the new line from the middle.
        let tmp = dir.join("cmd_to_run.sh.pocket-mini");
        if let Err(e) = std::fs::write(&tmp, &line).and_then(|_| std::fs::rename(&tmp, &cmd)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: {e}", cmd.display()));
        }
        let flag = quick_switch_flag();
        if let Err(e) = std::fs::write(&flag, b"") {
            // Without the flag the runtime would only remove the line: take it back ourselves, the menu comes back.
            let _ = std::fs::remove_file(&cmd);
            return Err(format!("{}: {e}", flag.display()));
        }
        Ok(())
    }
}

/// `s` as one literal shell word in POSIX single quotes (a `'` inside as `'\\''`): nothing in it is expanded.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `s` as one literal shell word the way OnionOS's runtime reads a game back (`"…"`) when double quotes keep it
/// literal (no `$`, `` ` ``, `\\` or `"` in it), else in single quotes ([`sh_quote`]).
pub fn sh_word(s: &str) -> String {
    if s.chars().any(|c| matches!(c, '$' | '`' | '\\' | '"')) {
        sh_quote(s)
    } else {
        format!("\"{s}\"")
    }
}

/// The mark of the launcher wrapper an earlier pocket-ui mini put in Allium's place (the app never does).
pub const WRAPPER_MARK: &str = "POCKET-MINI-WRAPPER";

/// Who is Allium's launcher now (for the log): Allium's own, or an earlier pocket-ui mini's wrapper still on the card.
/// Checks file size before reading so Allium's multi-megabyte ELF is never pulled into RAM just to check for a script mark.
pub fn launcher_state(base: &Path) -> String {
    let bin = base.join("bin/allium-launcher");
    let kept = base.join("bin/allium-launcher.allium");
    let what = match std::fs::metadata(&bin) {
        Ok(m) if m.len() <= 64 * 1024 => match std::fs::read(&bin) {
            Ok(b) if b.windows(WRAPPER_MARK.len()).any(|w| w == WRAPPER_MARK.as_bytes()) => "pocket-ui mini's wrapper".to_string(),
            Ok(b) => format!("Allium's own ({} bytes)", b.len()),
            Err(e) => format!("missing ({e})"),
        },
        Ok(m) => format!("Allium's own ({} bytes)", m.len()),
        Err(e) => format!("missing ({e})"),
    };
    let kept = std::fs::metadata(&kept).map_or("none".to_string(), |m| format!("{} bytes", m.len()));
    format!("launcher: {} is {what}; allium-launcher.allium: {kept}", bin.display())
}

/// Gives launch.sh's copy of alliumd's stdout (fd `orig`) back to stdout and stderr before another program takes
/// over, so its log goes where Allium's own launcher's would.
pub fn restore_stdio(orig: Option<i32>) {
    if let Some(fd) = orig {
        // SAFETY: plain fd calls on our own descriptors.
        unsafe {
            if libc::fcntl(fd, libc::F_GETFD) >= 0 {
                libc::dup2(fd, 1);
                libc::dup2(fd, 2);
                libc::close(fd);
            }
        }
    }
}

/// Now as RFC 3339 UTC ("2026-11-16T21:30:00Z"), what chrono reads back.
pub fn now_rfc3339() -> String {
    let secs = pocket_ui::play_time::now_secs() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::ENV_LOCK as ENV;

    /// A game started here has its guides in Allium's in-game menu: the hand-over lists them as Allium's own list would.
    #[test]
    fn the_hand_over_gives_allium_the_game_s_guides() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let sd = std::env::temp_dir().join(format!("mini-allium-guides-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sd);
        std::fs::create_dir_all(sd.join(".allium/config")).unwrap();
        std::fs::create_dir_all(sd.join("Roms/Guides/GBA")).unwrap();
        std::fs::write(sd.join(".allium/config/consoles.toml"), "[[consoles]]\nname = \"GBA\"\ncores = [\"gpsp\"]\npatterns = [\"GBA\"]\nextensions = [\"gba\"]\n").unwrap();
        std::fs::write(sd.join(".allium/config/cores.toml"), "[cores.gpsp]\nretroarch = \"gpsp\"\n").unwrap();
        std::fs::write(sd.join("Roms/Guides/GBA/Golden Sun.txt"), "Walkthrough").unwrap();
        let a = Allium::new(&sd);
        let rom = sd.join("Roms/GBA/Golden Sun.gba");
        let info = a.game_info("Golden Sun", &rom, None, "2026-11-16T21:30:00Z").unwrap();
        assert_eq!(info.guides, vec![sd.join("Roms/Guides/GBA/Golden Sun.txt")]);
        let none = a.game_info("Advance Wars", &sd.join("Roms/GBA/Advance Wars.gba"), None, "2026-11-16T21:30:00Z").unwrap();
        assert!(none.guides.is_empty());
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// A game whose file is gone is never handed to Allium's launcher, even with its console's core set up: the start
    /// says "Game not found" (the page's diagnosis follows), and a game that is there still gets its game info.
    /// (Revert-proof: checking the file only when no core is set up hands the missing game to the launcher.)
    #[test]
    fn a_missing_game_is_not_handed_to_allium_even_with_a_core() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let sd = std::env::temp_dir().join(format!("mini-allium-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sd);
        std::fs::create_dir_all(sd.join(".allium/config")).unwrap();
        std::fs::create_dir_all(sd.join("Roms/GBA")).unwrap();
        std::fs::write(sd.join(".allium/config/consoles.toml"), "[[consoles]]\nname = \"GBA\"\ncores = [\"gpsp\"]\npatterns = [\"GBA\"]\nextensions = [\"gba\"]\n").unwrap();
        std::fs::write(sd.join(".allium/config/cores.toml"), "[cores.gpsp]\nretroarch = \"gpsp\"\n").unwrap();
        let a = Allium::new(&sd);
        let now = "2026-11-16T21:30:00Z";
        let here = sd.join("Roms/GBA/Golden Sun.gba");
        std::fs::write(&here, b"ROM").unwrap();
        assert_eq!(a.plan("Golden Sun", &here, None, now).map(|i| i.core), Ok("gpsp".to_string()));
        let gone = sd.join("Roms/GBA/Advance Wars.gba");
        assert!(a.game_info("Advance Wars", &gone, None, now).is_some(), "its console has a core set up");
        assert_eq!(a.plan("Advance Wars", &gone, None, now).err(), Some("Game not found"));
        // A game that is there but whose console has no core: the emulator is what is missing.
        let other = sd.join("Roms/Other/Notes.txt");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(a.plan("Notes", &other, None, now).err(), Some("Allium has no emulator set up for this game"));
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn a_gba_game_starts_with_the_first_core_of_its_console() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let base = std::env::temp_dir().join(format!("mini-allium-{}", std::process::id()));
        std::fs::create_dir_all(base.join("config")).unwrap();
        std::fs::write(base.join("config/consoles.toml"), "[[consoles]]\nname = \"GBA\"\ncores = [\"gpsp\", \"mgba\"]\npatterns = [\"GBA\"]\nextensions = [\"gba\"]\n").unwrap();
        std::fs::write(base.join("config/cores.toml"), "[cores.gpsp]\nretroarch = \"gpsp\"\nname = \"gpSP\"\n").unwrap();
        std::env::set_var("ALLIUM_BASE_DIR", &base);
        let a = Allium::new(Path::new("/mnt/SDCARD"));
        std::env::remove_var("ALLIUM_BASE_DIR");
        let info = a.game_info("Advance Wars", Path::new("/mnt/SDCARD/Roms/GBA/Advance Wars (USA).gba"), None, "2026-11-16T21:30:00Z").unwrap();
        assert_eq!(info.core, "gpsp");
        assert_eq!(info.args, vec!["gpsp".to_string(), "/mnt/SDCARD/Roms/GBA/Advance Wars (USA).gba".to_string()]);
        assert!(info.command.ends_with("cores/retroarch/launch.sh"));
        assert!(info.has_menu);
        // Allium's daemon reads these exact keys.
        let json: serde_json::Value = serde_json::to_value(&info).unwrap();
        for k in ["name", "path", "core", "command", "args", "has_menu", "needs_swap", "image", "guides", "start_time"] {
            assert!(json.get(k).is_some(), "{k}");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn swap_comes_from_cores_toml_and_without_an_index_the_start_is_bare() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let base = std::env::temp_dir().join(format!("mini-allium-swap-{}", std::process::id()));
        std::fs::create_dir_all(base.join("config")).unwrap();
        std::fs::write(base.join("config/consoles.toml"), "[[consoles]]\nname = \"PS\"\ncores = [\"pcsx\"]\npatterns = [\"PS\"]\n").unwrap();
        std::fs::write(base.join("config/cores.toml"), "[cores.pcsx]\nretroarch = \"pcsx_rearmed\"\nswap = true\n").unwrap();
        std::env::set_var("ALLIUM_BASE_DIR", &base);
        std::env::set_var("ALLIUM_DATABASE", base.join("none.db"));
        let a = Allium::new(Path::new("/mnt/SDCARD"));
        std::env::remove_var("ALLIUM_DATABASE");
        std::env::remove_var("ALLIUM_BASE_DIR");
        let info = a.game_info("Disc", Path::new("/mnt/SDCARD/Roms/PS/Disc.chd"), None, "2026-11-16T21:30:00Z").unwrap();
        assert!(info.needs_swap);
        use crate::config::Handover;
        assert!(matches!(a.way(&info, Handover::Auto), Way::Bare(_)));
        assert_eq!(a.way(&info, Handover::Allium), Way::Handover);
        // Dry: nothing written, nothing started.
        let e = a.start(&info, &Way::Handover, true, None);
        assert!(e.to_string().contains("DRY"));
        assert!(!base.join("state/current_game").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// An OnionOS card: two systems as its packages install them, and a game for each.
    fn onion_card(name: &str) -> PathBuf {
        let sd = std::env::temp_dir().join(format!("mini-onion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sd);
        for (emu, roms, exts) in [("GBA", "GBA", "bin|gba|zip|7z"), ("SFC", "SFC", "sfc|smc|zip"), ("SFC_HACKS", "SFC", "sfc")] {
            let e = sd.join("Emu").join(emu);
            std::fs::create_dir_all(&e).unwrap();
            std::fs::write(
                e.join("config.json"),
                format!("{{\n\"label\":\"{emu}\",\n\"launch\":\"launch.sh\",\n\"rompath\":\"../../Roms/{roms}\",\n\"imgpath\":\"../../Roms/{roms}/Imgs\",\n\"extlist\":\"{exts}\"\n}}\n"),
            )
            .unwrap();
            std::fs::write(e.join("launch.sh"), "#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\" >\"$POCKET_MINI_TMP/game\"\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(e.join("launch.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::create_dir_all(sd.join("Roms").join(roms)).unwrap();
        }
        std::fs::write(sd.join("Roms/GBA/Golden Sun (USA, Europe).gba"), b"rom").unwrap();
        std::fs::create_dir_all(sd.join("Roms/SFC/RPG")).unwrap();
        std::fs::write(sd.join("Roms/SFC/RPG/Chrono Trigger (USA).sfc"), b"rom").unwrap();
        std::fs::write(sd.join("Roms/SFC/Super Metroid (Japan, USA) (En,Ja).zip"), b"rom").unwrap();
        std::fs::create_dir_all(sd.join(".tmp_update/onionVersion")).unwrap();
        std::fs::create_dir_all(sd.join("tmp")).unwrap();
        sd
    }

    #[test]
    fn an_onion_game_starts_with_its_system_s_launch_script() {
        let sd = onion_card("cmd");
        let o = Onion::new(&sd);
        assert!(o.describe().contains("3 systems"), "{}", o.describe());
        let rom = sd.join("Roms/GBA/Golden Sun (USA, Europe).gba");
        let line = o.command(&rom).unwrap();
        assert_eq!(
            line,
            format!("LD_PRELOAD='{}/miyoo/app/../lib/libpadsp.so' \"{}/Emu/GBA/launch.sh\" \"{}\"", sd.display(), sd.display(), rom.display())
        );
        // OnionOS's runtime reads the game back from the line (runtime.sh, launch_game) as this awk does.
        let awk = Command::new("awk").arg(r#"{ st = index($0,"\" \""); print substr($0,st+3,length($0)-st-3)}"#).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        awk.stdin.as_ref().unwrap().write_all(line.as_bytes()).unwrap();
        let out = awk.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), rom.display().to_string());
        // A game one folder deeper, and the extension choosing between two systems on one folder.
        let ct = sd.join("Roms/SFC/RPG/Chrono Trigger (USA).sfc");
        assert!(o.command(&ct).unwrap().contains("/Emu/SFC/launch.sh"), "the first that takes .sfc");
        let sm = sd.join("Roms/SFC/Super Metroid (Japan, USA) (En,Ja).zip");
        assert!(o.command(&sm).unwrap().contains("/Emu/SFC/launch.sh"), "only SFC takes .zip");
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn an_onion_game_that_cannot_start_safely_says_why() {
        let sd = onion_card("refuse");
        let o = Onion::new(&sd);
        assert!(o.command(&sd.join("Roms/PS/Disc.chd")).unwrap_err().contains("no OnionOS system"));
        assert!(o.command(&sd.join("Roms/GBA/Missing.gba")).unwrap_err().contains("not on the card"));
        for bad in ["Quote\".gba", "Colon:part.gba", "Line\nbreak.gba"] {
            let rom = sd.join("Roms/GBA").join(bad);
            std::fs::write(&rom, b"rom").unwrap();
            assert!(o.command(&rom).unwrap_err().contains("cannot carry"), "{bad}");
        }
        std::fs::remove_file(sd.join("Emu/GBA/launch.sh")).unwrap();
        assert!(o.command(&sd.join("Roms/GBA/Golden Sun (USA, Europe).gba")).unwrap_err().contains("no launch script"));
        // Nothing was written for any of them.
        assert!(!sd.join(".tmp_update/cmd_to_run.sh").exists());
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// A failed OnionOS start names its cause for the page: a game that is gone is "Game not found", never a missing
    /// emulator; a game on no system's folder, or whose system lost its launch script, has no emulator set up; a game
    /// the start line cannot carry could not start. (Revert-proof: one fixed "no emulator" reason fails the first.)
    #[test]
    fn an_onion_refusal_tells_a_missing_game_from_a_missing_emulator() {
        let sd = onion_card("why");
        let o = Onion::new(&sd);
        assert_eq!(o.refusal(&sd.join("Roms/GBA/Missing.gba")), "Game not found");
        let ps = sd.join("Roms/PS/Disc.chd");
        std::fs::create_dir_all(ps.parent().unwrap()).unwrap();
        std::fs::write(&ps, b"disc").unwrap();
        assert_eq!(o.refusal(&ps), "OnionOS has no emulator set up for this game");
        let quote = sd.join("Roms/GBA/Quote\".gba");
        std::fs::write(&quote, b"rom").unwrap();
        assert_eq!(o.refusal(&quote), "OnionOS could not start the game");
        std::fs::remove_file(sd.join("Emu/GBA/launch.sh")).unwrap();
        assert_eq!(o.refusal(&sd.join("Roms/GBA/Golden Sun (USA, Europe).gba")), "OnionOS has no emulator set up for this game");
        assert_eq!(o.refusal(&sd.join("Roms/GBA/Gone.gba")), "Game not found", "a missing game first, even with no launch script");
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// The start: the line in `cmd_to_run.sh` and the flag, as OnionOS's runtime then finds them; the line runs the
    /// system's launch script with the game, under the shells the handheld may have.
    #[test]
    fn an_onion_start_leaves_the_line_and_the_flag_for_the_runtime() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let sd = onion_card("start");
        let tmp = sd.join("tmp");
        std::env::set_var("POCKET_MINI_TMP", &tmp);
        let o = Onion::new(&sd);
        let rom = sd.join("Roms/GBA/Golden Sun (USA, Europe).gba");
        // Dry: nothing written.
        assert!(o.start(&rom, true).unwrap_err().contains("DRY"));
        assert!(!sd.join(".tmp_update/cmd_to_run.sh").exists() && !tmp.join("quick_switch").exists());
        // The app's own start line is there while it runs; the game's replaces it.
        std::fs::write(sd.join(".tmp_update/cmd_to_run.sh"), "cd /mnt/SDCARD/App/pocket-ui-mini; ./launch.sh").unwrap();
        o.start(&rom, false).unwrap();
        std::env::remove_var("POCKET_MINI_TMP");
        let line = std::fs::read_to_string(sd.join(".tmp_update/cmd_to_run.sh")).unwrap();
        assert_eq!(line, o.command(&rom).unwrap());
        assert!(tmp.join("quick_switch").exists());
        assert!(!sd.join(".tmp_update/cmd_to_run.sh.pocket-mini").exists());
        for shell in ["/usr/bin/busybox", "/bin/dash", "/bin/sh"].into_iter().filter(|s| Path::new(s).exists()) {
            let _ = std::fs::remove_file(tmp.join("game"));
            let mut c = Command::new(shell);
            if shell.ends_with("busybox") {
                c.arg("sh");
            }
            // OnionOS's libpadsp is not on this computer: here the line runs with an empty preload.
            let st = c.arg("-c").arg(line.replace(&format!("LD_PRELOAD='{}/miyoo/app/../lib/libpadsp.so'", sd.display()), "LD_PRELOAD=")).env("POCKET_MINI_TMP", &tmp).status().unwrap();
            assert!(st.success(), "{shell}");
            let got = std::fs::read_to_string(tmp.join("game")).unwrap();
            assert_eq!(got, format!("{}/Emu/GBA/launch.sh\n{}\n", sd.display(), rom.display()), "{shell}");
        }
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// Game names with `$(...)`, backticks, `$VAR`, backslashes, quotes and spaces reach the launch script exactly as
    /// they are on the card, under every shell the handheld may have: nothing in them is expanded or run. A card path
    /// with a space in the preload is one word too.
    #[test]
    fn a_game_name_with_shell_syntax_is_never_expanded_or_run() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let sd = onion_card("quoting");
        let tmp = sd.join("tmp");
        let o = Onion::new(&sd);
        let names = ["Evil $(touch PWNED1).gba", "Tick `touch PWNED2`.gba", "Var $HOME and ${PATH}.gba", "Back\\slash $(id).gba", "It's 'single' quoted.gba", "Golden Sun (USA, Europe).gba"];
        for name in names {
            let rom = sd.join("Roms/GBA").join(name);
            std::fs::write(&rom, b"rom").unwrap();
            let line = o.command(&rom).unwrap();
            for shell in ["/usr/bin/busybox", "/bin/dash", "/bin/sh"].into_iter().filter(|s| Path::new(s).exists()) {
                let _ = std::fs::remove_file(tmp.join("game"));
                let mut c = Command::new(shell);
                if shell.ends_with("busybox") {
                    c.arg("sh");
                }
                let st = c.arg("-c").arg(line.replace(&sh_quote(&format!("{}/miyoo/app/../lib/libpadsp.so", sd.display())), "''")).current_dir(&tmp).env("POCKET_MINI_TMP", &tmp).status().unwrap();
                assert!(st.success(), "{shell} {name}");
                let got = std::fs::read_to_string(tmp.join("game")).unwrap();
                assert_eq!(got, format!("{}/Emu/GBA/launch.sh\n{}\n", sd.display(), rom.display()), "{shell}: {name}");
            }
            for p in ["PWNED1", "PWNED2"] {
                assert!(!tmp.join(p).exists() && !sd.join(p).exists(), "{name}: nothing ran");
            }
        }
        assert_eq!(sh_quote("a'b"), "'a'\\''b'");
        assert_eq!(sh_word("plain (USA).gba"), "\"plain (USA).gba\"");
        assert_eq!(sh_word("x$(id)"), "'x$(id)'");
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn the_date_is_rfc3339() {
        let s = now_rfc3339();
        assert_eq!(s.len(), 20);
        assert!(s.ends_with('Z') && s.as_bytes()[10] == b'T');
    }
}
