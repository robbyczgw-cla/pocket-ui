//! Declarative per-device and per-game compatibility profile resolution (`assets/data/game-profiles/*.toml`).
//!
//! Resolves Layer 3 (`DeviceTier` defaults) and Layer 4 (matched game profile rule) into `recommended` core options
//! that feed into `core_options::OptionSet` above RetroArch's underlay and core curation, and strictly below explicit
//! user `opt.*` overrides.

use std::path::Path;

use crate::device_tier::DeviceTier;
pub use crate::game_profiles_data::{GameProfile, ProfileRule, TierDefault, PROFILES, TIER_DEFAULTS};
use crate::n64_header::{self, N64Header};

/// Runtime hardware capabilities that profile rules may require.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// True when Vulkan 1.1+ compute with 8-bit/16-bit storage is available for ParaLLEl-RDP.
    pub vulkan_parallel_rdp: bool,
}

impl Capabilities {
    /// Capabilities of the running platform.
    pub fn here() -> Self {
        // Vulkan ParaLLEl-RDP hardware probing is wired in the N64 Vulkan core slice; keep off until built.
        Self { vulkan_parallel_rdp: false }
    }
}

/// Identifying facts about a ROM used to look up its game profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RomIdentity {
    /// N64 header CRC1-CRC2 pair (`"CA12B547-71FA4EE4"`), uppercase.
    pub crc_pair: Option<String>,
    /// Optical disc serial (`"ULUS10339"`), normalized uppercase alphanumeric.
    pub disc_serial: Option<String>,
    /// 4-byte N64 cartridge code (`"NPFE"`), uppercase.
    pub game_code: Option<String>,
    /// 3-byte region-agnostic N64 cartridge code (`"NPF"`), uppercase.
    pub game_code_base: Option<String>,
    /// Normalized N64 internal ROM name (`"POKEMON SNAP"`).
    pub internal_name: Option<String>,
    /// Primary filename stem for fallback word and serial matching.
    pub file_stem: String,
    /// Optional secondary filename stem (for example, original display name when content is staged under a temp name).
    pub alt_stem: Option<String>,
}

impl RomIdentity {
    /// Builds an identity from an already-parsed N64 header (zero disk I/O).
    pub fn from_n64_header(header: &N64Header, file_stem: &str) -> Self {
        Self {
            crc_pair: Some(header.crc_pair()),
            disc_serial: None,
            game_code: header.game_code_str(),
            game_code_base: header.game_code_base(),
            internal_name: (!header.internal_name.is_empty()).then(|| normalize_upper_words(&header.internal_name)),
            file_stem: file_stem.to_string(),
            alt_stem: None,
        }
    }

    /// Filename-only identity (zero disk I/O).
    pub fn from_stem(file_stem: &str) -> Self {
        Self { file_stem: file_stem.to_string(), ..Default::default() }
    }

    /// Builds an identity from a ROM path, reading the 64-byte N64 header (cached in `data_dir` when supplied).
    pub fn from_path(system: &str, rom: &Path, data_dir: Option<&Path>) -> Self {
        Self::from_rom_and_name(system, rom, rom, data_dir)
    }

    /// Builds an identity reading bytes from `content_rom` and taking fallback title hints from both
    /// `content_rom` and `display_rom` (useful on Android when content URIs are staged separately).
    pub fn from_rom_and_name(system: &str, content_rom: &Path, display_rom: &Path, data_dir: Option<&Path>) -> Self {
        let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let file_stem = stem(content_rom);
        let display_stem = stem(display_rom);
        let alt_stem = (!display_stem.is_empty() && display_stem != file_stem).then_some(display_stem);

        if system.eq_ignore_ascii_case("n64") {
            let header = match data_dir {
                Some(dir) => n64_header::read_cached(dir, content_rom),
                None => n64_header::read_rom(content_rom),
            };
            if let Some(h) = header {
                let mut id = Self::from_n64_header(&h, &file_stem);
                id.alt_stem = alt_stem;
                return id;
            }
        }
        // Lightweight cached disc serial lookup (<data>/identify/discs.tsv) without opening large disc images.
        let disc_serial = data_dir
            .filter(|_| crate::disc_serial::family(&system.to_ascii_lowercase()).is_some())
            .and_then(|dir| {
                crate::disc_serial::cached_serial(dir, content_rom)
                    .or_else(|| (display_rom != content_rom).then(|| crate::disc_serial::cached_serial(dir, display_rom)).flatten())
            })
            .map(|s| normalize_serial(&s))
            .filter(|s| !s.is_empty());
        Self { disc_serial, file_stem, alt_stem, ..Default::default() }
    }

    fn tag(&self) -> Option<&str> {
        self.game_code
            .as_deref()
            .or(self.disc_serial.as_deref())
            .or(self.crc_pair.as_deref())
            .or(self.game_code_base.as_deref())
    }
}

/// How a game profile matched, from most specific to most general.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    Crc,
    Serial,
    GameCode,
    GameCodeBase,
    InternalName,
    Title,
}

/// Result of resolving tier defaults (Layer 3) and a game profile (Layer 4) for one launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedProfile {
    pub tier: DeviceTier,
    pub caps: Capabilities,
    pub profile: Option<&'static GameProfile>,
    pub match_kind: Option<MatchKind>,
    /// Layer 3: system/device-tier defaults (console-wide, without any per-game profile).
    pub tier_options: Vec<(&'static str, &'static str)>,
    /// Layer 4: matched per-game compatibility profile options only (this game only).
    pub game_options: Vec<(&'static str, &'static str)>,
    /// Combined recommended core options: Layer 3 tier defaults overlaid with Layer 4 matched profile rule.
    pub options: Vec<(&'static str, &'static str)>,
}

impl ResolvedProfile {
    /// One concise startup log line when any tier default or game profile options apply.
    pub fn log_line(&self, core: &str, id: &RomIdentity) -> Option<String> {
        if self.options.is_empty() && self.profile.is_none() {
            return None;
        }
        let subject = match self.profile {
            Some(p) => match id.tag() {
                Some(tag) => format!("{} [{tag}]", p.id),
                None => p.id.to_string(),
            },
            None => "tier defaults".to_string(),
        };
        Some(format!(
            "game profile: {subject} -> {core} (tier={}, vk_prdp={}): {} options",
            self.tier.as_str(),
            self.caps.vulkan_parallel_rdp,
            self.options.len(),
        ))
    }

