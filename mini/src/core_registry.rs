//! Core discovery, BIOS checks, RetroArch-compatible save/state paths and Cortex-A7 core options
//! for pocket-ui mini on Allium and OnionOS.
//!
//! Both Allium and OnionOS keep RetroArch libretro cores under `RetroArch/.retroarch/cores/`
//! (Allium may also place cores under `.allium/cores/`), BIOS files under `BIOS/`, and sorted
//! saves/states under `Saves/CurrentProfile/{saves,states}/<LibraryName>/`.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};

use crate::os::Os;

/// Resolved libretro core and its compatible directories on the SD card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedCore {
    /// Full path to the `<core>_libretro.so` shared object on the card.
    pub so_path: PathBuf,
    /// Canonical core stem without `_libretro.so` (e.g. `"gpsp"`, `"pcsx_rearmed"`).
    pub core_name: String,
    /// RetroArch `library_name` subfolder for sorted saves/states (e.g. `"gpSP"`, `"PCSX-ReARMed"`).
    pub library_name: String,
    /// Card BIOS directory (`<sd_root>/BIOS`).
    pub bios_dir: PathBuf,
    /// RetroArch-compatible battery save directory (`<sd_root>/Saves/CurrentProfile/saves/<library_name>`).
    pub save_dir: PathBuf,
    /// RetroArch-compatible save-state directory (`<sd_root>/Saves/CurrentProfile/states/<library_name>`).
    pub state_dir: PathBuf,
    /// BIOS filenames relevant to this system (informational warning list).
    pub need_bios: &'static [&'static str],
    /// BIOS filenames from `need_bios` that were not found in `bios_dir` (empty when satisfied).
    pub missing_bios: Vec<String>,
    /// True for memory-heavy cores (e.g. PS1, mGBA, FBNeo) that benefit from swap on 128 MB devices.
    pub needs_swap: bool,
}

impl ResolvedCore {
    /// RetroArch-compatible battery save file path (`<save_dir>/<rom_stem>.srm`).
    pub fn save_path(&self, rom_stem: &str) -> PathBuf {
        self.save_dir.join(format!("{rom_stem}.srm"))
    }

    /// RetroArch-compatible real-time clock file path (`<save_dir>/<rom_stem>.rtc`).
    pub fn rtc_path(&self, rom_stem: &str) -> PathBuf {
        self.save_dir.join(format!("{rom_stem}.rtc"))
    }

    /// RetroArch-compatible save-state path:
    /// `None` -> `<rom_stem>.state.auto`, `Some(0)` -> `<rom_stem>.state`, `Some(n)` -> `<rom_stem>.state<n>`.
    pub fn state_path(&self, rom_stem: &str, slot: Option<u32>) -> PathBuf {
        match slot {
            None => self.state_dir.join(format!("{rom_stem}.state.auto")),
            Some(0) => self.state_dir.join(format!("{rom_stem}.state")),
            Some(n) => self.state_dir.join(format!("{rom_stem}.state{n}")),
        }
    }

    /// RetroArch-compatible save-state thumbnail path (`<state_path>.png`), matching `shots.rs`.
    pub fn state_thumb_path(&self, rom_stem: &str, slot: Option<u32>) -> PathBuf {
        let mut s = self.state_path(rom_stem, slot).into_os_string();
        s.push(".png");
        PathBuf::from(s)
    }
}

#[derive(Clone, Copy)]
enum BiosPolicy {
    None,
    /// Every file in `files` should exist (e.g. FDS, PCE-CD, regional Sega CD BIOS).
    All(&'static [&'static str]),
    /// Any one file in `alternatives` satisfies the requirement; if none exists, report `reported`.
    AnyOf {
        reported: &'static [&'static str],
        alternatives: &'static [&'static str],
    },
}

struct SystemSpec {
    canonical: &'static str,
    aliases: &'static [&'static str],
    /// Folder names used in `Roms/<DIR>` (Allium) and `Emu/<DIR>` (OnionOS).
    folders: &'static [&'static str],
    /// Preferred Cortex-A7 core `.so` filenames, fastest/best first.
    cores: &'static [&'static str],
    bios: BiosPolicy,
}

