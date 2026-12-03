//! The RG556's defaults for its two heavy emulators, ARMSX2 (PS2) and Dolphin (GameCube, Wii), and for the GPU while
//! one of them plays. Only on the RG556 (`device::Model::Rg556`); every other handheld starts its games as before.
//!
//! Each default is a switch ([`Lever`]) in `<pocket-ui data>/rg556-tuning` (`/storage/.config/pocket-ui/rg556-tuning`),
//! read at every start, so a change needs no restart of pocket-ui:
//!
//! ```text
//! all = off            # every RG556 default off (the undo)
//! ps2_game_fixes = off # the one that is on by default, off
//! ps2_paltex = on      # one of the measured-neutral levers on, for a test
//! ```
//!
//! What the player chose always wins: the emulator's per-game INI (pocket-ui's Options, the emulator's own menu) over
//! every default here, and a key the player changed after it was set is never set again. Switching a lever off puts
//! back what it wrote, as long as the file still holds our value.
//!
//! Device A/B on the RG556, 02.12.2026 (`scratch-rg556-ps2gc-ab/device-results`): only `ps2_game_fixes` helped (SotC
//! intro +30 % emulation speed) and is on by default; `dolphin_gles` crashes Dolphin under Kraid; every other lever
//! measured +-0 and stays off, switchable for further tests ([`Lever::default_on`]).
//!
//! Where each lever comes from (notes/rg556-ps2-gc-tuning-neon.md, checked against the code and the card on 02.12.2026):
//! - `ps2_gles`: `PREFER_GLES_CONTEXT=1` in ARMSX2's environment. ARMSX2 (the card's 2.7.1 and 2.9.7 both read it,
//!   `GLContext.cpp ShouldPreferESContext`) then opens GLES 3.2/3.1 instead of desktop GL 3.3; only on GLES does it
//!   call `glInvalidateFramebuffer` before and after its render passes (`GSDeviceOGL.cpp`, `m_is_gles`), which spares
//!   the Mali's tile write-backs. start_armsx2.sh's `MESA_GL_VERSION_OVERRIDE=3.3 MESA_GLSL_VERSION_OVERRIDE=330` need no
//!   unset: Mesa applies them to desktop profiles only (`version.c get_gl_override`, GLES reads
//!   `MESA_GLES_VERSION_OVERRIDE`; the shading language of an ES context follows its version).
//! - `ps2_paltex`: `[EmuCore/GS] paltex = true` in PCSX2.ini, once (GPU palette conversion: the GS thread, 89-93 % busy
//!   on cpu7, no longer expands 8-bit textures through their palette; the GPU looks the palette up instead).
//! - `ps2_game_fixes`: `[EmuCore/Gamefixes] OPHFlagHack = true` for Shadow of the Colossus (USA, PAL), the fix ARMSX2's
//!   own `armsx2_overrides.yaml` (2.9.7) ships for it (steady 30 fps); the card's 2.7.1 hasn't got it.
//! - `dolphin_gles`, `dolphin_cpu_textures`, `dolphin_immediate_xfb`: `PreferGLES = True`, `EnableGPUTextureDecoding =
//!   False`, `ImmediateXFBEnable = True` for GameCube games (Wii too with `dolphin_wii = on`, not measured). start_dolphin_*.sh
//!   copies ROCKNIX's GFX.ini over the player's at every start, so they go into Dolphin's system-code game INI
//!   (`GameSettings/G.ini` for a `G…` disc, `GameConfigLoader GetGameIniFilenames`), written for the game that starts: it
//!   loads before the video backend picks GL or GLES, and below the game's own INIs (`GM4.ini`, `GM4E01.ini`), which win.
//!   A key that Dolphin's own settings for this game set (`GSW.ini`: Rogue Squadron needs `ImmediateXFBEnable = False`,
//!   and about 280 others) is left out, so those fixes stay even where the card's GameSettings copy lacks the file.
//! - `gpu_floor`: the GPU's `min_freq` at its `max_freq` while a standalone game runs at Performance
//!   ([`crate::power::Power::set_gpu_floor`]): the RG556's kernel has no devfreq `performance` governor
//!   (`# CONFIG_DEVFREQ_GOV_PERFORMANCE is not set`), so `simple_ondemand` dropped to 153-686 MHz in scene changes.
//! - `armsx2_next` (off): `POCKETUI_ARMSX2_BIN` names ARMSX2 2.9.7 under `/storage/armsx2-next`, which the card's
//!   `run-emu` (FAST_CORES) puts in place of `/usr/share/armsx2-sa/armsx2-qt`; nothing happens without both.

use std::path::{Path, PathBuf};

use crate::emu_settings::{ini_get, ini_set};
use crate::standalone::Emu;

/// The switches, in pocket-ui's data folder.
pub const FILE: &str = "rg556-tuning";
/// What the INI defaults wrote and what was there before, for the undo.
const NOTE: &str = "rg556-tuning.applied";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lever {
    Ps2Gles,
    Ps2Paltex,
    Ps2GameFixes,
    DolphinGles,
    DolphinCpuTextures,
    DolphinImmediateXfb,
    DolphinWii,
    GpuFloor,
    Armsx2Next,
}

