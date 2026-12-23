//! Resolve a card save only from the selected core and the game's own configuration.
//! Index collisions once per batch. A directory read failure cannot prove uniqueness.
use super::saves::{self, Paths};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Resolver {
    pub(crate) sd: PathBuf,
    games: HashMap<String, Vec<PathBuf>>,
    os: crate::os::Os,
    pub(crate) data: PathBuf,
    builtin: bool,
}

impl Resolver {
    pub fn new(sd: &Path, data: &Path) -> Result<Self, String> {
        Self::focused(sd, data, crate::settings::Settings::load(data).builtin_player, &[])
    }

    /// The player only needs the groups of the games shown. Scan all names
    /// for collisions without keeping a second copy of the card's library.
    pub fn focused(sd: &Path, data: &Path, builtin: bool, roms: &[&Path]) -> Result<Self, String> {
        let mut r = Self {
            sd: sd.into(),
            games: HashMap::new(),
            os: crate::os::detect(sd),
            data: data.into(),
            builtin,
        };
        let names = roms
            .iter()
            .map(|p| p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase())
            .collect::<Vec<_>>();
        r.scan(&sd.join("Roms"), 0, &[], &names).map_err(|e| e.to_string())?;
        Ok(r)
    }

    fn scan(&mut self, dir: &Path, depth: usize, exts: &[&str], names: &[String]) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| std::io::Error::other("Unreadable game name"))?;
            if name.starts_with('.') || ["imgs", "guides", "spines"].iter().any(|d| d.eq_ignore_ascii_case(name)) {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(std::io::Error::other("Linked ROM path"));
            }
            if kind.is_dir() && depth < 2 {
                let allowed = if depth == 0 {
                    crate::library::system_of_folder(name).map_or(&[][..], |v| v.1)
                } else {
                    exts
                };
                self.scan(&entry.path(), depth + 1, allowed, names)?;
            } else if depth > 0 && kind.is_file() {
                let Some((stem, ext)) = name.rsplit_once('.') else { continue };
                if exts.iter().any(|v| v.eq_ignore_ascii_case(ext))
                    || (exts.is_empty() && !matches!(ext, "cfg" | "srm" | "rtc" | "sav" | "json" | "png" | "txt") && !ext.starts_with("state"))
                {
                    let key = stem.to_lowercase();
                    if names.is_empty() || names.contains(&key) {
                        self.games.entry(key).or_default().push(entry.path());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn library(&self, system: &str, rom: &Path) -> Result<(PathBuf, String), String> {
        let folder = rom
            .strip_prefix(self.sd.join("Roms"))
            .ok()
            .and_then(|p| p.iter().next())
            .and_then(|s| s.to_str())
            .ok_or("Unknown game system")?;
        if crate::library::system_of_folder(folder).is_some_and(|(slug, _)| slug != system) {
            return Err("System does not match game".into());
        }
        let file = if self.builtin || self.os == crate::os::Os::Unknown {
            super::core_for_system(self.os, &self.sd, system, rom, None)?
        } else {
            super::core_for(self.os, &self.sd, rom, None)?
        };
        let library = library_for(&self.data, &file)?;
        Ok((file, library))
    }

    pub fn selected(&self, system: &str, rom: &Path) -> Result<Paths, String> {
        let (_, library) = self.library(system, rom)?;
        self.resolve(rom, &library)
    }

    pub fn resolve(&self, rom: &Path, library: &str) -> Result<Paths, String> {
        let stem = rom.file_stem().and_then(|s| s.to_str()).ok_or("Missing ROM name")?;
        let group = self.games.get(&stem.to_lowercase()).ok_or("Game outside library")?;
        if !group.iter().any(|p| p == rom) || saves::sanitize(stem, "") != stem || saves::sanitize(library, "") != library || library.is_empty() {
            return Err("Unclear game or core name".into());
        }
        let paths = self.targets(rom, library)?;
        for other in group.iter().filter(|p| *p != rom) {
            let folder = other
                .strip_prefix(self.sd.join("Roms"))
                .ok()
                .and_then(|p| p.iter().next())
                .and_then(|s| s.to_str())
                .ok_or("Unknown system")?;
            let system = crate::library::system_of_folder(folder).ok_or("Ambiguous game")?.0;
            let (_, lib) = self.library(system, other)?;
            let alt = self.targets(other, &lib)?;
            let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
            if same(&paths.saves, &alt.saves) || same(&paths.states, &alt.states) {
                return Err("Two games share a save path".into());
            }
        }
        // A shared name (including a FAT alias) proves no ownership. The launcher
        // may see other roots, other cores and a different set of games.
        let rel = rom.strip_prefix(&self.sd).map_err(|_| "Game outside card")?;
        let profile = paths.saves.strip_prefix(&self.sd).map_err(|_| "Profile outside card")?;
        let mut private = private_paths(&self.sd, &self.data, rel, library, profile)?;
        private.profile_by_core = paths.profile_by_core;
        private.private = Some(saves::Private {
            sd: self.sd.clone(), data: self.data.clone(), rom: rel.to_owned(), library: library.into(),
            profile: profile.to_owned(), auto: paths.auto(),
        });
        Ok(private)
    }

    fn targets(&self, rom: &Path, library: &str) -> Result<Paths, String> {
        let folder = rom
            .strip_prefix(self.sd.join("Roms"))
            .ok()
            .and_then(|p| p.iter().next())
            .ok_or("Unknown game system")?;
        let config = self.sd.join("Roms").join(folder).join("config.json");
        if !saves::vacant(&config) {
            let bytes = saves::read_bounded(&config, 256 << 10).map_err(|e| e.to_string())?;
            let config: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if !config.is_object() || config.get("core").is_some_and(|c| !c.is_string()) {
                return Err("Invalid core setting".into());
            }
        }
        let sd = &self.sd;
        if rom.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            let entry = pocket_ui::archive::picked_entry(rom, &[])?;
            if entry.link_or_dir || Path::new(&entry.name).file_stem() != rom.file_stem() {
                return Err("Unclear archive save name".into());
            }
        }
        if self.os == crate::os::Os::Onion {
            if let Some(script) = crate::launch::Onion::new(sd).launch_script(rom) {
                let script = std::fs::read_to_string(script).map_err(|e| e.to_string())?;
                if script
                    .lines()
                    .filter(|l| !l.trim_start().starts_with('#'))
                    .flat_map(str::split_whitespace)
                    .any(|w| matches!(w, "-c" | "-s" | "-S") || ["--config", "--appendconfig", "--save", "--savestate"].iter().any(|v| w.starts_with(v)))
                {
                    return Err("Custom launch save settings".into());
                }
            }
        }
        let cfg = saves::RaSaveCfg::read(sd, library, rom);
        if cfg.invalid {
            return Err("Invalid save configuration".into());
        }
        let (paths, _) = Paths::configured(sd, library, rom, cfg);
        for dir in [&paths.saves, &paths.states] {
            let mut p = sd.clone();
            for part in dir.strip_prefix(sd).map_err(|_| "Unknown profile")? {
                p.push(part);
                if !saves::vacant(&p) && !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
                    return Err("Unclear profile folder".into());
                }
            }
        }
        Ok(paths)
    }
}