const SYSTEM_SPECS: &[SystemSpec] = &[
    SystemSpec {
        canonical: "gba",
        aliases: &["gba"],
        folders: &["GBA"],
        cores: &["gpsp_libretro.so", "mgba_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "gb",
        aliases: &["gb", "sgb"],
        folders: &["GB", "SGB"],
        cores: &["gambatte_libretro.so", "sameboy_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "gbc",
        aliases: &["gbc"],
        folders: &["GBC"],
        cores: &["gambatte_libretro.so", "sameboy_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "nes",
        aliases: &["nes", "fc", "famicom"],
        folders: &["FC", "NES"],
        cores: &["fceumm_libretro.so", "nestopia_libretro.so", "quicknes_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "fds",
        aliases: &["fds"],
        folders: &["FDS"],
        cores: &["fceumm_libretro.so", "nestopia_libretro.so", "quicknes_libretro.so"],
        bios: BiosPolicy::All(&["disksys.rom"]),
    },
    SystemSpec {
        canonical: "snes",
        aliases: &["snes", "sfc"],
        folders: &["SFC", "SNES"],
        cores: &[
            "snes9x2005_plus_libretro.so",
            "snes9x2005_libretro.so",
            "snes9x_libretro.so",
            "supafaust_libretro.so",
            "mednafen_supafaust_libretro.so",
        ],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "megadrive",
        aliases: &["md", "megadrive", "genesis"],
        folders: &["MD", "GENESIS"],
        cores: &["genesis_plus_gx_libretro.so", "picodrive_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "mastersystem",
        aliases: &["sms", "mastersystem", "ms"],
        folders: &["MS", "SMS"],
        cores: &["genesis_plus_gx_libretro.so", "picodrive_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "gamegear",
        aliases: &["gg", "gamegear"],
        folders: &["GG"],
        cores: &["genesis_plus_gx_libretro.so", "picodrive_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "segacd",
        aliases: &["segacd", "megacd", "scd"],
        folders: &["SEGACD", "MEGACD"],
        cores: &["genesis_plus_gx_libretro.so", "picodrive_libretro.so"],
        bios: BiosPolicy::All(&["bios_CD_U.bin", "bios_CD_E.bin", "bios_CD_J.bin"]),
    },
    SystemSpec {
        canonical: "sega32x",
        aliases: &["sega32x", "32x", "thirtytwox"],
        folders: &["THIRTYTWOX", "SEGA32X", "32X"],
        cores: &["picodrive_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "psx",
        aliases: &["psx", "ps1", "ps"],
        folders: &["PS", "PSX", "PS1"],
        cores: &["pcsx_rearmed_libretro.so"],
        bios: BiosPolicy::AnyOf {
            reported: &["scph5501.bin", "psxonpsp660.bin"],
            alternatives: &[
                "scph5501.bin",
                "psxonpsp660.bin",
                "scph1001.bin",
                "scph5500.bin",
                "scph5502.bin",
                "scph7001.bin",
            ],
        },
    },
    SystemSpec {
        canonical: "pcengine",
        aliases: &["pce", "tg16", "pcengine"],
        folders: &["PCE", "TG16"],
        cores: &["mednafen_pce_fast_libretro.so", "mednafen_supergrafx_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "pcecd",
        aliases: &["pcecd", "pcenginecd", "tgcd", "tg-cd"],
        folders: &["PCECD", "TGCD"],
        cores: &["mednafen_pce_fast_libretro.so", "mednafen_supergrafx_libretro.so"],
        bios: BiosPolicy::All(&["syscard3.pce"]),
    },
    SystemSpec {
        canonical: "sgfx",
        aliases: &["sgfx", "supergrafx"],
        folders: &["SGFX", "SUPERGRAFX"],
        cores: &["mednafen_pce_fast_libretro.so", "mednafen_supergrafx_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "ngp",
        aliases: &["ngp", "ngpc"],
        folders: &["NGP", "NGPC"],
        cores: &["mednafen_ngp_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "wonderswan",
        aliases: &["ws", "wsc", "wonderswan", "wonderswancolor"],
        folders: &["WS", "WSC"],
        cores: &["mednafen_wswan_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "atarilynx",
        aliases: &["lynx", "atarilynx"],
        folders: &["LYNX"],
        cores: &["handy_libretro.so", "mednafen_lynx_libretro.so"],
        bios: BiosPolicy::All(&["lynxboot.img"]),
    },
    SystemSpec {
        canonical: "atari2600",
        aliases: &["atari2600", "atari", "a2600"],
        folders: &["ATARI", "A2600", "ATARI2600"],
        cores: &["stella2014_libretro.so", "stella_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "atari7800",
        aliases: &["atari7800", "a7800", "seventyeighthundred"],
        folders: &["SEVENTYEIGHTHUNDRED", "ATARI7800", "A7800"],
        cores: &["prosystem_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "arcade",
        aliases: &["arcade", "fba", "fbneo", "mame"],
        folders: &["ARCADE", "FBNEO", "FBA", "MAME"],
        cores: &["fbneo_libretro.so", "fbalpha2012_libretro.so", "mame2003_plus_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "neogeo",
        aliases: &["neogeo"],
        folders: &["NEOGEO"],
        cores: &[
            "fbneo_libretro.so",
            "fbalpha2012_libretro.so",
            "mame2003_plus_libretro.so",
            "fbalpha2012_neogeo_libretro.so",
        ],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "cps1",
        aliases: &["cps1"],
        folders: &["CPS1"],
        cores: &[
            "fbneo_libretro.so",
            "fbalpha2012_libretro.so",
            "mame2003_plus_libretro.so",
            "fbalpha2012_cps1_libretro.so",
        ],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "cps2",
        aliases: &["cps2"],
        folders: &["CPS2"],
        cores: &[
            "fbneo_libretro.so",
            "fbalpha2012_libretro.so",
            "mame2003_plus_libretro.so",
            "fbalpha2012_cps2_libretro.so",
        ],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "cps3",
        aliases: &["cps3"],
        folders: &["CPS3"],
        cores: &[
            "fbneo_libretro.so",
            "fbalpha2012_libretro.so",
            "mame2003_plus_libretro.so",
            "fbalpha2012_cps3_libretro.so",
        ],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "pico8",
        aliases: &["pico8", "pico"],
        folders: &["PICO", "PICO8"],
        cores: &["fake08_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "pokemini",
        aliases: &["pokemini", "poke", "pkm"],
        folders: &["POKE", "POKEMINI", "PKM"],
        cores: &["pokemini_libretro.so"],
        bios: BiosPolicy::None,
    },
    SystemSpec {
        canonical: "virtualboy",
        aliases: &["virtualboy", "vb"],
        folders: &["VB", "VIRTUALBOY"],
        cores: &["mednafen_vb_libretro.so"],
        bios: BiosPolicy::None,
    },
];

fn find_spec(system_slug: &str) -> Option<&'static SystemSpec> {
    let norm = system_slug.trim();
    if norm.is_empty() {
        return None;
    }
    SYSTEM_SPECS.iter().find(|s| {
        s.canonical.eq_ignore_ascii_case(norm)
            || s.aliases.iter().any(|a| a.eq_ignore_ascii_case(norm))
            || s.folders.iter().any(|f| f.eq_ignore_ascii_case(norm))
    })
}

/// Normalizes a core identifier (`"mgba"`, `"mgba_libretro"`, `"/path/to/mgba_libretro.so"`)
/// into its canonical stem (`"mgba"`).
pub fn normalize_core_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c| matches!(c, '"' | '\''));
    let file = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let no_so = file.strip_suffix(".so").unwrap_or(file);
    let stem = no_so.strip_suffix("_libretro").unwrap_or(no_so);
    stem.to_ascii_lowercase()
}

/// Converts any core name or filename into `<stem>_libretro.so`.
fn to_so_filename(raw: &str) -> Option<String> {
    let stem = normalize_core_name(raw);
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return None;
    }
    Some(format!("{stem}_libretro.so"))
}

/// Maps a canonical core stem to the exact RetroArch `library_name` directory used by
/// Allium and OnionOS under `Saves/CurrentProfile/{saves,states}/<LibraryName>/`.
pub fn retroarch_library_name(core_name: &str) -> String {
    match normalize_core_name(core_name).as_str() {
        "gpsp" => "gpSP".to_string(),
        "mgba" => "mGBA".to_string(),
        "gambatte" => "Gambatte".to_string(),
        "sameboy" => "SameBoy".to_string(),
        "fceumm" => "FCEUmm".to_string(),
        "nestopia" => "Nestopia".to_string(),
        "quicknes" => "QuickNES".to_string(),
        "snes9x2005_plus" => "Snes9x 2005 Plus".to_string(),
        "snes9x2005" => "Snes9x 2005".to_string(),
        "snes9x2010" => "Snes9x 2010".to_string(),
        "snes9x2002" => "Snes9x 2002".to_string(),
        "snes9x" => "Snes9x".to_string(),
        "supafaust" | "mednafen_supafaust" => "Supafaust".to_string(),
        "genesis_plus_gx" => "Genesis Plus GX".to_string(),
        "picodrive" => "PicoDrive".to_string(),
        "pcsx_rearmed" => "PCSX-ReARMed".to_string(),
        "mednafen_pce_fast" => "Beetle PCE Fast".to_string(),
        "mednafen_supergrafx" => "Beetle SuperGrafx".to_string(),
        "mednafen_ngp" => "Beetle NeoPop".to_string(),
        "mednafen_wswan" => "Beetle WonderSwan".to_string(),
        "handy" => "Handy".to_string(),
        "mednafen_lynx" => "Beetle Lynx".to_string(),
        "stella2014" => "Stella 2014".to_string(),
        "stella" => "Stella".to_string(),
        "prosystem" => "ProSystem".to_string(),
        "fbneo" => "FinalBurn Neo".to_string(),
        "fbalpha2012"
        | "fbalpha2012_neogeo"
        | "fbalpha2012_cps1"
        | "fbalpha2012_cps2"
        | "fbalpha2012_cps3" => "FB Alpha 2012".to_string(),
        "mame2003_plus" => "MAME 2003-Plus".to_string(),
        "fake08" => "fake-08".to_string(),
        "pokemini" => "PokeMini".to_string(),
        "mednafen_vb" => "Beetle VB".to_string(),
        other => other.to_string(),
    }
}

fn core_needs_swap(core_name: &str) -> bool {
    matches!(
        normalize_core_name(core_name).as_str(),
        "pcsx_rearmed"
            | "mgba"
            | "fbneo"
            | "fbalpha2012"
            | "fbalpha2012_neogeo"
            | "fbalpha2012_cps1"
            | "fbalpha2012_cps2"
            | "fbalpha2012_cps3"
    )
}

/// Core search directories on the card in priority order for the detected OS.
fn core_search_dirs(sd_root: &Path, os_kind: Os) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("POCKET_MINI_CORES_DIR").filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(d));
    }
    match os_kind {
        Os::Onion => {
            dirs.push(sd_root.join("RetroArch/.retroarch/cores"));
            dirs.push(sd_root.join(".allium/cores"));
        }
        Os::Allium | Os::Unknown => {
            dirs.push(sd_root.join(".allium/cores"));
            dirs.push(sd_root.join("RetroArch/.retroarch/cores"));
            dirs.push(sd_root.join(".allium/cores/retroarch/cores"));
        }
    }
    dirs
}

/// Reads an optional `"core"` override from `Roms/<FOLDER>/config.json` (Allium/user config).
fn allium_rom_folder_cores(sd_root: &Path, spec: &SystemSpec, rom_path: Option<&Path>) -> Vec<String> {
    let mut out = Vec::new();
    let roms = sd_root.join("Roms");
    // A folder override belongs only to games in that folder, even when
    // several folders on the same card represent the same system.
    let folder = rom_path.and_then(|p| p.strip_prefix(&roms).ok()?.iter().next()?.to_str());
    let folders = folder.as_ref().map(std::slice::from_ref).unwrap_or(spec.folders);
    for folder in folders {
        let cfg = roms.join(folder).join("config.json");
        let Ok(text) = std::fs::read_to_string(&cfg) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if let Some(core) = val.get("core").and_then(|v| v.as_str()) {
            if let Some(so) = to_so_filename(core) {
                out.push(so);
            }
        }
    }
    out
}

#[derive(serde::Deserialize, Default)]
struct AlliumConsolesToml {
    #[serde(default)]
    consoles: Vec<AlliumConsoleEntry>,
}

#[derive(serde::Deserialize)]
struct AlliumConsoleEntry {
    #[serde(default)]
    cores: Vec<String>,
    #[serde(default)]
    patterns: Vec<String>,
}

#[derive(serde::Deserialize, Default)]
struct AlliumCoresToml {
    #[serde(default)]
    cores: HashMap<String, AlliumCoreEntry>,
}

#[derive(serde::Deserialize)]
struct AlliumCoreEntry {
    retroarch: Option<String>,
}

/// Fallback cores listed in Allium's `.allium/config/consoles.toml` + `cores.toml`.
fn allium_toml_cores(sd_root: &Path, spec: &SystemSpec) -> Vec<String> {
    let cfg = sd_root.join(".allium/config");
    let Ok(consoles_txt) = std::fs::read_to_string(cfg.join("consoles.toml")) else {
        return Vec::new();
    };
    let Ok(consoles) = toml::from_str::<AlliumConsolesToml>(&consoles_txt) else {
        return Vec::new();
    };
    let cores_map: AlliumCoresToml = std::fs::read_to_string(cfg.join("cores.toml"))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();

    let mut out = Vec::new();
    for entry in &consoles.consoles {
        let matches = entry.patterns.iter().any(|p| {
            spec.folders.iter().any(|f| f.eq_ignore_ascii_case(p))
                || spec.aliases.iter().any(|a| a.eq_ignore_ascii_case(p))
                || spec.canonical.eq_ignore_ascii_case(p)
        });
        if !matches {
            continue;
        }
        for key in &entry.cores {
            let ra = cores_map
                .cores
                .get(key)
                .and_then(|c| c.retroarch.as_deref())
                .unwrap_or(key.as_str());
            if let Some(so) = to_so_filename(ra) {
                out.push(so);
            }
        }
    }
    out
}

/// Keep the full reference for save ownership. Player preferences use only its filename.
fn parse_onion_launch_sh(script: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in script.lines() {
        for token in line.split(|c: char| c.is_whitespace() || matches!(c, '=' | ';' | '&' | '|')) {
            if token.starts_with('#') { break; }
            let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | '`'));
            if let Some(idx) = cleaned.find("_libretro.so") {
                out.push(&cleaned[..idx + "_libretro.so".len()]);
            }
        }
    }
    out
}

/// Reads OnionOS per-game core override from `<rom_dir>/.game_config/<rom_stem>.cfg`.
fn onion_rom_override_core(rom_path: &Path) -> Option<String> {
    let dir = rom_path.parent()?;
    let stem = rom_path.file_stem()?.to_str()?;
    let cfg = dir.join(".game_config").join(format!("{stem}.cfg"));
    let text = std::fs::read_to_string(cfg).ok()?;
    for line in text.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("core") {
            return Some(v.trim().to_owned());
        }
    }
    None
}

#[derive(serde::Deserialize)]
struct OnionEmuConfig {
    launch: Option<String>,
    rompath: Option<String>,
    core: Option<String>,
}

/// A script may list several possible writers. Every candidate matters for
/// finding old progress, but only one unambiguous file can authorize a copy.
#[derive(Default)]
pub struct SaveCores {
    pub files: Vec<PathBuf>,
    pub exact: bool,
}

impl SaveCores {
    // Never use the built-in player's search order to identify the system's core.
    fn add(&mut self, sd: &Path, raw: &str) -> Result<(), String> {
        let standard = sd.join("RetroArch/.retroarch/cores");
        let raw = raw.trim().trim_matches(['"', '\'']);
        let Some(name) = to_so_filename(raw) else {
            self.exact = false;
            return Ok(());
        };
        let path = Path::new(raw);
        let file = if !raw.contains('/') {
            standard.join(name)
        } else if let Ok(rel) = path.strip_prefix("/mnt/SDCARD").or_else(|_| path.strip_prefix(sd)) {
            if !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
                return Err("Invalid launcher core path".into());
            }
            sd.join(rel)
        } else {
            // A shell expression can hint at a library, never prove the path.
            self.exact = false;
            standard.join(name)
        };
        if !self.files.contains(&file) {
            if self.files.len() >= 32 { return Err("Too many launcher cores".into()); }
            self.files.push(file);
        }
        Ok(())
    }
}

pub fn save_cores(sd: &Path, rom: &Path) -> Result<SaveCores, String> {
    let mut cores = SaveCores::default();
    if crate::os::detect(sd) == Os::Onion {
        let Some(script) = crate::launch::Onion::new(sd).launch_script(rom) else { return Ok(cores) };
        let read = |file: &Path| crate::core::saves::read_bounded(file, 256 << 10).map_err(|e| e.to_string());
        let config = read(&script.parent().ok_or("Missing launcher folder")?.join("config.json"))?;
        let config: OnionEmuConfig = serde_json::from_slice(&config).map_err(|e| e.to_string())?;
        let text = read(&script)?;
        let refs = parse_onion_launch_sh(std::str::from_utf8(&text).map_err(|e| e.to_string())?);
        cores.exact = !refs.is_empty();
        for raw in refs { cores.add(sd, raw)?; }
        if let Some(raw) = config.core { cores.add(sd, &raw)?; }
        if let Some(raw) = onion_rom_override_core(rom) { cores.add(sd, &raw)?; }
    } else if let Some(name) = crate::launch::Allium::new(sd).retroarch_core(rom) {
        cores.exact = true;
        cores.add(sd, &name)?;
        // A missing Allium installation leaves sorted profiles usable.
        cores.files.retain(|file| file.is_file());
        return Ok(cores);
    }
    cores.exact &= matches!(cores.files.as_slice(), [file] if file.is_file());
    Ok(cores)
}

/// Discovers OnionOS preferred cores from `Emu/<SYS>/config.json` and its `launch.sh`.
fn onion_emu_cores(sd_root: &Path, spec: &SystemSpec) -> Vec<String> {
    let emu_root = sd_root.join("Emu");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&emu_root)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    dirs.sort();

    let mut out = Vec::new();
    let folder_matches = |name: &str| {
        spec.folders.iter().any(|f| f.eq_ignore_ascii_case(name))
            || spec.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
            || spec.canonical.eq_ignore_ascii_case(name)
    };

    for dir in dirs {
        let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let cfg = std::fs::read_to_string(dir.join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<OnionEmuConfig>(&t).ok());
        let rom_tail_matches = cfg
            .as_ref()
            .and_then(|c| c.rompath.as_deref())
            .and_then(|rp| rp.trim_end_matches('/').rsplit('/').next())
            .is_some_and(folder_matches);

        if !folder_matches(dir_name) && !rom_tail_matches {
            continue;
        }
        if let Some(core) = cfg.as_ref().and_then(|c| c.core.as_deref()) {
            if let Some(so) = to_so_filename(core) {
                out.push(so);
            }
        }
        let launch_name = cfg
            .as_ref()
            .and_then(|c| c.launch.as_deref())
            .unwrap_or("launch.sh");
        if let Ok(script) = std::fs::read_to_string(dir.join(launch_name)) {
            out.extend(parse_onion_launch_sh(&script).into_iter().filter_map(to_so_filename));
        }
    }
    out
}

/// Checks BIOS presence in `bios_dir` using case-insensitive matching (FAT32 cards vs Linux tests).
fn check_bios(bios_dir: &Path, policy: BiosPolicy) -> (&'static [&'static str], Vec<String>) {
    let present: HashSet<String> = std::fs::read_dir(bios_dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().into_string().ok())
                .map(|n| n.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let has = |name: &str| present.contains(&name.to_ascii_lowercase());

    match policy {
        BiosPolicy::None => (&[], Vec::new()),
        BiosPolicy::All(files) => {
            let missing = files
                .iter()
                .filter(|f| !has(f))
                .map(|f| (*f).to_string())
                .collect();
            (files, missing)
        }
        BiosPolicy::AnyOf {
            reported,
            alternatives,
        } => {
            if alternatives.iter().any(|f| has(f)) {
                (reported, Vec::new())
            } else {
                (reported, reported.iter().map(|f| (*f).to_string()).collect())
            }
        }
    }
}

/// Result of checking a system's BIOS files in `<sd>/BIOS`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BiosCheck {
    pub missing: Vec<String>,
    /// True when the system cannot boot without the missing BIOS (e.g. FDS `disksys.rom`,
    /// PCE-CD `syscard3.pce`, Atari Lynx `lynxboot.img`, or Sega CD with no regional BIOS).
    pub mandatory: bool,
}

/// Checks BIOS availability for `system_slug` inside `bios_dir` (case-insensitive).
pub fn check_system_bios(bios_dir: &Path, system_slug: &str) -> BiosCheck {
    let Some(spec) = find_spec(system_slug) else {
        return BiosCheck::default();
    };
    let (needed, missing) = check_bios(bios_dir, spec.bios);
    if missing.is_empty() {
        return BiosCheck::default();
    }
    let mandatory = match spec.bios {
        BiosPolicy::None => false,
        BiosPolicy::All(_) => needed.len() == 1 || missing.len() == needed.len(),
        BiosPolicy::AnyOf { .. } => false,
    };
    BiosCheck { missing, mandatory }
}

/// How a system needs its BIOS files (the Game check, `gamecheck`), the same rules as [`check_system_bios`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiosNeed {
    /// The core has its own; a file is better but never needed (PS1).
    Optional,
    /// Any one of the files will do (Sega CD's regions).
    AnyOne,
    /// Each file is needed (FDS, PC Engine CD, Lynx).
    Each,
}

/// The BIOS files a system's core looks for and how it needs them; None for a system without BIOS files.
pub fn bios_files(system_slug: &str) -> Option<(&'static [&'static str], BiosNeed)> {
    match find_spec(system_slug)?.bios {
        BiosPolicy::None => None,
        BiosPolicy::All(files) if files.len() == 1 => Some((files, BiosNeed::Each)),
        BiosPolicy::All(files) => Some((files, BiosNeed::AnyOne)),
        BiosPolicy::AnyOf { alternatives, .. } => Some((alternatives, BiosNeed::Optional)),
    }
}

/// The light systems the built-in player is recommended for: cartridge consoles whose Cortex-A7 cores run at full speed
/// with no BIOS, so a game starts the same way every time. Settings and the first-start guide name them; every other
/// system still plays in the built-in player when it is on, or the system's own way when the player cannot.
pub const RECOMMENDED_BUILTIN: [&str; 9] = ["gb", "gbc", "gba", "nes", "snes", "megadrive", "mastersystem", "gamegear", "pcengine"];

/// Whether the built-in player is recommended for `system_slug` (`RECOMMENDED_BUILTIN`, aliases included).
pub fn recommended_builtin(system_slug: &str) -> bool {
    find_spec(system_slug).is_some_and(|s| RECOMMENDED_BUILTIN.contains(&s.canonical))
}

/// Resolves the best installed libretro core for `system_slug` on an Allium or OnionOS SD card.
pub fn resolve_core(sd_root: &Path, os_kind: Os, system_slug: &str) -> Option<ResolvedCore> {
    resolve_core_for_rom(sd_root, os_kind, system_slug, None)
}

/// Resolves the best installed libretro core for `system_slug`, also respecting optional per-ROM
/// core overrides on OnionOS (`<rom_dir>/.game_config/<rom_stem>.cfg`).
pub fn resolve_core_for_rom(
    sd_root: &Path,
    os_kind: Os,
    system_slug: &str,
    rom_path: Option<&Path>,
) -> Option<ResolvedCore> {
    let spec = find_spec(system_slug)?;

    let mut candidates: Vec<String> = Vec::new();
    let mut push_unique = |so: String| {
        if !candidates.iter().any(|c| c.eq_ignore_ascii_case(&so)) {
            candidates.push(so);
        }
    };

    if os_kind == Os::Onion {
        if let Some(rom) = rom_path {
            if let Some(so) = onion_rom_override_core(rom).as_deref().and_then(to_so_filename) {
                push_unique(so);
            }
        }
        for so in onion_emu_cores(sd_root, spec) {
            push_unique(so);
        }
        for &so in spec.cores {
            push_unique(so.to_string());
        }
    } else {
        // Allium (and Unknown): user override in Roms/<SYS>/config.json wins first,
        // then the curated Cortex-A7 list, then Allium's consoles.toml fallback.
        for so in allium_rom_folder_cores(sd_root, spec, rom_path) {
            push_unique(so);
        }
        for &so in spec.cores {
            push_unique(so.to_string());
        }
        for so in allium_toml_cores(sd_root, spec) {
            push_unique(so);
        }
    }

    let search_dirs = core_search_dirs(sd_root, os_kind);
    let mut found: Option<(PathBuf, String)> = None;
    'outer: for candidate in &candidates {
        for dir in &search_dirs {
            let p = dir.join(candidate);
            if p.is_file() {
                found = Some((p, normalize_core_name(candidate)));
                break 'outer;
            }
        }
    }
    let (so_path, core_name) = found?;
    let library_name = retroarch_library_name(&core_name);
    let bios_dir = sd_root.join("BIOS");
    let saves_profile = sd_root.join("Saves/CurrentProfile");
    let save_dir = saves_profile.join("saves").join(&library_name);
    let state_dir = saves_profile.join("states").join(&library_name);
    let (need_bios, missing_bios) = check_bios(&bios_dir, spec.bios);
    let needs_swap = core_needs_swap(&core_name);

    Some(ResolvedCore {
        so_path,
        core_name,
        library_name,
        bios_dir,
        save_dir,
        state_dir,
        need_bios,
        missing_bios,
        needs_swap,
    })
}

