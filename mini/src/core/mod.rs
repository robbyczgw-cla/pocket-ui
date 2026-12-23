//! pocket-mini-core: the built-in player (Settings > Games > Built-in player, on for a new install). A game is played by
//! this same program, started again as `pocket-mini --play …` in the shelf's place (`exec`, the same process): the
//! shelf's memory is gone while the game runs, and the player becomes the shelf again (`exec`) when the game ends.
//! The same on Allium (as an app and as the home screen) and on OnionOS: no other program, no script in between.
//!
//! The cores are the system's own RetroArch cores on the card (`RetroArch/.retroarch/cores/<name>_libretro.so`): the
//! core Allium's `cores.toml` names for the console, or the one OnionOS's `Emu/<SYSTEM>/launch.sh` loads. Nothing is
//! bundled. Battery saves, clocks and states have private paths (`saves`).
//!
//! Whatever the player cannot play (no RetroArch core for the system, the core's file missing, a core that needs
//! OpenGL, a core that does not load the game) goes to the system's own launcher exactly as with the player off,
//! before anything is shown.

pub mod clock;
pub mod host;
pub mod menu;
pub mod play;
pub mod saves;
pub mod resolver;
pub mod video;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

/// The argument that starts the player (`main`).
pub const PLAY_ARG: &str = "--play";

/// Where the system's RetroArch keeps its cores: `$POCKET_MINI_CORES_DIR` (config.sh) first, then RetroArch's folder
/// on the card (Allium and OnionOS both keep RetroArch there).
pub fn core_dirs(sd: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("POCKET_MINI_CORES_DIR").filter(|d| !d.is_empty()) {
        v.push(PathBuf::from(d));
    }
    v.push(sd.join("RetroArch/.retroarch/cores"));
    v
}

/// The core file of RetroArch's core `name` ("gpsp" → `gpsp_libretro.so`) in the first folder that has it.
pub fn find_core(sd: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains('/') {
        return Err(format!("no RetroArch core name ({name:?})"));
    }
    let file = format!("{name}_libretro.so");
    let dirs = core_dirs(sd);
    dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file()).ok_or_else(|| format!("{file} is in none of {}", dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")))
}

/// The RetroArch core an OnionOS launch script loads (`-L …/<name>_libretro.so`): its name.
pub fn core_in_script(script: &str) -> Option<String> {
    let at = script.find("_libretro.so")?;
    let head = &script[..at];
    let start = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
    let name = &head[start..];
    (!name.is_empty()).then(|| name.to_string())
}

/// The core file for `rom` on this card's system, or why the player cannot play it.
/// Uses [`crate::core_registry::resolve_core_for_rom`] first for known systems (respecting Allium/OnionOS
/// overrides, curated Cortex-A7 priority, and both `.allium/cores` and `RetroArch/.retroarch/cores`),
/// falling back to the card's launcher config for custom systems.
pub fn core_for_system(os: crate::os::Os, sd: &Path, system: &str, rom: &Path, allium: Option<&crate::launch::Allium>) -> Result<PathBuf, String> {
    if let Some(resolved) = crate::core_registry::resolve_core_for_rom(sd, os, system, Some(rom)) {
        return Ok(resolved.so_path);
    }
    core_for(os, sd, rom, allium)
}

/// The core file for `rom` on this card's system, or why the player cannot play it.
pub fn core_for(os: crate::os::Os, sd: &Path, rom: &Path, allium: Option<&crate::launch::Allium>) -> Result<PathBuf, String> {
    let name = match os {
        crate::os::Os::Onion => {
            let onion = crate::launch::Onion::new(sd);
            let script = onion.launch_script(rom).ok_or_else(|| format!("no OnionOS system has {}", rom.display()))?;
            let text = std::fs::read_to_string(&script).map_err(|e| format!("{}: {e}", script.display()))?;
            core_in_script(&text).ok_or_else(|| format!("{} starts no RetroArch core", script.display()))?
        }
        _ => {
            let owned;
            let a = match allium {
                Some(a) => a,
                None => {
                    owned = crate::launch::Allium::new(sd);
                    &owned
                }
            };
            a.retroarch_core(rom).ok_or_else(|| format!("Allium starts {} without RetroArch", rom.display()))?
        }
    };
    find_core(sd, &name)
}

fn is_default_pt_strength(strength: &crate::core_video::PtStrength) -> bool {
    *strength == crate::core_video::PtStrength::Authentic
}

/// Per-system Picture and Look choices persisted inside `<data>/player.json`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SystemPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<video::Fit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<video::PictureLook>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pt_strength: Option<crate::core_video::PtStrength>,
}