pub const LEVERS: [Lever; 9] = [
    Lever::Ps2Gles,
    Lever::Ps2Paltex,
    Lever::Ps2GameFixes,
    Lever::DolphinGles,
    Lever::DolphinCpuTextures,
    Lever::DolphinImmediateXfb,
    Lever::DolphinWii,
    Lever::GpuFloor,
    Lever::Armsx2Next,
];

impl Lever {
    pub fn key(self) -> &'static str {
        match self {
            Lever::Ps2Gles => "ps2_gles",
            Lever::Ps2Paltex => "ps2_paltex",
            Lever::Ps2GameFixes => "ps2_game_fixes",
            Lever::DolphinGles => "dolphin_gles",
            Lever::DolphinCpuTextures => "dolphin_cpu_textures",
            Lever::DolphinImmediateXfb => "dolphin_immediate_xfb",
            Lever::DolphinWii => "dolphin_wii",
            Lever::GpuFloor => "gpu_floor",
            Lever::Armsx2Next => "armsx2_next",
        }
    }

    /// On without a line in the file: only what the device A/B of 02.12.2026 proved
    /// (scratch-rg556-ps2gc-ab/device-results). SotC's OPHFlagHack: +30 % emulation speed in the intro (8.6k -> 11.2k
    /// frames in 214 s). Off: PreferGLES (Dolphin segfaults within 8 s under Kraid; slower on system Mesa), and the
    /// levers that measured +-0: ARMSX2 GLES, paltex, GPU floor, Dolphin's CPU texture decoding and immediate XFB
    /// (MKDD 1.0x 58.3/58.1, 2.0x 48.4/48.3 fps; SotC within the 1 % spread; Burnout race -1 %). The Wii and the newer
    /// ARMSX2 were not measured.
    pub fn default_on(self) -> bool {
        matches!(self, Lever::Ps2GameFixes)
    }
}

/// The file's switches: `key = on|off` (also 1/0, true/false), `#` comments; `all = off` turns every lever off.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Switches {
    all_off: bool,
    set: Vec<(Lever, bool)>,
}

impl Switches {
    pub fn parse(text: &str) -> Switches {
        let mut s = Switches::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default();
            let Some((key, value)) = line.split_once('=') else { continue };
            let on = match value.trim().to_ascii_lowercase().as_str() {
                "on" | "1" | "true" | "yes" => true,
                "off" | "0" | "false" | "no" => false,
                _ => continue,
            };
            let key = key.trim();
            if key == "all" {
                s.all_off = !on;
            } else if let Some(l) = LEVERS.iter().find(|l| l.key() == key) {
                s.set.retain(|(k, _)| k != l);
                s.set.push((*l, on));
            }
        }
        s
    }

    pub fn on(&self, lever: Lever) -> bool {
        !self.all_off && self.set.iter().find(|(l, _)| *l == lever).map_or(lever.default_on(), |(_, on)| *on)
    }
}

/// The switches as the file has them now (none: every default).
pub fn switches(data: &Path) -> Switches {
    Switches::parse(&std::fs::read_to_string(data.join(FILE)).unwrap_or_default())
}

/// Whether this handheld is the RG556.
pub fn here() -> bool {
    crate::device::current().model == Some(crate::device::Model::Rg556)
}

/// Where the defaults go; a test gives its own folders.
#[derive(Clone, Debug)]
pub struct Paths {
    pub pcsx2_ini: PathBuf,
    pub armsx2_gamesettings: PathBuf,
    /// Dolphin's user GameSettings (`/storage/.config/dolphin-emu/GameSettings`).
    pub dolphin_games: PathBuf,
    /// Dolphin's own game settings: ROCKNIX's copy of Sys in /usr/config and the program's Sys folder.
    pub dolphin_sys_games: Vec<PathBuf>,
    pub system_cfg: PathBuf,
    /// The newer ARMSX2's program (`armsx2_next`).
    pub armsx2_next: PathBuf,
}

impl Paths {
    pub fn device() -> Paths {
        Paths {
            pcsx2_ini: PathBuf::from(crate::emu_settings::PCSX2_INI),
            armsx2_gamesettings: PathBuf::from("/storage/.config/ARMSX2/gamesettings"),
            dolphin_games: PathBuf::from("/storage/.config/dolphin-emu/GameSettings"),
            dolphin_sys_games: vec![
                PathBuf::from("/usr/config/dolphin-emu/GameSettings"),
                PathBuf::from("/usr/share/dolphin-emu/sys/GameSettings"),
            ],
            system_cfg: PathBuf::from(crate::emu_settings::SYSTEM_CFG),
            armsx2_next: PathBuf::from(ARMSX2_NEXT_BIN),
        }
    }
}