/// Curated Cortex-A7 60 FPS `RETRO_ENVIRONMENT_GET_VARIABLE` defaults per core and system.
pub fn default_core_options(
    core_name: &str,
    system_slug: &str,
) -> &'static [(&'static str, &'static str)] {
    let core = normalize_core_name(core_name);
    let sys = system_slug.trim().to_ascii_lowercase();

    match core.as_str() {
        "pcsx_rearmed" => &[
            ("pcsx_rearmed_drc", "enabled"),
            ("pcsx_rearmed_neon_interlace_enable", "disabled"),
            ("pcsx_rearmed_neon_enhancement_enable", "disabled"),
            ("pcsx_rearmed_neon_enhancement_no_main", "disabled"),
            ("pcsx_rearmed_frameskip_type", "disabled"),
            ("pcsx_rearmed_frameskip", "0"),
            ("pcsx_rearmed_dithering", "disabled"),
            ("pcsx_rearmed_duping_enable", "disabled"),
            ("pcsx_rearmed_spu_reverb", "disabled"),
            ("pcsx_rearmed_spu_interpolation", "off"),
            ("pcsx_rearmed_bios", "auto"),
            ("pcsx_rearmed_show_bios_bootlogo", "disabled"),
        ],
        "gpsp" => &[
            ("gpsp_drc", "enabled"),
            ("gpsp_bios", "auto"),
            ("gpsp_boot_mode", "game"),
            ("gpsp_frameskip", "disabled"),
            ("gpsp_color_correction", "disabled"),
            ("gpsp_frame_mixing", "disabled"),
        ],
        "mgba" => &[
            ("mgba_frameskip", "0"),
            ("mgba_idle_optimization", "Remove Known"),
            ("mgba_use_bios", "ON"),
            ("mgba_skip_bios", "OFF"),
            ("mgba_color_correction", "OFF"),
            ("mgba_interframe_blending", "OFF"),
            ("mgba_audio_low_pass_filter", "disabled"),
        ],
        "gambatte" if sys == "gbc" => &[
            ("gambatte_gb_colorization", "auto"),
            ("gambatte_gb_hwmode", "GBC"),
            ("gambatte_gbc_color_correction", "disabled"),
            ("gambatte_mix_frames", "disabled"),
            ("gambatte_audio_resampler", "sinc"),
        ],
        "gambatte" => &[
            ("gambatte_gb_colorization", "auto"),
            ("gambatte_gb_hwmode", "Auto"),
            ("gambatte_gbc_color_correction", "disabled"),
            ("gambatte_mix_frames", "disabled"),
            ("gambatte_audio_resampler", "sinc"),
        ],
        "sameboy" => &[
            ("sameboy_color_correction_mode", "off"),
            ("sameboy_high_pass_filter_mode", "accurate"),
        ],
        "fceumm" => &[
            ("fceumm_sndquality", "Low"),
            ("fceumm_ntsc_filter", "disabled"),
            ("fceumm_overscan_h", "disabled"),
            ("fceumm_overscan_v", "disabled"),
            ("fceumm_region", "Auto"),
        ],
        "nestopia" => &[
            ("nestopia_blargg_ntsc_filter", "disabled"),
            ("nestopia_overscan_v", "disabled"),
            ("nestopia_overscan_h", "disabled"),
            ("nestopia_nospritelimit", "disabled"),
        ],
        "snes9x2005" | "snes9x2005_plus" => &[
            ("snes9x2005_frameskip", "disabled"),
            ("snes9x_2005_frameskip", "disabled"),
            ("snes9x_2005_overclock_cycles", "disabled"),
            ("snes9x_2005_region", "auto"),
        ],
        "snes9x" => &[
            ("snes9x_blargg", "disabled"),
            ("snes9x_hires_blend", "disabled"),
            ("snes9x_overclock_cycles", "disabled"),
            ("snes9x_region", "auto"),
        ],
        "supafaust" | "mednafen_supafaust" => &[
            ("supafaust_pixel_format", "rgb565"),
            ("supafaust_renderer", "mt"),
            ("supafaust_run_ahead", "disabled"),
            ("supafaust_region", "auto"),
        ],
        "genesis_plus_gx" => &[
            ("genesis_plus_gx_frameskip", "disabled"),
            ("genesis_plus_gx_blargg_ntsc_filter", "disabled"),
            ("genesis_plus_gx_audio_filter", "disabled"),
            ("genesis_plus_gx_overscan", "disabled"),
            ("genesis_plus_gx_render", "single field"),
            ("genesis_plus_gx_ym2612", "mame (ym2612)"),
            ("genesis_plus_gx_system_hw", "auto"),
        ],
        "picodrive" => &[
            ("picodrive_drc", "enabled"),
            ("picodrive_frameskip", "disabled"),
            ("picodrive_audio_filter", "disabled"),
            ("picodrive_overscan", "disabled"),
            ("picodrive_renderer", "good"),
            ("picodrive_input1", "6 button pad"),
        ],
        "mednafen_pce_fast" | "mednafen_supergrafx" => &[
            ("pce_fast_frameskip", "disabled"),
            ("pce_fast_cdbios", "System Card 3"),
            ("pce_fast_cdimagecache", "disabled"),
            ("pce_nospritelimit", "disabled"),
        ],
        "mednafen_ngp" => &[
            ("ngp_gfx_colors", "16bit"),
            ("ngp_language", "english"),
        ],
        "mednafen_wswan" => &[
            ("wswan_frameskip", "disabled"),
            ("wswan_gfx_colors", "16bit"),
        ],
        "handy" | "mednafen_lynx" => &[
            ("handy_gfx_colors", "16bit"),
            ("handy_rot", "None"),
        ],
        "fbneo" => &[
            ("fbneo-frameskip-type", "disabled"),
            ("fbneo-lowpass-filter", "disabled"),
            ("fbneo-hiscores", "enabled"),
            ("fbneo-cpu-speed-adjust", "100%"),
        ],
        "mame2003_plus" => &[
            ("mame2003-plus_frameskip", "disabled"),
            ("mame2003-plus_skip_disclaimer", "enabled"),
            ("mame2003-plus_skip_warnings", "enabled"),
            ("mame2003-plus_dcs_speedhack", "enabled"),
        ],
        "pokemini" => &[
            ("pokemini_lowpass_filter", "disabled"),
            ("pokemini_lcdmode", "analog"),
        ],
        _ => &[],
    }
}