/// The player's own choices, kept in `<data>/player.json`: the picture's fit, look and Pixel Transparency
/// strength (remembered per system with global fallback), Micro-Rewind, Auto-resume, and the fast-forward
/// speed MENU + R2 turns on.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub fit: video::Fit,
    pub look: video::PictureLook,
    #[serde(skip_serializing_if = "is_default_pt_strength")]
    pub pt_strength: crate::core_video::PtStrength,
    pub speed: u8,
    pub rewind: bool,
    pub auto_resume: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub systems: std::collections::BTreeMap<String, SystemPrefs>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            fit: video::Fit::Aspect,
            look: video::PictureLook::Clean,
            pt_strength: crate::core_video::PtStrength::Authentic,
            speed: 2,
            rewind: true,
            auto_resume: true,
            systems: std::collections::BTreeMap::new(),
        }
    }
}

impl Prefs {
    pub fn load(data: &Path) -> Prefs {
        let mut p: Prefs = std::fs::read(data.join("player.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !(2..=3).contains(&p.speed) {
            p.speed = 2;
        }
        p
    }

    fn picture_for(&self, key: &str) -> (video::Fit, video::PictureLook, crate::core_video::PtStrength) {
        let local = self.systems.get(key).copied().unwrap_or_default();
        (
            local.fit.unwrap_or(self.fit),
            local.look.unwrap_or(self.look).for_system_id(key),
            local.pt_strength.unwrap_or(self.pt_strength),
        )
    }

    pub fn load_for(data: &Path, system: &str) -> Prefs {
        let mut p = Self::load(data);
        (p.fit, p.look, p.pt_strength) = p.picture_for(&system.trim().to_ascii_lowercase());
        p
    }

    pub fn save_for(&self, data: &Path, system: &str) {
        // The player holds the effective picture, including any LCD fallback. Only a
        // change to a particular setting should stop it inheriting the default.
        let mut saved = Self::load(data);
        let key = system.trim().to_ascii_lowercase();
        let (fit, look, pt_strength) = saved.picture_for(&key);
        let new_look = self.look.for_system_id(&key);
        if !key.is_empty() && (self.fit != fit || new_look != look || self.pt_strength != pt_strength) {
            let local = saved.systems.entry(key).or_default();
            if self.fit != fit {
                local.fit = Some(self.fit);
            }
            if new_look != look {
                local.look = Some(new_look);
            }
            if self.pt_strength != pt_strength {
                local.pt_strength = Some(self.pt_strength);
            }
        }
        saved.speed = self.speed;
        saved.save(data);
    }

    pub fn save(&self, data: &Path) {
        let _ = saves::write_atomic(&data.join("player.json"), serde_json::to_string(self).unwrap_or_default().as_bytes());
    }
}

/// Builds a [`crate::core_registry::CoreOptionsMap`] seeded with curated Cortex-A7 60 FPS defaults for
/// `(core_name, system)`, then layered with RetroArch's `<core>.opt` and per-game `<game>.opt` overrides.
pub fn build_options(sd: &Path, core_name: &str, library: &str, system: &str, rom: &Path) -> crate::core_registry::CoreOptionsMap {
    let mut map = crate::core_registry::CoreOptionsMap::new(core_name, system);
    let dir = sd.join("RetroArch/.retroarch/config").join(library);
    let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // Core-wide overrides first, then per-game overrides so game-specific `.opt` wins.
    map.load_opt_file(&dir.join(format!("{library}.opt")));
    map.load_opt_file(&dir.join(format!("{stem}.opt")));
    map
}