/// Where `armsx2-next.sh` (the package part, scratch kit) puts ARMSX2 2.9.7.
pub const ARMSX2_NEXT_BIN: &str = "/storage/armsx2-next/usr/bin/armsx2-qt";
/// The variable the card's run-emu reads for the PS2 program.
pub const ARMSX2_BIN_ENV: &str = "POCKETUI_ARMSX2_BIN";

/// Before a standalone game starts (after `standalone::launch`): the INI defaults of its emulator, and the environment
/// for its start. Nothing anywhere but on the RG556.
pub fn before_start(data: &Path, system: &str, emu: Option<Emu>, rom: &Path) -> Vec<(&'static str, String)> {
    if !here() {
        return Vec::new();
    }
    let sw = switches(data);
    let env = before_start_in(&Paths::device(), data, system, emu, rom, &sw);
    println!("rg556_tuning: {system}: {}", summary(&sw));
    env
}

/// The levers that are on, for the log.
pub fn summary(sw: &Switches) -> String {
    let on: Vec<&str> = LEVERS.iter().filter(|l| sw.on(**l)).map(|l| l.key()).collect();
    if on.is_empty() { "all off".into() } else { on.join(" ") }
}

pub fn before_start_in(paths: &Paths, data: &Path, system: &str, emu: Option<Emu>, rom: &Path, sw: &Switches) -> Vec<(&'static str, String)> {
    match emu {
        Some(Emu::Armsx2) => {
            ps2_files(paths, data, sw);
            ps2_env(paths, sw)
        }
        Some(Emu::Dolphin) => {
            let header = std::fs::File::open(rom).ok().and_then(|mut f| crate::emu_settings::dolphin_game_id_in(&mut f));
            let id = crate::emu_settings::dolphin_settings_id(rom, header);
            dolphin_files(paths, system, rom, id.as_deref(), sw);
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// ARMSX2's environment: GLES first, and the newer program when it is switched on and there.
pub fn ps2_env(paths: &Paths, sw: &Switches) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if sw.on(Lever::Ps2Gles) {
        env.push(("PREFER_GLES_CONTEXT", "1".to_string()));
    }
    if sw.on(Lever::Armsx2Next) && is_program(&paths.armsx2_next) {
        env.push((ARMSX2_BIN_ENV, paths.armsx2_next.to_string_lossy().into_owned()));
    }
    env
}

fn is_program(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Shadow of the Colossus, as ARMSX2 names its per-game INI (`<serial>_<CRC>.ini`): USA and PAL.
pub const SOTC_INIS: [&str; 2] = ["SCUS-97472_C19A374E.ini", "SCES-53326_0F0C4A9C.ini"];

/// One INI default: the lever, the file, `[section] key = value`, and whether only a file without the key gets it (a
/// per-game INI: the player's own) or the key is set once whatever it held (PCSX2.ini: ROCKNIX's stock value).
struct IniDefault<'a> {
    lever: Lever,
    file: PathBuf,
    section: &'a str,
    key: &'a str,
    value: &'a str,
    fill_only: bool,
}

pub fn ps2_files(paths: &Paths, data: &Path, sw: &Switches) {
    let mut defaults = vec![IniDefault {
        lever: Lever::Ps2Paltex,
        file: paths.pcsx2_ini.clone(),
        section: "EmuCore/GS",
        key: "paltex",
        value: "true",
        fill_only: false,
    }];
    for name in SOTC_INIS {
        defaults.push(IniDefault {
            lever: Lever::Ps2GameFixes,
            file: paths.armsx2_gamesettings.join(name),
            section: "EmuCore/Gamefixes",
            key: "OPHFlagHack",
            value: "true",
            fill_only: true,
        });
    }
    let mut note = Note::load(data);
    for d in &defaults {
        note.apply(d, sw.on(d.lever));
    }
    note.save(data);
}

/// The note of what the INI defaults wrote: `lever<TAB>file<TAB>section<TAB>key<TAB>ours<TAB>before` (`before` is
/// `-` where the key was missing, `--` where the whole file was).
#[derive(Default, Debug)]
struct Note {
    rows: Vec<[String; 6]>,
    changed: bool,
}

const MISSING_KEY: &str = "-";
const MISSING_FILE: &str = "--";

impl Note {
    fn load(data: &Path) -> Note {
        let text = std::fs::read_to_string(data.join(NOTE)).unwrap_or_default();
        let rows = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                (f.len() == 6).then(|| std::array::from_fn(|i| f[i].to_string()))
            })
            .collect();
        Note { rows, changed: false }
    }

    fn save(&self, data: &Path) {
        if !self.changed {
            return;
        }
        let path = data.join(NOTE);
        if self.rows.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let text: String = self.rows.iter().map(|r| r.join("\t") + "\n").collect();
        if let Err(e) = crate::fsutil::write_atomic(&path, text.as_bytes()) {
            eprintln!("rg556_tuning: {}: {e}", path.display());
        }
    }

    fn find(&self, d: &IniDefault) -> Option<usize> {
        let file = d.file.to_string_lossy();
        self.rows.iter().position(|r| r[1] == file && r[2] == d.section && r[3] == d.key)
    }

    /// On: sets the value once (never over a per-game value, never again after the player changed it). Off: puts back
    /// what was there while the file still holds our value, and forgets it either way.
    fn apply(&mut self, d: &IniDefault, on: bool) {
        let noted = self.find(d);
        let text = std::fs::read_to_string(&d.file).ok();
        match (on, noted) {
            (true, Some(_)) => {}
            (true, None) => {
                let current = text.as_deref().and_then(|t| ini_get(t, d.section, d.key));
                // PCSX2.ini itself is ARMSX2's to create; a per-game INI may be ours.
                if (text.is_none() && !d.fill_only) || (d.fill_only && current.is_some()) {
                    return;
                }
                let before = match (&text, &current) {
                    (None, _) => MISSING_FILE.to_string(),
                    (Some(_), None) => MISSING_KEY.to_string(),
                    (Some(_), Some(v)) => v.clone(),
                };
                if current.as_deref() == Some(d.value) {
                    return;
                }
                if let Some(dir) = d.file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let new = ini_set(text.as_deref().unwrap_or_default(), d.section, d.key, Some(d.value));
                if crate::fsutil::write_atomic(&d.file, new.as_bytes()).is_ok() {
                    self.rows.push([
                        d.lever.key().to_string(),
                        d.file.to_string_lossy().into_owned(),
                        d.section.to_string(),
                        d.key.to_string(),
                        d.value.to_string(),
                        before,
                    ]);
                    self.changed = true;
                }
            }
            (false, Some(i)) => {
                let Some(text) = text else {
                    self.rows.remove(i);
                    self.changed = true;
                    return;
                };
                if ini_get(&text, d.section, d.key).as_deref() != Some(self.rows[i][4].as_str()) {
                    // The player changed it since: theirs for good. The row stays, so switching on again never sets it.
                    return;
                }
                let row = self.rows[i].clone();
                let back = match row[5].as_str() {
                    MISSING_KEY | MISSING_FILE => None,
                    v => Some(v),
                };
                let new = ini_set(&text, d.section, d.key, back);
                let empty = !new.lines().any(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with('[')
                });
                let done = if row[5] == MISSING_FILE && empty {
                    std::fs::remove_file(&d.file).is_ok()
                } else {
                    crate::fsutil::write_atomic(&d.file, new.as_bytes()).is_ok()
                };
                // The row goes only once the file is back: a failed write is tried again at the next start.
                if done {
                    self.rows.remove(i);
                    self.changed = true;
                } else {
                    eprintln!("rg556_tuning: {} could not be put back; next start tries again", d.file.display());
                }
            }
            (false, None) => {}
        }
    }
}