/// One declared libretro core option (from `SET_VARIABLES` or `SET_CORE_OPTIONS`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOptionEntry {
    pub key: String,
    pub label: String,
    pub values: Vec<String>,
    pub core_default: String,
}

/// Manages libretro core options for `SET_VARIABLES`, `GET_VARIABLE`, and `GET_VARIABLE_UPDATE`.
///
/// Value precedence (lowest to highest):
/// 1. Core's declared default (`SET_VARIABLES` first value or `SET_CORE_OPTIONS` `default_value`)
/// 2. Curated Cortex-A7 default (`default_core_options`), validated against declared values when present
/// 3. Explicit user or `.opt` override (`set_override` / `load_opt_file`)
#[derive(Default)]
pub struct CoreOptionsMap {
    curated: HashMap<String, String>,
    overrides: HashMap<String, String>,
    active: HashMap<String, CString>,
    /// Values replaced since a core may have been handed them (`GET_VARIABLE` gives the core a pointer it may keep):
    /// kept alive for the whole session, never freed under it. A handful of short strings at most.
    retired: Vec<CString>,
    entries: Vec<CoreOptionEntry>,
    updated: bool,
}

impl CoreOptionsMap {
    /// Creates an option map pre-seeded with Cortex-A7 defaults for `(core_name, system_slug)`.
    pub fn new(core_name: &str, system_slug: &str) -> Self {
        let mut map = Self {
            curated: HashMap::new(),
            overrides: HashMap::new(),
            active: HashMap::new(),
            retired: Vec::new(),
            entries: Vec::new(),
            updated: false,
        };
        for &(k, v) in default_core_options(core_name, system_slug) {
            map.curated.insert(k.to_string(), v.to_string());
            map.store_active(k, v);
        }
        map
    }