    /// Converts Layer 3 system/device-tier defaults into owned pairs for `core_options::OptionLayers::recommended`.
    pub fn tier_owned_pairs(&self) -> Vec<(String, String)> {
        self.tier_options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    /// Converts Layer 4 per-game profile options into owned pairs for `core_options::OptionLayers::game_profile`.
    pub fn game_owned_pairs(&self) -> Vec<(String, String)> {
        self.game_options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    /// Converts combined resolved options into owned pairs for callers that do not split Layers 3 and 4.
    pub fn to_owned_pairs(&self) -> Vec<(String, String)> {
        self.options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }
}

fn normalize_upper_words(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_uppercase()
}

fn normalize_serial(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

/// Extracts normalized title phrase (`" word1 word2 "`) and candidate serial tokens from a filename stem.
fn stem_tokens(stem: &str) -> (String, Vec<String>) {
    let lower = stem.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let phrase = if words.is_empty() { String::new() } else { format!(" {} ", words.join(" ")) };
    let mut serials: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
    serials.extend(words.windows(2).map(|pair| format!("{}{}", pair[0].to_ascii_uppercase(), pair[1].to_ascii_uppercase())));
    (phrase, serials)
}

fn overlay(target: &mut Vec<(&'static str, &'static str)>, layer: &[(&'static str, &'static str)]) {
    for &(k, v) in layer {
        if let Some(slot) = target.iter_mut().find(|(ek, _)| *ek == k) {
            slot.1 = v;
        } else {
            target.push((k, v));
        }
    }
}

fn rule_matches(rule: &ProfileRule, core: &str, tier: DeviceTier, caps: Capabilities) -> bool {
    rule.core == core && rule.tiers.contains(&tier) && (!rule.requires_vulkan_parallel_rdp || caps.vulkan_parallel_rdp)
}

fn find_profile(system: &str, core: &str, id: &RomIdentity) -> Option<(&'static GameProfile, MatchKind)> {
    let candidates: Vec<&'static GameProfile> = PROFILES
        .iter()
        .filter(|p| (system.is_empty() || p.system.eq_ignore_ascii_case(system)) && p.rules.iter().any(|r| r.core == core))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    // 1. Exact CRC1-CRC2 (N64).
    if let Some(crc) = id.crc_pair.as_deref() {
        let crc_up = crc.to_ascii_uppercase();
        if let Some(&p) = candidates.iter().find(|p| p.crcs.iter().any(|&c| c == crc_up)) {
            return Some((p, MatchKind::Crc));
        }
    }

    // 1b. Exact disc serial (from header or whole-token filename serial).
    let mut all_serials: Vec<String> = Vec::new();
    if let Some(s) = id.disc_serial.as_deref() {
        let norm = normalize_serial(s);
        if !norm.is_empty() {
            all_serials.push(norm);
        }
    }
    let (phrase_primary, serials_primary) = stem_tokens(&id.file_stem);
    all_serials.extend(serials_primary);
    let alt_tokens = id.alt_stem.as_deref().map(stem_tokens);
    if let Some((_, ref serials_alt)) = alt_tokens {
        all_serials.extend(serials_alt.iter().cloned());
    }
    if !all_serials.is_empty() {
        if let Some(&p) = candidates
            .iter()
            .find(|p| p.serials.iter().any(|&s| all_serials.iter().any(|cand| cand == s)))
        {
            return Some((p, MatchKind::Serial));
        }
    }

    // 2. Exact 4-byte N64 cartridge code (includes region byte).
    if let Some(code) = id.game_code.as_deref() {
        let code_up = code.to_ascii_uppercase();
        if code_up.len() == 4 {
            if let Some(&p) = candidates.iter().find(|p| p.codes.iter().any(|&c| c == code_up)) {
                return Some((p, MatchKind::GameCode));
            }
        }
    }

    // 3. 3-byte region-agnostic N64 cartridge code.
    if let Some(base) = id.game_code_base.as_deref() {
        let base_up = base.to_ascii_uppercase();
        if base_up.len() == 3 {
            if let Some(&p) = candidates.iter().find(|p| p.codes.iter().any(|&c| c == base_up)) {
                return Some((p, MatchKind::GameCodeBase));
            }
        }
    }

    // 4. Normalized N64 internal ROM name.
    if let Some(name) = id.internal_name.as_deref() {
        let norm = normalize_upper_words(name);
        if !norm.is_empty() {
            if let Some(&p) = candidates.iter().find(|p| p.internal_names.iter().any(|&n| n == norm)) {
                return Some((p, MatchKind::InternalName));
            }
        }
    }

    // 5. Normalized filename title fallback (whole words only).
    let phrases: Vec<&str> = std::iter::once(phrase_primary.as_str())
        .chain(alt_tokens.as_ref().map(|(p, _)| p.as_str()))
        .filter(|p| !p.is_empty())
        .collect();
    for phrase in phrases {
        if let Some(&p) = candidates
            .iter()
            .find(|p| p.titles.iter().any(|&t| phrase.contains(&format!(" {t} "))))
        {
            return Some((p, MatchKind::Title));
        }
    }

    None
}

/// Resolves Layer 3 (`tier_default`) and Layer 4 (matched `GameProfile` rule) for `(system, core, id, tier, caps)`.
/// Layer 4 options override Layer 3 options for the same key.
pub fn resolve(system: &str, core: &str, id: &RomIdentity, tier: DeviceTier, caps: Capabilities) -> ResolvedProfile {
    let mut tier_options: Vec<(&'static str, &'static str)> = Vec::new();
    for td in TIER_DEFAULTS {
        if td.system.eq_ignore_ascii_case(system)
            && td.core == core
            && td.tiers.contains(&tier)
            && (!td.requires_vulkan_parallel_rdp || caps.vulkan_parallel_rdp)
        {
            overlay(&mut tier_options, td.options);
        }
    }
    let mut game_options: Vec<(&'static str, &'static str)> = Vec::new();
    let matched = find_profile(system, core, id);
    if let Some((profile, _)) = matched {
        if let Some(rule) = profile.rules.iter().find(|r| rule_matches(r, core, tier, caps)) {
            overlay(&mut game_options, rule.options);
        }
    }
    let mut options = tier_options.clone();
    overlay(&mut options, &game_options);
    ResolvedProfile {
        tier,
        caps,
        profile: matched.map(|(p, _)| p),
        match_kind: matched.map(|(_, kind)| kind),
        tier_options,
        game_options,
        options,
    }
}

/// Resolves Layer 4 only (matched per-game profile options without Layer 3 tier defaults).
/// Used where callers only ask for game-specific overrides (such as `core_options::game_defaults`).
pub fn resolve_profile_only(system: &str, core: &str, id: &RomIdentity, tier: DeviceTier, caps: Capabilities) -> ResolvedProfile {
    let matched = find_profile(system, core, id);
    let mut game_options = Vec::new();
    if let Some((profile, _)) = matched {
        if let Some(rule) = profile.rules.iter().find(|r| rule_matches(r, core, tier, caps)) {
            overlay(&mut game_options, rule.options);
        }
    }
    ResolvedProfile {
        tier,
        caps,
        profile: matched.map(|(p, _)| p),
        match_kind: matched.map(|(_, kind)| kind),
        tier_options: Vec::new(),
        options: game_options.clone(),
        game_options,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()))
    }

    fn run_gen_check(script: &Path) -> std::process::Output {
        std::process::Command::new(script)
            .arg("--check")
            .env("LC_ALL", "C")
            .env("PYTHONCOERCECLOCALE", "0")
            .env("PYTHONUTF8", "0")
            .output()
            .unwrap_or_else(|e| panic!("running {}: {e}", script.display()))
    }

    #[test]
    fn resolves_n64_tier_defaults_and_profiles_by_header_and_capability() {
        let no_vk = Capabilities { vulkan_parallel_rdp: false };
        let with_vk = Capabilities { vulkan_parallel_rdp: true };

        // Unlisted N64 game gets tier defaults only.
        let unknown = RomIdentity::from_stem("Super Mario 64 (USA)");
        let low = resolve("n64", "mupen64plus_next", &unknown, DeviceTier::Low, no_vk);
        assert_eq!(low.profile, None);
        assert!(low.options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Off")));
        assert!(low.options.contains(&("mupen64plus-EnableNativeResFactor", "1")));
        assert!(low.options.contains(&("mupen64plus-ThreadedRenderer", "True")));

        let high = resolve("n64", "mupen64plus_next", &unknown, DeviceTier::High, no_vk);
        assert!(high.options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Async")));
        assert!(high.options.contains(&("mupen64plus-EnableCopyDepthToRDRAM", "Software")));

        // Pokemon Snap matched by 3-byte code NPF (even when filename is opaque!).
        let header = N64Header {
            byte_order: n64_header::ByteOrder::Z64,
            crc1: 0xCA12_B547,
            crc2: 0x71FA_4EE4,
            internal_name: "POKEMON SNAP".into(),
            game_code: *b"NPFE",
            rom_version: 0,
        };
        let snap_id = RomIdentity::from_n64_header(&header, "0123_opaque_dump");

        // Without Vulkan ParaLLEl-RDP -> GLideN64 Sync readback rule overrides Low tier's Off!
        let snap_low = resolve("n64", "mupen64plus_next", &snap_id, DeviceTier::Low, no_vk);
        assert_eq!(snap_low.profile.map(|p| p.id), Some("pokemon-snap"));
        assert_eq!(snap_low.match_kind, Some(MatchKind::GameCodeBase));
        assert!(snap_low.options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Sync")));
        assert!(snap_low.options.contains(&("mupen64plus-EnableCopyAuxToRDRAM", "True")));
        assert!(snap_low.options.contains(&("mupen64plus-EnableNativeResFactor", "1")), "non-overridden tier default kept");
        assert!(snap_low.log_line("mupen64plus_next", &snap_id).unwrap().contains("pokemon-snap [NPFE]"));

        // With Vulkan ParaLLEl-RDP on High -> selects parallel RDP/RSP rule; on Mid -> still GLideN64!
        let snap_high_vk = resolve("n64", "mupen64plus_next", &snap_id, DeviceTier::High, with_vk);
        assert!(snap_high_vk.options.contains(&("mupen64plus-rdp-plugin", "parallel")));
        assert!(snap_high_vk.options.contains(&("mupen64plus-rsp-plugin", "parallel")));
        assert!(snap_high_vk.options.contains(&("mupen64plus-parallel-rdp-synchronous", "True")));

        let snap_mid_vk = resolve("n64", "mupen64plus_next", &snap_id, DeviceTier::Mid, with_vk);
        assert!(snap_mid_vk.options.contains(&("mupen64plus-rdp-plugin", "gliden64")));
        assert!(snap_mid_vk.options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Sync")));

        // Space Station Silicon Valley disables extra memory on every tier.
        let ssv = RomIdentity::from_stem("Space Station Silicon Valley (USA)");
        for tier in DeviceTier::ALL {
            let res = resolve("n64", "mupen64plus_next", &ssv, tier, no_vk);
            assert_eq!(res.profile.map(|p| p.id), Some("space-station-silicon-valley"));
            assert!(res.options.contains(&("mupen64plus-ForceDisableExtraMem", "True")), "{tier:?}");
        }

        // Ocarina of Time matches USA (CZLE), Gold Rev 0 (CZGE), and PAL (NZLP).
        for code in [*b"CZLE", *b"CZGE", *b"NZLP"] {
            let h = N64Header {
                byte_order: n64_header::ByteOrder::Z64,
                crc1: 0,
                crc2: 0,
                internal_name: String::new(),
                game_code: code,
                rom_version: 0,
            };
            let id = RomIdentity::from_n64_header(&h, "opaque");
            let res = resolve("n64", "mupen64plus_next", &id, DeviceTier::Low, no_vk);
            assert_eq!(res.profile.map(|p| p.id), Some("zelda-ocarina-of-time"), "{code:?}");
            assert!(res.options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Async")));
        }

        // Kirby 64 uses real libretro option value "True" (display label Fast) on Low/Mid, "Compatible" on High/Ultra.
        let kirby = RomIdentity::from_stem("Kirby 64 - The Crystal Shards (USA)");
        let k_low = resolve("n64", "mupen64plus_next", &kirby, DeviceTier::Low, no_vk);
        let k_high = resolve("n64", "mupen64plus_next", &kirby, DeviceTier::High, no_vk);
        assert!(k_low.options.contains(&("mupen64plus-EnableN64DepthCompare", "True")));
        assert!(k_high.options.contains(&("mupen64plus-EnableN64DepthCompare", "Compatible")));
    }

    #[test]
    fn matching_priority_prefers_specific_header_over_conflicting_filename() {
        // Header says Paper Mario (NMQE), filename wrongly says GoldenEye 007: header code MUST win over filename!
        let header = N64Header {
            byte_order: n64_header::ByteOrder::V64,
            crc1: 0x65EE_E53A,
            crc2: 0xED7D_733C,
            internal_name: "PAPER MARIO".into(),
            game_code: *b"NMQE",
            rom_version: 0,
        };
        let id = RomIdentity::from_n64_header(&header, "GoldenEye 007 (USA)");
        let res = resolve("n64", "mupen64plus_next", &id, DeviceTier::High, Capabilities::default());
        assert_eq!(res.profile.map(|p| p.id), Some("paper-mario"));
        assert_eq!(res.match_kind, Some(MatchKind::GameCodeBase));

        // Internal name beats filename when game_code is blank (homebrew/patched ROM).
        let id_internal = RomIdentity {
            internal_name: Some("SILICON VALLEY".into()),
            file_stem: "Pokemon Snap".into(),
            ..Default::default()
        };
        let res = resolve("n64", "mupen64plus_next", &id_internal, DeviceTier::Mid, Capabilities::default());
        assert_eq!(res.profile.map(|p| p.id), Some("space-station-silicon-valley"));
        assert_eq!(res.match_kind, Some(MatchKind::InternalName));
    }

    #[test]
    fn psp_profiles_migrate_legacy_game_defaults_cleanly() {
        for name in [
            "Wild_ARMs_XF",
            "WildARMs XF",
            "ULUS-10339",
            "ULES_01085",
            "UCAS40161",
            "Wild Arms - Crossfire",
            "Crisis_Core_Final_Fantasy_VII",
            "ULES-01046",
            "ULJM05275",
            "game [ULUS-10339]",
        ] {
            let res = resolve_profile_only("psp", "ppsspp", &RomIdentity::from_stem(name), DeviceTier::High, Capabilities::default());
            assert_eq!(res.options, vec![("ppsspp_skip_gpu_readbacks", "enabled")], "{name}");
        }
        for name in ["ULUS103390", "NotWild Arms XF", "Crisis Coreish", "EBOOT", "Valkyria Chronicles II (USA)"] {
            let res = resolve_profile_only("psp", "ppsspp", &RomIdentity::from_stem(name), DeviceTier::High, Capabilities::default());
            assert!(res.options.is_empty(), "{name}");
        }
    }

    /// Byte-for-byte drift guard under an ASCII locale (`LC_ALL=C PYTHONUTF8=0`), verifying executable bit,
    /// schema validity, and exact sync between `assets/data/game-profiles/*.toml` and `src/game_profiles_data.rs`.
    #[test]
    fn the_generated_game_profiles_match_the_generator() {
        let script = repo_root().join("scripts/game-profiles-gen.py");
        let out = run_gen_check(&script);
        assert!(
            out.status.success(),
            "{} --check failed ({}):\n{}{}",
            script.display(),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }

    /// Proves the generator rejects invalid core option values, duplicate IDs/codes, jargon in player summaries,
    /// and hand-edited drift in `src/game_profiles_data.rs` under `LC_ALL=C PYTHONUTF8=0`.
    #[test]
    fn the_generator_rejects_bad_values_collisions_jargon_and_drift() {
        let root = repo_root();
        let dir = tempfile::tempdir().expect("tempdir");
        for rel in [
            "scripts/game-profiles-gen.py",
            "assets/data/host-paced-options.tsv",
            "assets/data/game-profiles/n64.toml",
            "assets/data/game-profiles/psp.toml",
            "assets/data/game-profiles/dreamcast.toml",
            "assets/data/game-profiles/ps2.toml",
            "src/game_profiles_data.rs",
        ] {
            let dst = dir.path().join(rel);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(root.join(rel), &dst).unwrap();
        }
        let script = dir.path().join("scripts/game-profiles-gen.py");
        let n64_path = dir.path().join("assets/data/game-profiles/n64.toml");
        let dc_path = dir.path().join("assets/data/game-profiles/dreamcast.toml");
        let psp_path = dir.path().join("assets/data/game-profiles/psp.toml");
        let ps2_path = dir.path().join("assets/data/game-profiles/ps2.toml");
        let rust_path = dir.path().join("src/game_profiles_data.rs");
        let clean_n64 = std::fs::read_to_string(&n64_path).unwrap();
        let clean_dc = std::fs::read_to_string(&dc_path).unwrap();
        let clean_psp = std::fs::read_to_string(&psp_path).unwrap();
        let clean_ps2 = std::fs::read_to_string(&ps2_path).unwrap();
        let clean_rust = std::fs::read_to_string(&rust_path).unwrap();

        assert!(run_gen_check(&script).status.success(), "clean copy passes");

        let bad_cases = [
            (
                "invalid option value",
                &n64_path,
                &clean_n64,
                "\n[[profile]]\nid = \"bad-val\"\ntitle = \"Bad Val\"\ncodes = [\"ZZZ\"]\nsummary = \"Fixes graphics.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = { \"mupen64plus-ThreadedRenderer\" = \"enabled\" }\n",
                "invalid for core",
            ),
            (
                "duplicate code collision",
                &n64_path,
                &clean_n64,
                "\n[[profile]]\nid = \"dup-code\"\ntitle = \"Dup Code\"\ncodes = [\"NPF\"]\nsummary = \"Fixes graphics.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = { \"mupen64plus-ThreadedRenderer\" = \"True\" }\n",
                "collides with profile",
            ),
            (
                "jargon in summary",
                &n64_path,
                &clean_n64,
                "\n[[profile]]\nid = \"bad-summary\"\ntitle = \"Bad Summary\"\ncodes = [\"ZZY\"]\nsummary = \"Fixes RDRAM readback issues.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = { \"mupen64plus-ThreadedRenderer\" = \"True\" }\n",
                "jargon",
            ),
            (
                "invalid flycast option value",
                &dc_path,
                &clean_dc,
                "\n[[profile]]\nid = \"bad-dc\"\ntitle = \"Bad DC\"\ntitles = [\"bad dc\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"flycast\"\ntiers = [\"low\"]\noptions = { \"flycast_cable_type\" = \"HDMI\" }\n",
                "invalid for core",
            ),
            (
                "flycast option the core does not have",
                &dc_path,
                &clean_dc,
                "\n[[profile]]\nid = \"bad-dsp\"\ntitle = \"Bad DSP\"\ntitles = [\"bad dsp\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"flycast\"\ntiers = [\"low\"]\noptions = { \"flycast_dsp\" = \"disabled\" }\n",
                "not in the allowlist",
            ),
            (
                "n64 low tier without framebuffer emulation at 640x480",
                &n64_path,
                &clean_n64,
                "\n[[profile]]\nid = \"bad-fb\"\ntitle = \"Bad FB\"\ncodes = [\"ZZX\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = { \"mupen64plus-EnableFBEmulation\" = \"False\" }\n",
                "draws at",
            ),
            (
                // The default for Vulkan is fine alone and so is the rule; a start with Vulkan gets both.
                "n64 low tier default for Vulkan under a rule for every renderer",
                &n64_path,
                &clean_n64,
                "\n[[tier_default]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\nrequires = [\"vulkan_parallel_rdp\"]\noptions = { \"mupen64plus-EnableFBEmulation\" = \"False\", \"mupen64plus-43screensize\" = \"320x240\" }\n\n[[profile]]\nid = \"bad-mix\"\ntitle = \"Bad Mix\"\ncodes = [\"ZZV\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = { \"mupen64plus-43screensize\" = \"640x480\" }\n",
                "profile 'bad-mix' rule[0] (with Vulkan): with EnableFBEmulation 'False' tier 'low' draws at 640x480",
            ),
            (
                "psp frameskip",
                &psp_path,
                &clean_psp,
                "\n[[profile]]\nid = \"bad-skip\"\ntitle = \"Bad Skip\"\ntitles = [\"bad skip\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"ppsspp\"\ntiers = [\"mid\"]\noptions = { \"ppsspp_frameskip\" = \"1\" }\n",
                "may not set 'ppsspp_frameskip'",
            ),
            (
                // Neither version of the core offers "Off" here: it would fall back to its own default without a word.
                "psp effect resolution under a value the core does not have",
                &psp_path,
                &clean_psp,
                "\n[[tier_default]]\ncore = \"ppsspp\"\ntiers = [\"ultra\"]\noptions = { \"ppsspp_lower_resolution_for_effects\" = \"Off\" }\n",
                "invalid for core",
            ),
            (
                "invalid armsx2 option key",
                &ps2_path,
                &clean_ps2,
                "\n[[profile]]\nid = \"bad-ps2\"\ntitle = \"Bad PS2\"\ntitles = [\"bad ps2\"]\nsummary = \"Keeps snow smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"armsx2\"\ntiers = [\"high\"]\noptions = { \"EmuCore/GS::FakeOption\" = \"1\" }\n",
                "not in the allowlist",
            ),
        ];
        for (label, target, clean, extra, expect_err) in bad_cases {
            std::fs::write(target, format!("{clean}{extra}")).unwrap();
            let out = run_gen_check(&script);
            let err = String::from_utf8_lossy(&out.stderr);
            std::fs::write(target, clean).unwrap();
            assert!(!out.status.success(), "{label}: must fail");
            assert!(err.contains(expect_err), "{label}: expected {expect_err:?} in stderr, got: {err}");
        }

        // Nothing changes the pace of a PSP game, under either spelling: a tier may name only the neutral value, a game's
        // profile not even that.
        let mid = "[[tier_default]]\ncore = \"ppsspp\"\ntiers = [\"mid\"]\noptions = { ";
        assert_eq!(clean_psp.matches(mid).count(), 1, "Mid has one default");
        for (key, neutral, other) in PSP_PACE {
            let tier = |value: &str| clean_psp.replacen(mid, &format!("{mid}\"{key}\" = \"{value}\", "), 1);
            let game = format!("{clean_psp}\n[[profile]]\nid = \"pace\"\ntitle = \"Pace\"\ntitles = [\"pace\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"ppsspp\"\ntiers = [\"mid\"]\noptions = {{ \"{key}\" = \"{neutral}\" }}\n");
            for (text, says) in [(tier(other), format!("'{key}' must stay '{neutral}'")), (game, format!("may not set '{key}'")), (tier(neutral), "differs from".into())] {
                std::fs::write(&psp_path, text).unwrap();
                let out = run_gen_check(&script);
                std::fs::write(&psp_path, &clean_psp).unwrap();
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(!out.status.success() && err.contains(&says), "{key}: expected {says:?} in stderr, got: {err}");
            }
        }

        // Left out, framebuffer emulation is whatever a RetroArch file beneath the profiles says: Low has to name it.
        let named = "\"mupen64plus-EnableFBEmulation\" = \"True\", \"mupen64plus-EnableNativeResFactor\" = \"1\"";
        assert_eq!(clean_n64.matches(named).count(), 1, "the Low tier default names both");
        std::fs::write(&n64_path, clean_n64.replace(named, "\"mupen64plus-EnableNativeResFactor\" = \"1\"")).unwrap();
        let inherited = run_gen_check(&script);
        std::fs::write(&n64_path, &clean_n64).unwrap();
        let err = String::from_utf8_lossy(&inherited.stderr);
        assert!(err.contains("n64 tier_default (without Vulkan): with EnableFBEmulation 'False' tier 'low' draws at the size it inherits"), "{err}");

        // Framebuffer emulation may go off on Low when the rule names the small picture itself.
        std::fs::write(&n64_path, format!("{clean_n64}\n[[profile]]\nid = \"small-fb\"\ntitle = \"Small FB\"\ncodes = [\"ZZW\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"low\"]\noptions = {{ \"mupen64plus-EnableFBEmulation\" = \"False\", \"mupen64plus-43screensize\" = \"320x240\" }}\n")).unwrap();
        let small = run_gen_check(&script);
        std::fs::write(&n64_path, &clean_n64).unwrap();
        assert!(String::from_utf8_lossy(&small.stderr).contains("differs from"), "only the generated file is behind: {}", String::from_utf8_lossy(&small.stderr));

        // The Resolution row sets only the factor on High and Ultra: each has to end up with framebuffer emulation on, whether
        // its default leaves the key out, turns it off, or a game's rule does.
        let head = "[[tier_default]]\ncore = \"mupen64plus_next\"\ntiers = [\"high\", \"ultra\"]\n";
        let (above, rest) = clean_n64.split_once(head).expect("High and Ultra share one default");
        let (options, below) = rest.split_once('\n').unwrap();
        let on = ", \"mupen64plus-EnableFBEmulation\" = \"True\"";
        assert_eq!(options.matches(on).count(), 1, "the High and Ultra default names it");
        let (open, off) = (options.replace(on, ""), options.replace(on, ", \"mupen64plus-EnableFBEmulation\" = \"False\""));
        let split = |high: &str, ultra: &str| {
            let default = |tier: &str, options: &str| format!("[[tier_default]]\ncore = \"mupen64plus_next\"\ntiers = [\"{tier}\"]\n{options}\n");
            format!("{above}{}\n{}{below}", default("high", high), default("ultra", ultra))
        };
        let rule = |tier: &str, options: &str| {
            format!("{clean_n64}\n[[profile]]\nid = \"fb-rule\"\ntitle = \"FB Rule\"\ncodes = [\"ZZU\"]\nsummary = \"Keeps racing smooth.\"\nwhy = \"Test.\"\nsource = \"Test\"\n[[profile.rule]]\ncore = \"mupen64plus_next\"\ntiers = [\"{tier}\"]\noptions = {{ {options} }}\n")
        };
        let no_fb = "\"mupen64plus-EnableFBEmulation\" = \"False\"";
        let refused = [
            ("both leave it open", format!("{above}{head}{open}\n{below}"), "n64 tier_default (without Vulkan): tier 'high' leaves EnableFBEmulation open"),
            ("only High leaves it open", split(&open, options), "n64 tier_default (without Vulkan): tier 'high' leaves EnableFBEmulation open"),
            ("only Ultra leaves it open", split(options, &open), "n64 tier_default (without Vulkan): tier 'ultra' leaves EnableFBEmulation open"),
            ("only High turns it off", split(&off, options), "n64 tier_default (without Vulkan): tier 'high' has EnableFBEmulation 'False'"),
            ("only Ultra turns it off", split(options, &off), "n64 tier_default (without Vulkan): tier 'ultra' has EnableFBEmulation 'False'"),
            ("a rule turns it off on High", rule("high", no_fb), "profile 'fb-rule' rule[0] (without Vulkan): tier 'high' has EnableFBEmulation 'False'"),
            ("a rule turns it off on Ultra", rule("ultra", no_fb), "profile 'fb-rule' rule[0] (without Vulkan): tier 'ultra' has EnableFBEmulation 'False'"),
        ];
        let mut missed = Vec::new();
        for (what, toml, expect) in refused {
            std::fs::write(&n64_path, toml).unwrap();
            let out = run_gen_check(&script);
            let err = String::from_utf8_lossy(&out.stderr);
            if out.status.success() || !err.contains(expect) {
                missed.push(format!("{what}: {}", err.trim()));
            }
        }
        // Named on each of the two, or with ParaLLEl drawing, which has no such option, only the generated file is behind.
        let parallel = format!("\"mupen64plus-rdp-plugin\" = \"parallel\", {no_fb}");
        for (what, toml) in [("a default each", split(options, options)), ("ParaLLEl on Ultra", rule("ultra", &parallel))] {
            std::fs::write(&n64_path, toml).unwrap();
            let err = String::from_utf8_lossy(&run_gen_check(&script).stderr).into_owned();
            if !err.contains("differs from") {
                missed.push(format!("{what} is fine: {}", err.trim()));
            }
        }
        std::fs::write(&n64_path, &clean_n64).unwrap();
        assert!(missed.is_empty(), "{}", missed.join("\n"));

        // Hand-edited drift in generated Rust file must fail.
        let tampered = format!("{clean_rust}\n// hand edit\n");
        std::fs::write(&rust_path, tampered).unwrap();
        let drift = run_gen_check(&script);
        assert!(!drift.status.success(), "hand-edited src/game_profiles_data.rs must fail");
        assert!(String::from_utf8_lossy(&drift.stderr).contains("src/game_profiles_data.rs"));
    }

    #[test]
    fn h700_brick_low_tier_profiles_apply_to_psp_dc_n64_while_user_opt_wins() {
        use crate::core_options::{OptionDef, OptionLayers, OptionSet};
        let caps = Capabilities::default();

        // 1. Dreamcast Low tier (Sonic Adventure 2): profile sets per-strip + auto_skip_frame=some, user override wins.
        let dc_id = RomIdentity::from_stem("Sonic Adventure 2 (USA)");
        let dc = resolve("dreamcast", "flycast", &dc_id, DeviceTier::Low, caps);
        assert_eq!(dc.profile.map(|p| p.id), Some("sonic-adventure-2"));
        assert!(dc.game_options.contains(&("flycast_alpha_sorting", "per-strip (fast, least accurate)")));
        assert!(dc.tier_options.contains(&("flycast_internal_resolution", "640x480")));
        let dc_defs = vec![
            OptionDef {
                key: "flycast_alpha_sorting".into(),
                label: "Alpha Sorting".into(),
                values: vec![
                    ("per-triangle (normal)".into(), "Per-Triangle".into()),
                    ("per-strip (fast, least accurate)".into(), "Per-Strip".into()),
                ],
                default: "per-triangle (normal)".into(),
                visible: true,
                ..Default::default()
            },
            OptionDef {
                key: "flycast_auto_skip_frame".into(),
                label: "Auto Frame Skip".into(),
                values: vec![("disabled".into(), "Disabled".into()), ("some".into(), "Some".into())],
                default: "disabled".into(),
                visible: true,
                ..Default::default()
            },
        ];
        let layers = OptionLayers {
            recommended: dc.tier_owned_pairs(),
            game_profile: dc.game_owned_pairs(),
            saved: vec![("flycast_alpha_sorting".into(), "per-triangle (normal)".into())],
            ..Default::default()
        };
        let mut set = OptionSet::with_layers(crate::core_options::curation("flycast"), &layers);
        set.declare(vec![], dc_defs);
        assert_eq!(set.get("flycast_alpha_sorting"), Some("per-triangle (normal)"), "user opt.* wins over profile");
        assert_eq!(set.get("flycast_auto_skip_frame"), Some("some"), "untouched profile key still applies");

        // 2. PSP Low tier (God of War: Chains of Olympus) applies on Low, stays unthrottled on High.
        let gow_id = RomIdentity::from_stem("God of War - Chains of Olympus (USA) [UCUS-98653]");
        let gow_low = resolve("psp", "ppsspp", &gow_id, DeviceTier::Low, caps);
        assert_eq!(gow_low.profile.map(|p| p.id), Some("god-of-war-chains-of-olympus"));
        assert!(gow_low.game_options.contains(&("ppsspp_lower_resolution_for_effects", "Aggressive")));
        let gow_high = resolve("psp", "ppsspp", &gow_id, DeviceTier::High, caps);
        assert!(gow_high.game_options.is_empty(), "High tier stays unthrottled");
        assert!(gow_high.tier_options.contains(&("ppsspp_spline_quality", "High")));
        assert!(gow_high.tier_options.contains(&("ppsspp_lower_resolution_for_effects", "disabled")));

        // 3. N64 Low tier (F-Zero X) keeps the RDRAM copies off while High keeps the standard Async tier default
        // (its resolution: `every_low_tier_n64_game_draws_at_the_consoles_own_resolution`).
        let fz_id = RomIdentity::from_stem("F-Zero X (USA)");
        let fz_low = resolve("n64", "mupen64plus_next", &fz_id, DeviceTier::Low, caps);
        assert_eq!(fz_low.profile.map(|p| p.id), Some("f-zero-x"));
        assert!(fz_low.game_options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Off")));
        let fz_high = resolve("n64", "mupen64plus_next", &fz_id, DeviceTier::High, caps);
        assert!(fz_high.game_options.is_empty());
        assert!(fz_high.tier_options.contains(&("mupen64plus-EnableCopyColorToRDRAM", "Async")));
    }

    /// An option as a core declares it: its values and the one it starts with.
    fn option(key: &str, values: &[&str], default: &str) -> crate::core_options::OptionDef {
        crate::core_options::OptionDef {
            key: key.into(),
            label: key.into(),
            values: values.iter().map(|v| (v.to_string(), v.to_string())).collect(),
            default: default.into(),
            visible: true,
            ..Default::default()
        }
    }

    /// Every game with a profile for `core`, and one without, on every tier with and without the Vulkan renderer.
    fn every_start(system: &'static str, core: &'static str) -> Vec<(String, ResolvedProfile)> {
        let mut ids: Vec<(&str, RomIdentity)> = vec![("a game without a profile", RomIdentity::from_stem("Zzyzx"))];
        for p in PROFILES.iter().filter(|p| p.system == system && p.rules.iter().any(|r| r.core == core)) {
            let id = RomIdentity {
                crc_pair: p.crcs.first().map(|c| c.to_string()),
                disc_serial: p.serials.first().map(|c| c.to_string()),
                game_code: p.codes.first().map(|c| c.to_string()),
                game_code_base: p.codes.first().map(|c| c.chars().take(3).collect()),
                internal_name: p.internal_names.first().map(|c| c.to_string()),
                file_stem: p.titles.first().map(|c| c.to_string()).unwrap_or_default(),
                alt_stem: None,
            };
            ids.push((p.id, id));
        }
        assert!(ids.len() > 1, "{system}/{core} has profiles");
        let mut out = Vec::new();
        for (name, id) in &ids {
            for tier in DeviceTier::ALL {
                for vulkan_parallel_rdp in [false, true] {
                    let r = resolve(system, core, id, tier, Capabilities { vulkan_parallel_rdp });
                    assert_eq!(r.profile.map(|p| p.id), PROFILES.iter().find(|p| p.id == *name).map(|p| p.id), "{name} is found");
                    out.push((format!("{name} on {tier:?} (vulkan {vulkan_parallel_rdp})"), r));
                }
            }
        }
        out
    }

    /// The options a start gives the core, over what RetroArch's files say (`underlay`).
    fn started(core: &str, r: &ResolvedProfile, underlay: &[(&str, &str)], defs: Vec<crate::core_options::OptionDef>) -> crate::core_options::OptionSet {
        let layers = crate::core_options::OptionLayers {
            underlay: underlay.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            recommended: r.tier_owned_pairs(),
            game_profile: r.game_owned_pairs(),
            saved: Vec::new(),
        };
        let mut set = crate::core_options::OptionSet::with_layers(crate::core_options::curation(core), &layers);
        set.declare(vec![], defs);
        set
    }

    /// The N64 core's options that decide how large it draws; `fb` is this build's default for framebuffer emulation (the
    /// core has builds with either).
    fn n64_picture_options(fb: &str) -> Vec<crate::core_options::OptionDef> {
        vec![
            option("mupen64plus-rdp-plugin", &["angrylion", "parallel", "gliden64"], "gliden64"),
            option("mupen64plus-43screensize", &["320x240", "640x480", "960x720"], "640x480"),
            option("mupen64plus-EnableNativeResFactor", &["0", "1", "2", "3", "4"], "0"),
            option("mupen64plus-EnableFBEmulation", &["False", "True"], fb),
        ]
    }

    /// The size GLideN64 draws a 4:3 game at, None with another renderer. It takes the native resolution factor only with
    /// framebuffer emulation on; without it the picture is as large as `43screensize`, 640x480 unless something says otherwise.
    fn n64_drawn(set: &crate::core_options::OptionSet) -> Option<String> {
        if set.get("mupen64plus-rdp-plugin") != Some("gliden64") {
            return None;
        }
        let factor: u32 = set.get("mupen64plus-EnableNativeResFactor").unwrap().parse().unwrap();
        Some(if set.get("mupen64plus-EnableFBEmulation") == Some("True") && factor > 0 {
            format!("{}x{}", 320 * factor, 240 * factor)
        } else {
            set.get("mupen64plus-43screensize").unwrap().to_string()
        })
    }

    /// What can stand beneath the profiles: (what RetroArch's file says of framebuffer emulation, the core's own default).
    const N64_BENEATH: [(Option<&str>, &str); 6] =
        [(None, "True"), (None, "False"), (Some("True"), "True"), (Some("True"), "False"), (Some("False"), "True"), (Some("False"), "False")];

    fn n64_underlay(fb: Option<&'static str>) -> Vec<(&'static str, &'static str)> {
        fb.map(|v| ("mupen64plus-EnableFBEmulation", v)).into_iter().collect()
    }

    /// F-Zero X ran at 14 fps at 640x480 on an H700, 52 at 320x240. Low draws every game, listed or not, at the console's own
    /// size, also over a RetroArch file or a core build that has framebuffer emulation off.
    #[test]
    fn every_low_tier_n64_game_draws_at_the_consoles_own_resolution() {
        let mut wrong = Vec::new();
        for (what, r) in every_start("n64", "mupen64plus_next").iter().filter(|(_, r)| r.tier == DeviceTier::Low) {
            for (retroarch, core) in N64_BENEATH {
                let set = started("mupen64plus_next", r, &n64_underlay(retroarch), n64_picture_options(core));
                if let Some(drawn) = n64_drawn(&set).filter(|d| d != "320x240") {
                    wrong.push(format!("{what}, RetroArch {retroarch:?}, core {core}: {drawn}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{} starts are not at 320x240:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// The Resolution row sets only the factor, so on every handheld that has the row it must count: its default and each
    /// choice, over a RetroArch file or a core build that has framebuffer emulation off.
    #[test]
    fn the_n64_resolution_row_decides_the_picture_over_retroarchs_file() {
        use crate::core_options::{curation, OptionLayers, OptionSet};
        use crate::render_scale::{for_start, range, Class};
        let mut rows = 0;
        for class in [Class::Sm8250, Class::Sm8550, Class::T820, Class::T618] {
            let Some(offered) = range(class, "n64") else { continue };
            rows += 1;
            let tier = crate::device_tier::from_class(class);
            for (what, r) in every_start("n64", "mupen64plus_next").iter().filter(|(_, r)| r.tier == tier) {
                for (retroarch, core) in N64_BENEATH {
                    for chosen in std::iter::once(None).chain((1..=offered.max).map(Some)) {
                        let value = chosen.map(|f| f.to_string());
                        let start = for_start(Some(offered), "mupen64plus_next", value.as_deref()).unwrap();
                        // As pocket-core lays them (`bin/pocket_core.rs`): a choice before everything, the default over the tier's.
                        let (mut recommended, mut saved) = (r.tier_owned_pairs(), Vec::new());
                        if start.first {
                            start.place(&mut saved);
                        } else {
                            start.place_recommended(&mut recommended);
                        }
                        let layers = OptionLayers {
                            underlay: n64_underlay(retroarch).iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                            recommended,
                            game_profile: r.game_owned_pairs(),
                            saved: saved.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                        };
                        let mut set = OptionSet::with_layers(curation("mupen64plus_next"), &layers);
                        set.declare(vec![], n64_picture_options(core));
                        let factor = u32::from(chosen.unwrap_or(offered.default));
                        if let Some(drawn) = n64_drawn(&set) {
                            assert_eq!(drawn, format!("{}x{}", 320 * factor, 240 * factor), "{class:?}, {what}, row {chosen:?}, RetroArch {retroarch:?}, core {core}");
                        }
                    }
                }
            }
        }
        assert!(rows > 0, "a handheld has the row");
    }

    /// The player's own framebuffer emulation and size on the Emulator page still come first.
    #[test]
    fn a_players_own_n64_picture_options_beat_the_low_tier() {
        let r = resolve("n64", "mupen64plus_next", &RomIdentity::from_stem("F-Zero X (USA)"), DeviceTier::Low, Capabilities::default());
        assert_eq!(r.profile.map(|p| p.id), Some("f-zero-x"));
        let layers = crate::core_options::OptionLayers {
            underlay: vec![("mupen64plus-EnableFBEmulation".into(), "True".into())],
            recommended: r.tier_owned_pairs(),
            game_profile: r.game_owned_pairs(),
            saved: vec![("mupen64plus-EnableFBEmulation".into(), "False".into()), ("mupen64plus-43screensize".into(), "960x720".into())],
        };
        let mut set = crate::core_options::OptionSet::with_layers(crate::core_options::curation("mupen64plus_next"), &layers);
        set.declare(vec![], n64_picture_options("True"));
        assert_eq!(set.get("mupen64plus-EnableFBEmulation"), Some("False"));
        assert_eq!(n64_drawn(&set).as_deref(), Some("960x720"));
    }

    /// What changes the pace of a PSP game: the option, the value that leaves it alone and another one. The kind of frameskip
    /// has two spellings, one the core's and one RetroArch files use.
    const PSP_PACE: [(&str, &str, &str); 5] = [
        ("ppsspp_frameskip", "disabled", "1"),
        ("ppsspp_auto_frameskip", "disabled", "enabled"),
        ("ppsspp_frameskiptype", "Number of frames", "Percent of FPS"),
        ("ppsspp_frameskip_type", "Number of frames", "Percent of FPS"),
        ("ppsspp_frame_duplication", "enabled", "disabled"),
    ];

    /// Frameskip makes 30 fps PSP games run too fast in the libretro core and halved the Brick's visible frame rate
    /// (`core_options::host_paced`): no tier default and no game profile turns it on, and neither does RetroArch's own file
    /// (ROCKNIX's RK3566 one does), under either spelling of the option. Only the player's own choice counts.
    #[test]
    fn no_psp_game_starts_with_frameskip() {
        use crate::core_options::{android_curation, curation, filter_retroarch, OptionLayers, OptionSet};
        let declared = || PSP_PACE.iter().map(|(key, neutral, other)| option(key, &[neutral, other], neutral)).collect::<Vec<_>>();
        let others: Vec<(String, String)> = PSP_PACE.iter().map(|(key, _, other)| (key.to_string(), other.to_string())).collect();
        assert_eq!(filter_retroarch("ppsspp", others.clone()), [], "nothing of RetroArch's");
        for (what, r) in every_start("psp", "ppsspp") {
            let start = |android: bool, saved: Vec<(String, String)>| {
                let layers = if android {
                    OptionLayers::for_android("ppsspp", r.tier_owned_pairs(), r.game_owned_pairs(), saved)
                } else {
                    OptionLayers { underlay: filter_retroarch("ppsspp", others.clone()), recommended: r.tier_owned_pairs(), game_profile: r.game_owned_pairs(), saved }
                };
                let mut set = OptionSet::with_layers(if android { android_curation("ppsspp") } else { curation("ppsspp") }, &layers);
                set.declare(vec![], declared());
                set
            };
            for android in [false, true] {
                let (set, own) = (start(android, Vec::new()), start(android, others.clone()));
                for (key, neutral, other) in PSP_PACE {
                    assert_eq!(set.get(key), Some(neutral), "{what}, Android {android}: {key}");
                    assert_eq!(own.get(key), Some(other), "{what}, Android {android}: the player's own {key}");
                }
            }
            for (key, value) in &r.options {
                if let Some((_, neutral, _)) = PSP_PACE.iter().find(|(k, ..)| k == key) {
                    assert_eq!(value, neutral, "{what}: {key}");
                }
            }
        }
    }

    /// The options of the Flycast both Android and the TrimUI card pin (c3763d8, shell/libretro/libretro_core_options.h) that
    /// a tier or profile sets: it names every one `reicast_*`.
    fn pinned_flycast() -> Vec<crate::core_options::OptionDef> {
        vec![
            option("reicast_internal_resolution", &["320x240", "640x480", "1280x960", "1920x1440"], "640x480"),
            option("reicast_cable_type", &["VGA", "TV (RGB)", "TV (Composite)"], "TV (Composite)"),
            option("reicast_alpha_sorting", &["per-strip (fast, least accurate)", "per-triangle (normal)"], "per-triangle (normal)"),
            option("reicast_mipmapping", &["disabled", "enabled"], "enabled"),
            option("reicast_anisotropic_filtering", &["off", "2", "4", "8", "16"], "4"),
            option("reicast_enable_dsp", &["disabled", "enabled"], "enabled"),
            option("reicast_threaded_rendering", &["disabled", "enabled"], "enabled"),
            option("reicast_auto_skip_frame", &["disabled", "some", "more"], "disabled"),
            option("reicast_delay_frame_swapping", &["disabled", "enabled"], "enabled"),
        ]
    }

    /// Everything a Dreamcast tier or profile asks for reaches the core of Android's player.
    #[test]
    fn every_dreamcast_choice_reaches_androids_flycast() {
        use crate::core_options::{android_curation, OptionLayers, OptionSet};
        for (what, r) in every_start("dreamcast", "flycast") {
            let layers = OptionLayers::for_android("flycast", r.tier_owned_pairs(), r.game_owned_pairs(), Vec::new());
            let mut set = OptionSet::with_layers(android_curation("flycast"), &layers);
            set.declare(vec![], pinned_flycast());
            for (key, value) in &r.options {
                let name = key.replacen("flycast_", "reicast_", 1);
                assert_eq!(set.get(&name), Some(*value), "{what}: {name}");
            }
        }
        // The player's own choice and a resolution this handheld was measured for still come first.
        let sonic = resolve("dreamcast", "flycast", &RomIdentity::from_stem("Sonic Adventure 2 (USA)"), DeviceTier::Low, Capabilities::default());
        let mut recommended = sonic.tier_owned_pairs();
        recommended.push(("reicast_internal_resolution".into(), "1280x960".into()));
        let saved = vec![("reicast_auto_skip_frame".to_string(), "disabled".to_string())];
        let mut set = OptionSet::with_layers(android_curation("flycast"), &OptionLayers::for_android("flycast", recommended, sonic.game_owned_pairs(), saved));
        set.declare(vec![], pinned_flycast());
        assert_eq!(set.get("reicast_internal_resolution"), Some("1280x960"));
        assert_eq!(set.get("reicast_auto_skip_frame"), Some("disabled"));
        assert_eq!(set.get("reicast_alpha_sorting"), Some("per-strip (fast, least accurate)"));
    }

    /// dArkOS's Flycast crashes saving a state while it renders on a thread of its own; deploy/darkos/start.sh turns that off
    /// in the RetroArch file, beneath the profiles. They must not turn it back on there.
    #[test]
    fn no_profile_undoes_darkos_flycast_crash_workaround() {
        for (what, r) in every_start("dreamcast", "flycast") {
            let set = started("flycast", &r, &[("reicast_threaded_rendering", "disabled")], pinned_flycast());
            assert_eq!(set.get("reicast_threaded_rendering"), Some("disabled"), "{what}");
        }
    }

    #[test]
    fn android_and_linux_resolve_identical_libretro_profiles() {
        let caps = Capabilities::default();
        // Simulated staged Android content URI (temp content filename + real display ROM name) vs Linux direct path.
        let dir = tempfile::tempdir().expect("tempdir");
        let linux_rom = PathBuf::from("/storage/roms/dreamcast/Bangai-O (USA).chd");
        let android_staged = PathBuf::from("/data/user/0/app/cache/content_9f8a.chd");
        let linux_id = RomIdentity::from_path("dreamcast", &linux_rom, Some(dir.path()));
        let android_id = RomIdentity::from_rom_and_name("dreamcast", &android_staged, &linux_rom, Some(dir.path()));

        for tier in DeviceTier::ALL {
            let l = resolve("dreamcast", "flycast", &linux_id, tier, caps);
            let a = resolve("dreamcast", "flycast", &android_id, tier, caps);
            assert_eq!(l.profile.map(|p| p.id), Some("bangai-o"));
            assert_eq!(l.options, a.options, "Android and Linux must resolve identical libretro options for tier {tier:?}");
        }
    }

    #[test]
    fn cached_disc_serial_matches_psp_dreamcast_and_ps2_profiles_without_opening_image() {
        let dir = tempfile::tempdir().expect("tempdir");
        let identify = dir.path().join("identify");
        std::fs::create_dir_all(&identify).unwrap();
        let rom = PathBuf::from("/roms/psp/opaque_dump_04.chd");
        std::fs::write(
            identify.join("discs.tsv"),
            format!("psp\t12345\t1700000000\tUCUS-98653\t{}\n", rom.display()),
        )
        .unwrap();

        let id = RomIdentity::from_path("psp", &rom, Some(dir.path()));
        assert_eq!(id.disc_serial.as_deref(), Some("UCUS98653"));
        let res = resolve("psp", "ppsspp", &id, DeviceTier::Low, Capabilities::default());
        assert_eq!(res.profile.map(|p| p.id), Some("god-of-war-chains-of-olympus"));
        assert_eq!(res.match_kind, Some(MatchKind::Serial));
    }
}