/// The first line of the system-code INIs pocket-ui writes; a file without it is someone else's and stays untouched.
pub const DOLPHIN_MARK: &str = "# pocket-ui: the RG556's Dolphin defaults (rg556_tuning)";

/// Dolphin's defaults: `[section] key = value` and the lever of each.
const DOLPHIN_DEFAULTS: [(Lever, &str, &str, &str); 3] = [
    (Lever::DolphinGles, "Video_Settings", "PreferGLES", "True"),
    (Lever::DolphinCpuTextures, "Video_Settings", "EnableGPUTextureDecoding", "False"),
    (Lever::DolphinImmediateXfb, "Video_Hacks", "ImmediateXFBEnable", "True"),
];

/// The system-code INI for the game `id` that starts: what is on and not set by the game's own INIs (Dolphin's and the
/// player's), or no file. Every other system-code INI of ours goes when nothing is on.
pub fn dolphin_files(paths: &Paths, system: &str, rom: &Path, id: Option<&str>, sw: &Switches) {
    let platform_on = match system {
        "gamecube" => true,
        "wii" => sw.on(Lever::DolphinWii),
        _ => false,
    };
    // A player who keeps their own GFX.ini (ROCKNIX's "write protect configs" off) keeps its values too.
    let cfg = std::fs::read_to_string(&paths.system_cfg).unwrap_or_default();
    let file = rom.file_name().and_then(|f| f.to_str()).unwrap_or_default();
    let own_gfx = crate::emu_settings::es_get(&cfg, system, file, "write_protect_configs").as_deref() == Some("false");
    let any_on = DOLPHIN_DEFAULTS.iter().any(|(l, ..)| sw.on(*l));
    if !any_on {
        remove_ours_all(&paths.dolphin_games);
    }
    // Dolphin reads the one-letter INI only for a six-character disc ID.
    let Some(id) = id.filter(|id| id.len() == 6 && id.is_ascii()) else { return };
    let path = paths.dolphin_games.join(format!("{}.ini", &id[..1]));
    let theirs = std::fs::read_to_string(&path).is_ok_and(|t| !is_ours(&t));
    if theirs {
        println!("rg556_tuning: {} is not ours, Dolphin defaults left out", path.display());
        return;
    }
    let text = dolphin_text(&dolphin_game_keys(paths, id), sw).filter(|_| platform_on && !own_gfx);
    match text {
        Some(text) => {
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
                let _ = std::fs::create_dir_all(&paths.dolphin_games);
                if let Err(e) = crate::fsutil::write_atomic(&path, text.as_bytes()) {
                    eprintln!("rg556_tuning: {}: {e}", path.display());
                }
            }
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// `[section] key` pairs that the game's own INIs set (three letters, the full ID, its revisions), in Dolphin's Sys
/// folders and the player's: these win over a default.
fn dolphin_game_keys(paths: &Paths, id: &str) -> Vec<(String, String)> {
    // Exact names, no folder listing (Dolphin's GameSettings hold thousands of files): revisions r0-r9 cover Dolphin's own.
    let mut names = vec![format!("{}.ini", &id[..3]), format!("{id}.ini")];
    names.extend((0..10).map(|r| format!("{id}r{r}.ini")));
    let mut keys = Vec::new();
    for dir in paths.dolphin_sys_games.iter().chain(std::iter::once(&paths.dolphin_games)) {
        for name in &names {
            let Ok(text) = std::fs::read_to_string(dir.join(name)) else { continue };
            for (_, section, key, _) in DOLPHIN_DEFAULTS {
                if ini_get(&text, section, key).is_some() {
                    keys.push((section.to_string(), key.to_string()));
                }
            }
        }
    }
    keys
}

/// The INI of ours for the levers that are on and not taken by the game's own; None when nothing is left.
fn dolphin_text(taken: &[(String, String)], sw: &Switches) -> Option<String> {
    let mut text = format!(
        "{DOLPHIN_MARK}\n# Written at each start of a game whose ID begins with this letter; the game's own INI wins.\n\
         # Off: `all = off` or a lever `= off` in /storage/.config/pocket-ui/{FILE}.\n"
    );
    let mut any = false;
    for (lever, section, key, value) in DOLPHIN_DEFAULTS {
        if sw.on(lever) && !taken.iter().any(|(s, k)| s == section && k == key) {
            text = ini_set(&text, section, key, Some(value));
            any = true;
        }
    }
    any.then(|| if text.ends_with('\n') { text } else { text + "\n" })
}

/// A one-letter INI is ours while it has our first line and nothing but our keys: one the player added to stays theirs.
fn is_ours(text: &str) -> bool {
    text.starts_with(DOLPHIN_MARK)
        && text.lines().all(|l| {
            let t = l.trim();
            t.is_empty()
                || t.starts_with('#')
                || DOLPHIN_DEFAULTS.iter().any(|(_, section, key, value)| {
                    // A key of ours with a value the player changed makes the file theirs too (Sol review 3).
                    t == format!("[{section}]") || t.split_once('=').is_some_and(|(k, v)| k.trim() == *key && v.trim() == *value)
                })
        })
}

/// Removes every one-letter INI of ours (all Dolphin levers off).
fn remove_ours_all(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let one_letter = name.len() == 5 && name.ends_with(".ini");
        if one_letter && std::fs::read_to_string(e.path()).is_ok_and(|t| is_ours(&t)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Whether the GPU is held at its top clock while a standalone game plays at Performance (`Power::set_gpu_floor`), from
/// pocket-ui's data folder (`POCKETUI_DATA`, as `app_emu_choice`).
pub fn gpu_floor() -> bool {
    let data = std::env::var_os("POCKETUI_DATA").map_or_else(|| PathBuf::from("/storage/.config/pocket-ui"), PathBuf::from);
    here() && switches(&data).on(Lever::GpuFloor)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every lever but the Wii and the newer ARMSX2 on (the defaults before the device A/B).
    const ALL_ON: &str = "ps2_gles=on\nps2_paltex=on\nps2_game_fixes=on\ndolphin_gles=on\ndolphin_cpu_textures=on\ndolphin_immediate_xfb=on\ngpu_floor=on\n";

    struct Fx {
        dir: crate::testutil::TestDir,
    }

    impl Fx {
        fn new(name: &str) -> Fx {
            Fx { dir: crate::testutil::TestDir::new(name) }
        }
        fn root(&self) -> &Path {
            &self.dir
        }
        fn paths(&self) -> Paths {
            let r = self.root();
            Paths {
                pcsx2_ini: r.join("ARMSX2/inis/PCSX2.ini"),
                armsx2_gamesettings: r.join("ARMSX2/gamesettings"),
                dolphin_games: r.join("dolphin-emu/GameSettings"),
                dolphin_sys_games: vec![r.join("usr-config-dolphin/GameSettings")],
                system_cfg: r.join("system.cfg"),
                armsx2_next: r.join("armsx2-next/usr/bin/armsx2-qt"),
            }
        }
        fn data(&self) -> PathBuf {
            let d = self.root().join("pocket-ui");
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        fn put(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.root().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        }
        fn read(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.root().join(rel)).ok()
        }
        fn switches(&self, text: &str) -> Switches {
            std::fs::write(self.data().join(FILE), text).unwrap();
            switches(&self.data())
        }
    }

    const PCSX2: &str = "[EmuCore/GS]\nRenderer = 12\npaltex = false\nHWDownloadMode = 5\n\n[EmuCore/Speedhacks]\nvuThread = true\n";

    #[test]
    fn switches_default_on_except_wii_and_next_and_all_off_is_the_undo() {
        // Measured 02.12.2026: only SotC's fix is on by itself; Dolphin's GLES crashed, the rest changed nothing.
        let none = Switches::parse("");
        assert!(none.on(Lever::Ps2GameFixes));
        assert!(LEVERS.iter().filter(|l| **l != Lever::Ps2GameFixes).all(|l| !none.on(*l)), "{}", summary(&none));
        let s = Switches::parse("# test\nps2_paltex = on\narmsx2_next=on\nnonsense = off\ngpu_floor = maybe\nps2_game_fixes = off\n");
        assert!(s.on(Lever::Ps2Paltex) && s.on(Lever::Armsx2Next) && !s.on(Lever::GpuFloor) && !s.on(Lever::Ps2GameFixes));
        let off = Switches::parse(&format!("{ALL_ON}all = off\narmsx2_next = on\n"));
        assert!(LEVERS.iter().all(|l| !off.on(*l)), "all = off wins over every lever");
        assert_eq!(summary(&off), "all off");
        // The last line for a key counts.
        assert!(Switches::parse(&format!("{ALL_ON}ps2_gles = off\nps2_gles = on\n")).on(Lever::Ps2Gles));
    }

    #[test]
    fn ps2_env_is_gles_and_the_next_program_only_when_switched_on_and_there() {
        let fx = Fx::new("rg556t-env");
        let p = fx.paths();
        assert_eq!(ps2_env(&p, &Switches::parse(&format!("{ALL_ON}ps2_gles = on"))), vec![("PREFER_GLES_CONTEXT", "1".to_string())]);
        assert!(ps2_env(&p, &Switches::parse("")).is_empty(), "off by default since the device A/B");
        // Switched on but not installed: nothing (run-emu keeps the card's ARMSX2).
        assert!(!ps2_env(&p, &Switches::parse(&format!("{ALL_ON}armsx2_next = on"))).iter().any(|(k, _)| *k == ARMSX2_BIN_ENV));
        let bin = fx.put("armsx2-next/usr/bin/armsx2-qt", "#!/bin/sh\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = ps2_env(&p, &Switches::parse(&format!("{ALL_ON}armsx2_next = on")));
        assert!(env.contains(&(ARMSX2_BIN_ENV, bin.to_string_lossy().into_owned())));
        assert!(!ps2_env(&p, &Switches::parse("")).iter().any(|(k, _)| *k == ARMSX2_BIN_ENV), "off by default");
    }

    #[test]
    fn paltex_is_set_once_kept_when_the_player_changes_it_and_put_back_when_switched_off() {
        let fx = Fx::new("rg556t-paltex");
        let p = fx.paths();
        let data = fx.data();
        fx.put("ARMSX2/inis/PCSX2.ini", PCSX2);
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        let ini = fx.read("ARMSX2/inis/PCSX2.ini").unwrap();
        assert_eq!(ini_get(&ini, "EmuCore/GS", "paltex").as_deref(), Some("true"));
        assert_eq!(ini_get(&ini, "EmuCore/GS", "HWDownloadMode").as_deref(), Some("5"), "other keys stay");
        // Switched off: ROCKNIX's value back, byte for byte.
        ps2_files(&p, &data, &fx.switches(&format!("{ALL_ON}ps2_paltex = off")));
        assert_eq!(fx.read("ARMSX2/inis/PCSX2.ini").unwrap(), PCSX2);
        // On again, then the player turns it off in ARMSX2's menu: never set again, and the undo leaves it.
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        let mine = fx.read("ARMSX2/inis/PCSX2.ini").unwrap().replace("paltex = true", "paltex = false");
        fx.put("ARMSX2/inis/PCSX2.ini", &mine);
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        assert_eq!(fx.read("ARMSX2/inis/PCSX2.ini").unwrap(), mine, "the player's choice wins");
        ps2_files(&p, &data, &fx.switches(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read("ARMSX2/inis/PCSX2.ini").unwrap(), mine);
        // Off and on again (Sol review): the player's choice is still never overwritten.
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        assert_eq!(fx.read("ARMSX2/inis/PCSX2.ini").unwrap(), mine);
    }

    #[test]
    fn no_pcsx2_ini_is_created_before_armsx2_made_its_own() {
        let fx = Fx::new("rg556t-noini");
        ps2_files(&fx.paths(), &fx.data(), &fx.switches(ALL_ON));
        assert_eq!(fx.read("ARMSX2/inis/PCSX2.ini"), None);
    }

    #[test]
    fn sotc_fix_fills_a_missing_key_but_never_overrides_the_players_game_ini() {
        let fx = Fx::new("rg556t-sotc");
        let p = fx.paths();
        let data = fx.data();
        fx.put("ARMSX2/inis/PCSX2.ini", PCSX2);
        // PAL: the player's own Options for this game, with the fix off on purpose.
        let pal = "[EmuCore/Gamefixes]\nOPHFlagHack = false\n\n[EmuCore/GS]\nupscale_multiplier = 2\n";
        fx.put(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[1]), pal);
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        let usa = fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[0])).unwrap();
        assert_eq!(ini_get(&usa, "EmuCore/Gamefixes", "OPHFlagHack").as_deref(), Some("true"));
        assert!(ini_get(&usa, "EmuCore/GS", "upscale_multiplier").is_none(), "only the fix, nothing of the player's choices");
        assert_eq!(fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[1])).unwrap(), pal);
        // The player adds a choice to the USA file later; switched off, only our key goes and their file stays.
        fx.put(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[0]), &(usa.clone() + "\n[EmuCore/GS]\nupscale_multiplier = 1.5\n"));
        ps2_files(&p, &data, &fx.switches(&format!("{ALL_ON}ps2_game_fixes = off")));
        let usa = fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[0])).unwrap();
        assert!(ini_get(&usa, "EmuCore/Gamefixes", "OPHFlagHack").is_none());
        assert_eq!(ini_get(&usa, "EmuCore/GS", "upscale_multiplier").as_deref(), Some("1.5"));
    }

    #[test]
    fn sotc_file_we_created_goes_entirely_with_the_undo() {
        let fx = Fx::new("rg556t-sotc-undo");
        let p = fx.paths();
        let data = fx.data();
        ps2_files(&p, &data, &fx.switches(ALL_ON));
        assert!(fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[0])).is_some());
        ps2_files(&p, &data, &fx.switches(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[0])), None);
        assert_eq!(fx.read(&format!("ARMSX2/gamesettings/{}", SOTC_INIS[1])), None);
    }

    const MKDD: &str = "GM4E01";

    #[test]
    fn dolphin_defaults_go_into_the_system_code_ini_below_the_games_own() {
        let fx = Fx::new("rg556t-dolphin");
        let p = fx.paths();
        // ROCKNIX's copy of Dolphin's Sys settings for MKDD (no graphics keys) and a player's per-game choice.
        fx.put("usr-config-dolphin/GameSettings/GM4.ini", "[Video_Stereoscopy]\nStereoConvergence = 392\n");
        fx.put("dolphin-emu/GameSettings/GM4E01.ini", "[Video_Settings]\nInternalResolution = 3\n");
        // The defaults since the device A/B: no Dolphin lever on, no file.
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(""));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini"), None);
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(ALL_ON));
        let g = fx.read("dolphin-emu/GameSettings/G.ini").unwrap();
        assert!(g.starts_with(DOLPHIN_MARK));
        assert_eq!(ini_get(&g, "Video_Settings", "PreferGLES").as_deref(), Some("True"));
        assert_eq!(ini_get(&g, "Video_Settings", "EnableGPUTextureDecoding").as_deref(), Some("False"));
        assert_eq!(ini_get(&g, "Video_Hacks", "ImmediateXFBEnable").as_deref(), Some("True"));
        assert_eq!(fx.read("dolphin-emu/GameSettings/GM4E01.ini").unwrap(), "[Video_Settings]\nInternalResolution = 3\n");
        // One lever off: its key goes at the next start.
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(&format!("{ALL_ON}dolphin_immediate_xfb = off")));
        let g = fx.read("dolphin-emu/GameSettings/G.ini").unwrap();
        assert!(ini_get(&g, "Video_Hacks", "ImmediateXFBEnable").is_none());
        // All off: the file goes.
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini"), None);
    }

    #[test]
    fn dolphins_own_fix_for_a_game_is_never_overridden() {
        let fx = Fx::new("rg556t-dolphin-fix");
        let p = fx.paths();
        // Rogue Squadron II: Dolphin's Sys sets ImmediateXFBEnable = False; the card's copy lacks the file.
        fx.put("usr-config-dolphin/GameSettings/GSW.ini", "[Video_Hacks]\nImmediateXFBEnable = False\n");
        dolphin_files(&p, "gamecube", Path::new("/r/rs2.iso"), Some("GSWE64"), &Switches::parse(ALL_ON));
        let g = fx.read("dolphin-emu/GameSettings/G.ini").unwrap();
        assert!(ini_get(&g, "Video_Hacks", "ImmediateXFBEnable").is_none(), "Dolphin's per-game fix stays in charge");
        assert_eq!(ini_get(&g, "Video_Settings", "PreferGLES").as_deref(), Some("True"));
        // A revision file of the player's sets GPU texture decoding: theirs too.
        fx.put("dolphin-emu/GameSettings/GSWE64r1.ini", "[Video_Settings]\nEnableGPUTextureDecoding = True\n");
        dolphin_files(&p, "gamecube", Path::new("/r/rs2.iso"), Some("GSWE64"), &Switches::parse(ALL_ON));
        let g = fx.read("dolphin-emu/GameSettings/G.ini").unwrap();
        assert!(ini_get(&g, "Video_Settings", "EnableGPUTextureDecoding").is_none());
        // The next G game gets all three again (the file is written for the game that starts).
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(ALL_ON));
        let g = fx.read("dolphin-emu/GameSettings/G.ini").unwrap();
        assert_eq!(ini_get(&g, "Video_Hacks", "ImmediateXFBEnable").as_deref(), Some("True"));
    }

    #[test]
    fn a_system_code_ini_that_is_not_ours_stays_and_gets_nothing() {
        let fx = Fx::new("rg556t-dolphin-theirs");
        let p = fx.paths();
        // Dolphin's own P.ini (TurboGrafx-16 Virtual Console), copied by ROCKNIX into the user folder.
        let theirs = "[Video_Settings]\nSafeTextureCacheColorSamples = 0\n";
        fx.put("dolphin-emu/GameSettings/P.ini", theirs);
        dolphin_files(&p, "gamecube", Path::new("/r/x.iso"), Some("PZLE01"), &Switches::parse(ALL_ON));
        assert_eq!(fx.read("dolphin-emu/GameSettings/P.ini").unwrap(), theirs);
        dolphin_files(&p, "gamecube", Path::new("/r/x.iso"), Some("PZLE01"), &Switches::parse(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read("dolphin-emu/GameSettings/P.ini").unwrap(), theirs, "the undo leaves it too");
    }

    #[test]
    fn a_one_letter_ini_the_player_added_to_is_theirs() {
        let fx = Fx::new("rg556t-dolphin-edited");
        let p = fx.paths();
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(ALL_ON));
        let edited = fx.read("dolphin-emu/GameSettings/G.ini").unwrap() + "[Video_Enhancements]\nMaxAnisotropy = 2\n";
        fx.put("dolphin-emu/GameSettings/G.ini", &edited);
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(&format!("{ALL_ON}dolphin_gles = off")));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini").unwrap(), edited);
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini").unwrap(), edited, "never deleted");
        // A value of ours that the player changed: theirs as well.
        std::fs::remove_file(fx.root().join("dolphin-emu/GameSettings/G.ini")).unwrap();
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(ALL_ON));
        let changed = fx.read("dolphin-emu/GameSettings/G.ini").unwrap().replace("PreferGLES = True", "PreferGLES = False");
        fx.put("dolphin-emu/GameSettings/G.ini", &changed);
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(""));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini").unwrap(), changed);
    }

    #[test]
    fn wii_only_when_switched_on_and_own_gfx_ini_keeps_its_values() {
        let fx = Fx::new("rg556t-dolphin-wii");
        let p = fx.paths();
        dolphin_files(&p, "wii", Path::new("/r/mkwii.wbfs"), Some("RMCE01"), &Switches::parse(ALL_ON));
        assert_eq!(fx.read("dolphin-emu/GameSettings/R.ini"), None, "Wii is not measured: off by default");
        dolphin_files(&p, "wii", Path::new("/r/mkwii.wbfs"), Some("RMCE01"), &Switches::parse(&format!("{ALL_ON}dolphin_wii = on")));
        assert!(fx.read("dolphin-emu/GameSettings/R.ini").is_some());
        // The player keeps their own GFX.ini for GameCube (ROCKNIX's write_protect_configs=false): no defaults.
        fx.put("system.cfg", "gamecube.write_protect_configs=false\n");
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(ALL_ON));
        assert_eq!(fx.read("dolphin-emu/GameSettings/G.ini"), None);
        // A DOL/ELF has no six-letter ID: Dolphin reads no one-letter INI for it, nothing to write.
        dolphin_files(&p, "gamecube", Path::new("/r/x.elf"), Some("ID-x"), &Switches::parse(ALL_ON));
        assert_eq!(fx.read("dolphin-emu/GameSettings/I.ini"), None);
        // Every Dolphin lever off: every one-letter INI of ours goes, also another letter's.
        dolphin_files(&p, "gamecube", Path::new("/r/mkdd.iso"), Some(MKDD), &Switches::parse(&format!("{ALL_ON}all = off")));
        assert_eq!(fx.read("dolphin-emu/GameSettings/R.ini"), None);
    }

    #[test]
    fn other_emulators_get_nothing() {
        let fx = Fx::new("rg556t-other");
        let env = before_start_in(&fx.paths(), &fx.data(), "3ds", Some(Emu::Azahar), Path::new("/r/x.3ds"), &Switches::parse(""));
        assert!(env.is_empty());
        assert!(std::fs::read_dir(fx.root()).unwrap().flatten().all(|e| e.file_name() == "pocket-ui"));
    }
}