    /// `key`'s value now `value`. The same value keeps its string (and the pointer a core holds); a value replaced is
    /// retired, not freed.
    fn store_active(&mut self, key: &str, value: &str) {
        if self.active.get(key).is_some_and(|c| c.as_bytes() == value.as_bytes()) {
            return;
        }
        if let Ok(c) = CString::new(value) {
            if let Some(old) = self.active.insert(key.to_string(), c) {
                self.retired.push(old);
            }
        }
    }

    fn resolve_value(&self, key: &str, allowed: &[String], core_default: &str) -> String {
        let accepts = |v: &str| allowed.is_empty() || allowed.iter().any(|a| a == v);
        if let Some(ov) = self.overrides.get(key) {
            if accepts(ov) {
                return ov.clone();
            }
        }
        if let Some(cur) = self.curated.get(key) {
            if accepts(cur) {
                return cur.clone();
            }
        }
        core_default.to_string()
    }

    /// Parses libretro v0 `RETRO_ENVIRONMENT_SET_VARIABLES` pairs `(key, "Label; v1|v2|v3")`.
    pub fn load_set_variables(&mut self, vars: &[(&str, &str)]) {
        self.entries.clear();
        for &(key, desc) in vars {
            if key.is_empty() {
                continue;
            }
            let (label, raw_vals) = match desc.split_once(';') {
                Some((l, r)) => (l.trim(), r.trim()),
                None => (desc.trim(), ""),
            };
            let values: Vec<String> = raw_vals
                .split('|')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let core_default = values.first().cloned().unwrap_or_default();
            let chosen = self.resolve_value(key, &values, &core_default);
            self.store_active(key, &chosen);
            self.entries.push(CoreOptionEntry {
                key: key.to_string(),
                label: label.to_string(),
                values,
                core_default,
            });
        }
    }