/// The profile is part of the key only. Replay never uses it as a write path.
pub fn private_paths(sd: &Path, data: &Path, rel: &Path, library: &str, profile: &Path) -> Result<Paths, String> {
    let stem = rel.file_stem().and_then(|s| s.to_str()).ok_or("Missing ROM name")?;
    if !rel.starts_with("Roms") || rel.components().count() < 3
        || rel.components().chain(profile.components()).any(|c| !matches!(c, std::path::Component::Normal(_)))
        || stem.is_empty() || saves::sanitize(stem, "") != stem || library.is_empty() || saves::sanitize(library, "") != library {
        return Err("Invalid save identity".into());
    }
    use sha2::Digest;
    let key = serde_json::to_vec(&(rel, library, profile)).map_err(|e| e.to_string())?;
    let root = data.join("games-v2").join(format!("{:x}", sha2::Sha256::digest(key)));
    let paths = Paths { saves: root.join("battery"), states: root.join("slots"), stem: stem.into(), profile_by_core: false, private: None };
    for dir in [&paths.saves, &paths.states] {
        crate::savecare::directory(sd, dir, false)?;
    }
    Ok(paths)
}

pub fn library_for(data: &Path, file: &Path) -> Result<String, String> {
    let name = crate::core_registry::normalize_core_name(&file.to_string_lossy());
    let record = core_record(data, file);
    let library = if saves::vacant(&record) {
        let library = crate::core_registry::retroarch_library_name(&name);
        if library == name {
            return Err("Unknown core library".into());
        }
        library
    } else {
        let bytes = saves::read_bounded(&record, 1024).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|e| e.to_string())?
    };
    if library.is_empty() || saves::sanitize(&library, "") != library {
        return Err("Invalid core library".into());
    }
    Ok(library)
}

/// Prefer the name the installed library actually returned, including custom builds.
fn core_record(data: &Path, file: &Path) -> PathBuf {
    let (size, time) = crate::core_rewind::size_and_mtime_ns(file);
    data.join("core-names").join(format!("{:016x}-{size}-{time}", crate::ui::seed(file)))
}

pub fn remember(data: &Path, file: &Path, library: &str) -> Result<(), String> {
    let path = core_record(data, file);
    if !saves::read_bounded(&path, 1024).is_ok_and(|b| b == library.as_bytes()) {
        saves::write_atomic(&path, library.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