    /// Registers a single v1/v2 `RETRO_ENVIRONMENT_SET_CORE_OPTIONS` definition.
    pub fn register_option(
        &mut self,
        key: &str,
        label: &str,
        values: &[&str],
        core_default: Option<&str>,
    ) {
        if key.is_empty() {
            return;
        }
        let vals: Vec<String> = values.iter().map(|v| (*v).to_string()).collect();
        let default = core_default
            .filter(|d| !d.is_empty())
            .map(ToString::to_string)
            .or_else(|| vals.first().cloned())
            .unwrap_or_default();
        let chosen = self.resolve_value(key, &vals, &default);
        self.store_active(key, &chosen);
        if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
            existing.label = label.to_string();
            existing.values = vals;
            existing.core_default = default;
        } else {
            self.entries.push(CoreOptionEntry {
                key: key.to_string(),
                label: label.to_string(),
                values: vals,
                core_default: default,
            });
        }
    }

    /// Sets a user override for `key` and flags `GET_VARIABLE_UPDATE`.
    pub fn set_override(&mut self, key: &str, value: &str) {
        let changed = self.get(key) != Some(value);
        self.overrides.insert(key.to_string(), value.to_string());
        self.store_active(key, value);
        if changed {
            self.updated = true;
        }
    }

    /// Loads RetroArch `.opt` overrides (`key = "value"` lines) from disk; missing files are ignored.
    pub fn load_opt_file(&mut self, path: &Path) -> usize {
        // An options file is a few KiB; a bigger one is not read into the handheld's memory.
        let Ok(bytes) = pocket_ui::archive::read_bounded(path, 256 << 10) else {
            return 0;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut count = 0;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim().trim_matches('"');
            if !key.is_empty() {
                self.set_override(key, val);
                count += 1;
            }
        }
        count
    }

    /// Active string value for `key`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.active.get(key).and_then(|c| c.to_str().ok())
    }

    /// Stable NUL-terminated `CStr` for `RETRO_ENVIRONMENT_GET_VARIABLE`.
    pub fn get_cstr(&self, key: &str) -> Option<&CStr> {
        self.active.get(key).map(CString::as_c_str)
    }

    /// Returns true once after any override changed a value (`RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE`).
    pub fn take_updated(&mut self) -> bool {
        std::mem::replace(&mut self.updated, false)
    }

    /// Declared option entries in core declaration order.
    pub fn definitions(&self) -> &[CoreOptionEntry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_card(tag: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mini-core-reg-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"elf").unwrap();
    }

    #[test]
    fn allium_prefers_cortex_a7_order_and_respects_rom_config_override() {
        let sd = temp_card("allium-gba");
        touch(&sd.join(".allium/cores/mgba_libretro.so"));
        touch(&sd.join(".allium/cores/gpsp_libretro.so"));

        let r = resolve_core(&sd, Os::Allium, "gba").unwrap();
        assert_eq!(r.core_name, "gpsp");
        assert_eq!(r.library_name, "gpSP");
        assert_eq!(r.so_path, sd.join(".allium/cores/gpsp_libretro.so"));
        assert_eq!(r.bios_dir, sd.join("BIOS"));
        assert_eq!(r.save_dir, sd.join("Saves/CurrentProfile/saves/gpSP"));
        assert_eq!(r.state_dir, sd.join("Saves/CurrentProfile/states/gpSP"));
        assert_eq!(
            r.save_path("Golden Sun"),
            sd.join("Saves/CurrentProfile/saves/gpSP/Golden Sun.srm")
        );
        assert_eq!(
            r.rtc_path("Pokemon Emerald"),
            sd.join("Saves/CurrentProfile/saves/gpSP/Pokemon Emerald.rtc")
        );
        assert_eq!(
            r.state_path("Golden Sun", None),
            sd.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state.auto")
        );
        assert_eq!(
            r.state_thumb_path("Golden Sun", Some(3)),
            sd.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state3.png")
        );
        assert!(r.missing_bios.is_empty());

        // User sets mgba explicitly in Roms/GBA/config.json: mgba wins over gpsp.
        std::fs::create_dir_all(sd.join("Roms/GBA")).unwrap();
        std::fs::write(sd.join("Roms/GBA/config.json"), r#"{"core":"mgba"}"#).unwrap();
        let r2 = resolve_core(&sd, Os::Allium, "gba").unwrap();
        assert_eq!(r2.core_name, "mgba");
        assert_eq!(r2.library_name, "mGBA");
        assert!(r2.needs_swap);

        // Also finds cores placed under RetroArch/.retroarch/cores on Allium.
        std::fs::remove_dir_all(sd.join(".allium/cores")).unwrap();
        touch(&sd.join("RetroArch/.retroarch/cores/mgba_libretro.so"));
        let r3 = resolve_core(&sd, Os::Allium, "gba").unwrap();
        assert_eq!(
            r3.so_path,
            sd.join("RetroArch/.retroarch/cores/mgba_libretro.so")
        );

        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn onion_parses_launch_sh_and_config_json_and_per_rom_override() {
        let sd = temp_card("onion-gba");
        touch(&sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so"));
        touch(&sd.join("RetroArch/.retroarch/cores/mgba_libretro.so"));

        let emu = sd.join("Emu/GBA");
        std::fs::create_dir_all(&emu).unwrap();
        std::fs::write(
            emu.join("config.json"),
            r#"{"label":"GBA","launch":"launch.sh","rompath":"../../Roms/GBA"}"#,
        )
        .unwrap();
        std::fs::write(
            emu.join("launch.sh"),
            "#!/bin/sh\n# old: gpsp_libretro.so\nRA_DIR=/mnt/SDCARD/RetroArch\n$RA_DIR/retroarch -v -L \"$RA_DIR/.retroarch/cores/mgba_libretro.so\" \"$1\"\n",
        )
        .unwrap();

        // OnionOS launch.sh points to mgba, so mgba is tried before gpsp.
        let r = resolve_core(&sd, Os::Onion, "gba").unwrap();
        assert_eq!(r.core_name, "mgba");
        assert_eq!(r.library_name, "mGBA");
        assert_eq!(
            r.save_path("Metroid Fusion"),
            sd.join("Saves/CurrentProfile/saves/mGBA/Metroid Fusion.srm")
        );

        // Per-ROM override in .game_config/<stem>.cfg switches back to gpsp for one ROM.
        let rom = sd.join("Roms/GBA/Golden Sun.gba");
        std::fs::create_dir_all(sd.join("Roms/GBA/.game_config")).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        std::fs::write(
            sd.join("Roms/GBA/.game_config/Golden Sun.cfg"),
            "core = \"gpsp_libretro\"\n",
        )
        .unwrap();
        let r_rom = resolve_core_for_rom(&sd, Os::Onion, "gba", Some(&rom)).unwrap();
        assert_eq!(r_rom.core_name, "gpsp");

        // If the launch.sh core is missing on disk, fallback picks the next installed Cortex-A7 core.
        std::fs::remove_file(sd.join("RetroArch/.retroarch/cores/mgba_libretro.so")).unwrap();
        let r_fb = resolve_core(&sd, Os::Onion, "gba").unwrap();
        assert_eq!(r_fb.core_name, "gpsp");

        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn fallback_order_across_systems_and_allium_consoles_toml() {
        let sd = temp_card("fallback");
        touch(&sd.join("RetroArch/.retroarch/cores/snes9x_libretro.so"));
        touch(&sd.join("RetroArch/.retroarch/cores/snes9x2005_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Allium, "snes").unwrap().core_name,
            "snes9x2005"
        );
        touch(&sd.join("RetroArch/.retroarch/cores/snes9x2005_plus_libretro.so"));
        let snes = resolve_core(&sd, Os::Allium, "SFC").unwrap();
        assert_eq!(snes.core_name, "snes9x2005_plus");
        assert_eq!(snes.library_name, "Snes9x 2005 Plus");

        // Sega 32X only resolves picodrive, never genesis_plus_gx.
        touch(&sd.join("RetroArch/.retroarch/cores/genesis_plus_gx_libretro.so"));
        assert!(resolve_core(&sd, Os::Allium, "sega32x").is_none());
        assert_eq!(
            resolve_core(&sd, Os::Allium, "md").unwrap().core_name,
            "genesis_plus_gx"
        );
        touch(&sd.join("RetroArch/.retroarch/cores/picodrive_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Allium, "sega32x").unwrap().core_name,
            "picodrive"
        );

        // Arcade / Neo Geo / CPS fallback order.
        touch(&sd.join("RetroArch/.retroarch/cores/mame2003_plus_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Onion, "arcade").unwrap().core_name,
            "mame2003_plus"
        );
        touch(&sd.join("RetroArch/.retroarch/cores/fbalpha2012_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Onion, "cps2").unwrap().core_name,
            "fbalpha2012"
        );
        touch(&sd.join("RetroArch/.retroarch/cores/fbneo_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Onion, "neogeo").unwrap().core_name,
            "fbneo"
        );

        // Allium consoles.toml fallback when only a custom core is installed.
        std::fs::create_dir_all(sd.join(".allium/config")).unwrap();
        std::fs::write(
            sd.join(".allium/config/consoles.toml"),
            "[[consoles]]\nname = \"GB\"\ncores = [\"gearboy\"]\npatterns = [\"GB\"]\n",
        )
        .unwrap();
        std::fs::write(
            sd.join(".allium/config/cores.toml"),
            "[cores.gearboy]\nretroarch = \"gearboy\"\n",
        )
        .unwrap();
        touch(&sd.join("RetroArch/.retroarch/cores/gearboy_libretro.so"));
        assert_eq!(
            resolve_core(&sd, Os::Allium, "gb").unwrap().core_name,
            "gearboy"
        );

        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn bios_checks_report_missing_and_accept_case_insensitive_and_ps1_alternatives() {
        let sd = temp_card("bios");
        touch(&sd.join("RetroArch/.retroarch/cores/fceumm_libretro.so"));
        touch(&sd.join("RetroArch/.retroarch/cores/mednafen_pce_fast_libretro.so"));
        touch(&sd.join("RetroArch/.retroarch/cores/genesis_plus_gx_libretro.so"));
        touch(&sd.join("RetroArch/.retroarch/cores/pcsx_rearmed_libretro.so"));

        // Empty BIOS dir: missing warnings populated, core still resolves.
        let fds = resolve_core(&sd, Os::Onion, "fds").unwrap();
        assert_eq!(fds.need_bios, &["disksys.rom"]);
        assert_eq!(fds.missing_bios, vec!["disksys.rom"]);

        let pcecd = resolve_core(&sd, Os::Onion, "pcecd").unwrap();
        assert_eq!(pcecd.missing_bios, vec!["syscard3.pce"]);

        let scd = resolve_core(&sd, Os::Onion, "segacd").unwrap();
        assert_eq!(
            scd.missing_bios,
            vec!["bios_CD_U.bin", "bios_CD_E.bin", "bios_CD_J.bin"]
        );

        let psx = resolve_core(&sd, Os::Onion, "psx").unwrap();
        assert_eq!(psx.missing_bios, vec!["scph5501.bin", "psxonpsp660.bin"]);
        assert!(psx.needs_swap);

        // Add uppercase FAT32-style BIOS files and a single PS1 alternative.
        touch(&sd.join("BIOS/DISKSYS.ROM"));
        touch(&sd.join("BIOS/SYSCARD3.PCE"));
        touch(&sd.join("BIOS/bios_CD_U.bin"));
        touch(&sd.join("BIOS/PSXONPSP660.BIN"));

        assert!(resolve_core(&sd, Os::Onion, "fds").unwrap().missing_bios.is_empty());
        assert!(resolve_core(&sd, Os::Onion, "pcecd").unwrap().missing_bios.is_empty());
        assert_eq!(
            resolve_core(&sd, Os::Onion, "segacd").unwrap().missing_bios,
            vec!["bios_CD_E.bin", "bios_CD_J.bin"]
        );
        assert!(
            resolve_core(&sd, Os::Onion, "ps1").unwrap().missing_bios.is_empty(),
            "psxonpsp660.bin alone satisfies PS1 BIOS"
        );

        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn core_options_map_merges_curated_declared_and_user_overrides() {
        let mut opts = CoreOptionsMap::new("pcsx_rearmed", "psx");
        assert_eq!(opts.get("pcsx_rearmed_drc"), Some("enabled"));
        assert_eq!(opts.get("pcsx_rearmed_neon_interlace_enable"), Some("disabled"));
        assert_eq!(opts.get("pcsx_rearmed_neon_enhancement_enable"), Some("disabled"));
        assert_eq!(opts.get("pcsx_rearmed_frameskip_type"), Some("disabled"));
        assert_eq!(
            opts.get_cstr("pcsx_rearmed_drc").unwrap().to_str().unwrap(),
            "enabled"
        );

        // Core declares SET_VARIABLES with a different first default; curated wins if valid,
        // and falls back to core default if curated value is not in core's allowed list.
        opts.load_set_variables(&[
            ("pcsx_rearmed_drc", "Dynamic recompiler; disabled|enabled"),
            ("pcsx_rearmed_dithering", "Enable dithering; enabled|disabled"),
            ("pcsx_rearmed_frameskip_type", "Frameskip; auto|manual"),
            ("pcsx_rearmed_region", "Region; auto|ntsc|pal"),
        ]);
        assert_eq!(opts.get("pcsx_rearmed_drc"), Some("enabled"));
        assert_eq!(opts.get("pcsx_rearmed_dithering"), Some("disabled"));
        assert_eq!(
            opts.get("pcsx_rearmed_frameskip_type"),
            Some("auto"),
            "curated value not offered by this core build falls back safely to core default"
        );
        assert_eq!(opts.get("pcsx_rearmed_region"), Some("auto"));
        assert!(!opts.take_updated());

        opts.set_override("pcsx_rearmed_region", "ntsc");
        assert!(opts.take_updated());
        assert!(!opts.take_updated());
        assert_eq!(opts.get("pcsx_rearmed_region"), Some("ntsc"));

        // .opt file overrides load cleanly.
        let sd = temp_card("optfile");
        let opt_path = sd.join("PCSX-ReARMed.opt");
        std::fs::write(
            &opt_path,
            "# comment\npcsx_rearmed_region = \"pal\"\npcsx_rearmed_dithering = \"enabled\"\n",
        )
        .unwrap();
        assert_eq!(opts.load_opt_file(&opt_path), 2);
        assert!(opts.take_updated());
        assert_eq!(opts.get("pcsx_rearmed_region"), Some("pal"));
        assert_eq!(opts.get("pcsx_rearmed_dithering"), Some("enabled"));
        std::fs::remove_dir_all(&sd).unwrap();

        // Spot check other curated cores.
        let mgba = CoreOptionsMap::new("mgba_libretro.so", "gba");
        assert_eq!(mgba.get("mgba_frameskip"), Some("0"));
        assert_eq!(mgba.get("mgba_idle_optimization"), Some("Remove Known"));

        let gambatte = CoreOptionsMap::new("gambatte", "gb");
        assert_eq!(gambatte.get("gambatte_gb_colorization"), Some("auto"));

        let gpsp = CoreOptionsMap::new("gpsp", "gba");
        assert_eq!(gpsp.get("gpsp_drc"), Some("enabled"));

        let snes = CoreOptionsMap::new("snes9x2005_plus", "snes");
        assert_eq!(snes.get("snes9x2005_frameskip"), Some("disabled"));

        let pico = CoreOptionsMap::new("picodrive", "sega32x");
        assert_eq!(pico.get("picodrive_drc"), Some("enabled"));
    }

    #[test]
    fn covers_every_supported_system_slug_and_onion_rompath_matching() {
        let sd = temp_card("all-slugs");
        for so in [
            "gpsp_libretro.so",
            "gambatte_libretro.so",
            "fceumm_libretro.so",
            "snes9x2005_plus_libretro.so",
            "genesis_plus_gx_libretro.so",
            "picodrive_libretro.so",
            "pcsx_rearmed_libretro.so",
            "mednafen_pce_fast_libretro.so",
            "mednafen_ngp_libretro.so",
            "mednafen_wswan_libretro.so",
            "handy_libretro.so",
            "stella2014_libretro.so",
            "prosystem_libretro.so",
            "fbneo_libretro.so",
            "fake08_libretro.so",
            "pokemini_libretro.so",
            "mednafen_vb_libretro.so",
        ] {
            touch(&sd.join("RetroArch/.retroarch/cores").join(so));
        }

        let expected = [
            ("gba", "gpsp"),
            ("gb", "gambatte"),
            ("gbc", "gambatte"),
            ("nes", "fceumm"),
            ("fds", "fceumm"),
            ("snes", "snes9x2005_plus"),
            ("md", "genesis_plus_gx"),
            ("megadrive", "genesis_plus_gx"),
            ("sms", "genesis_plus_gx"),
            ("gg", "genesis_plus_gx"),
            ("segacd", "genesis_plus_gx"),
            ("sega32x", "picodrive"),
            ("psx", "pcsx_rearmed"),
            ("ps1", "pcsx_rearmed"),
            ("pce", "mednafen_pce_fast"),
            ("pcecd", "mednafen_pce_fast"),
            ("tg16", "mednafen_pce_fast"),
            ("sgfx", "mednafen_pce_fast"),
            ("ngp", "mednafen_ngp"),
            ("ngpc", "mednafen_ngp"),
            ("ws", "mednafen_wswan"),
            ("wsc", "mednafen_wswan"),
            ("lynx", "handy"),
            ("atari2600", "stella2014"),
            ("atari7800", "prosystem"),
            ("arcade", "fbneo"),
            ("fba", "fbneo"),
            ("fbneo", "fbneo"),
            ("neogeo", "fbneo"),
            ("cps1", "fbneo"),
            ("cps2", "fbneo"),
            ("cps3", "fbneo"),
            ("pico8", "fake08"),
            ("pokemini", "pokemini"),
            ("vb", "mednafen_vb"),
        ];
        for (slug, core) in expected {
            let got = resolve_core(&sd, Os::Allium, slug)
                .unwrap_or_else(|| panic!("slug {slug} failed to resolve"));
            assert_eq!(got.core_name, core, "slug {slug}");
        }
        assert!(resolve_core(&sd, Os::Allium, "nonexistent_console").is_none());

        // OnionOS Emu folder with custom name matched through config.json rompath.
        touch(&sd.join("RetroArch/.retroarch/cores/snes9x_libretro.so"));
        let custom_emu = sd.join("Emu/SNES_EXPERT");
        std::fs::create_dir_all(&custom_emu).unwrap();
        std::fs::write(
            custom_emu.join("config.json"),
            r#"{"label":"SNES Expert","launch":"launch.sh","rompath":"../../Roms/SFC"}"#,
        )
        .unwrap();
        std::fs::write(
            custom_emu.join("launch.sh"),
            "#!/bin/sh\n./retroarch -L .retroarch/cores/snes9x_libretro.so \"$1\"\n",
        )
        .unwrap();
        assert_eq!(
            resolve_core(&sd, Os::Onion, "snes").unwrap().core_name,
            "snes9x"
        );

        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// A pointer a core got through `GET_VARIABLE` stays valid after the value changes (the old string is kept for the
    /// session), and the same value keeps the very same string.
    #[test]
    fn a_variable_pointer_a_core_keeps_stays_valid_after_the_value_changes() {
        let mut m = CoreOptionsMap::new("mock", "test");
        m.load_set_variables(&[("mock_speed", "Speed; slow|fast")]);
        let p = m.get_cstr("mock_speed").unwrap().as_ptr();
        m.load_set_variables(&[("mock_speed", "Speed; slow|fast")]);
        assert_eq!(m.get_cstr("mock_speed").unwrap().as_ptr(), p, "the same value: the same string");
        m.set_override("mock_speed", "fast");
        m.load_set_variables(&[("mock_speed", "Speed; slow|fast")]);
        assert_eq!(m.get("mock_speed"), Some("fast"));
        // SAFETY (test): the old pointer must still point at the old, unchanged string.
        let old = unsafe { std::ffi::CStr::from_ptr(p) };
        assert_eq!(old.to_str().unwrap(), "slow");
    }

    /// The systems the built-in player is recommended for are known, need no BIOS and have a Cortex-A7 core each;
    /// a disc or BIOS system is never among them.
    #[test]
    fn the_recommended_builtin_systems_need_no_bios_and_have_a_core() {
        for slug in RECOMMENDED_BUILTIN {
            let spec = find_spec(slug).unwrap_or_else(|| panic!("{slug} unknown"));
            assert!(matches!(spec.bios, BiosPolicy::None), "{slug} needs a BIOS");
            assert!(!spec.cores.is_empty(), "{slug} has no core");
            assert!(recommended_builtin(slug));
        }
        assert!(recommended_builtin("genesis") || find_spec("genesis").is_none(), "an alias of Mega Drive counts too");
        for slug in ["psx", "segacd", "fds", "pcecd", "atarilynx", "arcade", "neogeo"] {
            assert!(!recommended_builtin(slug), "{slug} is not a light system");
        }
    }

}
