//! Non-destructive `fill_only` per-game performance profile applicator for standalone ARMSX2 (PlayStation 2).
//!
//! Reads the declarative `assets/data/game-profiles/ps2.toml` rules via [`crate::game_profiles::resolve`] and applies
//! recommended keys into `/storage/.config/ARMSX2/gamesettings/<SERIAL>_<CRC>.ini` **only when absent**.
//!
//! Invariants:
//! - A key that already exists in a per-game INI and is not in our ledger is a player setting and is never overwritten.
//! - A key we wrote earlier is recorded in `<data>/standalone-profiles.applied`. If the player later changes or removes
//!   it in ARMSX2's menu, the ledger keeps that entry and we never overwrite the player's choice on future launches.
//! - Calling [`reset_to_recommended_in`] explicitly clears player overrides for this profile's keys and restores the
//!   profile's recommended values cleanly.
//! - On Android (`device::android_profile()`), standalone emulator sandboxes are private to external apps, so every
//!   entry point is a clean no-op and [`resolve_for_armsx2`] never claims an active profile.

use std::path::{Path, PathBuf};

use crate::device_tier::DeviceTier;
use crate::emu_settings::{ini_get, ini_set};
use crate::game_profiles::{self, Capabilities, GameProfile, ResolvedProfile, RomIdentity};
use crate::standalone::Emu;

/// Default ARMSX2 per-game INI folder on Linux handhelds.
pub const ARMSX2_GAMESETTINGS: &str = "/storage/.config/ARMSX2/gamesettings";
/// Ledger of keys written by `standalone_profiles`, stored in `<data>/standalone-profiles.applied`.
const LEDGER: &str = "standalone-profiles.applied";
const MISSING_KEY: &str = "-";
const MISSING_FILE: &str = "--";

/// Outcome of one `before_start_in` call, returned for logging and tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub profile_id: &'static str,
    pub files_touched: Vec<PathBuf>,
    pub keys_written: usize,
    pub keys_preserved: usize,
}

/// Splits an `"Section::Key"` standalone option key into `("Section", "Key")`.
pub fn split_ini_key(option_key: &str) -> Option<(&str, &str)> {
    option_key.split_once("::").filter(|(s, k)| !s.is_empty() && !k.is_empty())
}

/// Resolves the PS2 ARMSX2 profile for `rom` at `tier`. Returns `None` if no profile rule applies.
pub fn resolve_for_armsx2(data: &Path, rom: &Path, tier: DeviceTier) -> Option<ResolvedProfile> {
    let id = RomIdentity::from_path("ps2", rom, Some(data));
    let resolved = game_profiles::resolve("ps2", "armsx2", &id, tier, Capabilities::here());
    if resolved.profile.is_some() && !resolved.game_options.is_empty() {
        Some(resolved)
    } else {
        None
    }
}

/// Resolves the PS2 ARMSX2 profile on the current platform; returns `None` on Android where external apps live in
/// private sandboxes that pocket-ui cannot configure.
pub fn active_profile(data: &Path, system: &str, emu: Option<Emu>, rom: &Path) -> Option<ResolvedProfile> {
    if crate::device::android_profile() || !system.eq_ignore_ascii_case("ps2") || emu != Some(Emu::Armsx2) {
        return None;
    }
    let resolved = resolve_for_armsx2(data, rom, crate::device_tier::here())?;
    if !allowed_by_rg556_switches(data, resolved.profile?) {
        return None;
    }
    Some(resolved)
}

/// Respects an explicit `ps2_game_fixes = off` switch in `<data>/rg556-tuning` for Shadow of the Colossus on RG556.
fn allowed_by_rg556_switches(data: &Path, profile: &GameProfile) -> bool {
    if profile.id == "shadow-of-the-colossus" && crate::rg556_tuning::here() {
        return crate::rg556_tuning::switches(data).on(crate::rg556_tuning::Lever::Ps2GameFixes);
    }
    true
}

/// Applies recommended PS2 ARMSX2 per-game INI defaults before launch on Linux handhelds.
/// No-op on Android or for other emulators/systems.
pub fn before_start(data: &Path, system: &str, emu: Option<Emu>, rom: &Path) {
    if crate::device::android_profile() {
        return;
    }
    let tier = crate::device_tier::here();
    if let Some(applied) = before_start_in(Path::new(ARMSX2_GAMESETTINGS), data, system, emu, rom, tier) {
        println!(
            "standalone_profiles: {} ({} written, {} preserved)",
            applied.profile_id, applied.keys_written, applied.keys_preserved
        );
    }
}

/// Testable core of [`before_start`]: resolves `ps2` / `armsx2` for `tier` and applies missing keys into
/// `gamesettings_dir` using the ledger under `data`.
pub fn before_start_in(
    gamesettings_dir: &Path,
    data: &Path,
    system: &str,
    emu: Option<Emu>,
    rom: &Path,
    tier: DeviceTier,
) -> Option<Applied> {
    if !system.eq_ignore_ascii_case("ps2") || emu != Some(Emu::Armsx2) {
        return None;
    }
    let id = RomIdentity::from_path("ps2", rom, Some(data));
    let resolved = game_profiles::resolve("ps2", "armsx2", &id, tier, Capabilities::here());
    let profile = resolved.profile?;
    if resolved.game_options.is_empty() || !allowed_by_rg556_switches(data, profile) {
        return None;
    }

    let targets = target_ini_files(gamesettings_dir, profile, &id);
    if targets.is_empty() {
        return None;
    }

    let mut ledger = Ledger::load(data);
    let mut applied = Applied {
        profile_id: profile.id,
        files_touched: Vec::new(),
        keys_written: 0,
        keys_preserved: 0,
    };

    for file in targets {
        let mut text = std::fs::read_to_string(&file).ok();
        let file_existed_before = text.is_some();
        let mut file_dirty = false;
        let file_str = file.to_string_lossy().into_owned();

        for &(opt_key, value) in &resolved.game_options {
            let Some((section, key)) = split_ini_key(opt_key) else { continue };
            // Invariant 1: once recorded in the ledger, never overwrite (if the player changed or deleted it later,
            // their choice wins permanently until they choose "Reset to recommended").
            if ledger.find(&file_str, section, key).is_some() {
                applied.keys_preserved += 1;
                continue;
            }
            let current = text.as_deref().and_then(|t| ini_get(t, section, key));
            // Invariant 2 (`fill_only`): never overwrite an existing user key in the INI.
            if current.is_some() {
                applied.keys_preserved += 1;
                continue;
            }
            let before = if file_existed_before { MISSING_KEY } else { MISSING_FILE };
            let next = ini_set(text.as_deref().unwrap_or_default(), section, key, Some(value));
            text = Some(next);
            file_dirty = true;
            applied.keys_written += 1;
            ledger.record(profile.id, &file_str, section, key, value, before);
        }

        if file_dirty {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Some(new_text) = text.as_deref() {
                if crate::fsutil::write_atomic(&file, new_text.as_bytes()).is_ok() {
                    applied.files_touched.push(file);
                }
            }
        }
    }

    ledger.save(data);
    Some(applied)
}

/// Returns `true` when any target INI file for this PS2 game contains a user value that differs from the matched
/// profile's recommended setting (either pre-existing or edited after our initial fill).
pub fn has_custom_overrides(data: &Path, rom: &Path) -> bool {
    if crate::device::android_profile() {
        return false;
    }
    has_custom_overrides_in(Path::new(ARMSX2_GAMESETTINGS), data, rom, crate::device_tier::here())
}

/// Testable core of [`has_custom_overrides`].
pub fn has_custom_overrides_in(gamesettings_dir: &Path, data: &Path, rom: &Path, tier: DeviceTier) -> bool {
    let id = RomIdentity::from_path("ps2", rom, Some(data));
    let resolved = game_profiles::resolve("ps2", "armsx2", &id, tier, Capabilities::here());
    let Some(profile) = resolved.profile else { return false };
    if resolved.game_options.is_empty() {
        return false;
    }
    let targets = target_ini_files(gamesettings_dir, profile, &id);
    let ledger = Ledger::load(data);
    for file in targets {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let file_str = file.to_string_lossy();
        for &(opt_key, rec_val) in &resolved.game_options {
            let Some((section, key)) = split_ini_key(opt_key) else { continue };
            let cur = ini_get(&text, section, key);
            // User set a different value than recommended, or deleted a key we previously wrote.
            if cur.as_deref().is_some_and(|v| v != rec_val) {
                return true;
            }
            if cur.is_none() && ledger.find(&file_str, section, key).is_some() {
                return true;
            }
        }
    }
    false
}

/// Explicitly clears player overrides for the matched PS2 ARMSX2 profile's keys and re-applies the recommended values.
/// Unrelated keys in the same INI file (for example `upscale_multiplier` or user graphics tweaks) are preserved!
pub fn reset_to_recommended(data: &Path, rom: &Path) -> bool {
    if crate::device::android_profile() {
        return false;
    }
    reset_to_recommended_in(Path::new(ARMSX2_GAMESETTINGS), data, rom, crate::device_tier::here())
}

/// Testable core of [`reset_to_recommended`].
pub fn reset_to_recommended_in(gamesettings_dir: &Path, data: &Path, rom: &Path, tier: DeviceTier) -> bool {
    let id = RomIdentity::from_path("ps2", rom, Some(data));
    let resolved = game_profiles::resolve("ps2", "armsx2", &id, tier, Capabilities::here());
    let Some(profile) = resolved.profile else { return false };
    if resolved.game_options.is_empty() {
        return false;
    }
    let targets = target_ini_files(gamesettings_dir, profile, &id);
    if targets.is_empty() {
        return false;
    }

    let mut ledger = Ledger::load(data);
    let mut restored_any = false;
    for file in targets {
        let mut text = std::fs::read_to_string(&file).ok();
        let file_existed = text.is_some();
        let file_str = file.to_string_lossy().into_owned();
        let mut dirty = false;

        for &(opt_key, rec_val) in &resolved.game_options {
            let Some((section, key)) = split_ini_key(opt_key) else { continue };
            let cur = text.as_deref().and_then(|t| ini_get(t, section, key));
            if cur.as_deref() != Some(rec_val) {
                text = Some(ini_set(text.as_deref().unwrap_or_default(), section, key, Some(rec_val)));
                dirty = true;
            }
            ledger.remove(&file_str, section, key);
            let before = if file_existed { MISSING_KEY } else { MISSING_FILE };
            ledger.record(profile.id, &file_str, section, key, rec_val, before);
        }

        if dirty {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Some(new_text) = text.as_deref() {
                if crate::fsutil::write_atomic(&file, new_text.as_bytes()).is_ok() {
                    restored_any = true;
                }
            }
        }
    }
    ledger.save(data);
    restored_any
}

/// Determines which ARMSX2 `<SERIAL>_<CRC>.ini` file(s) in `gamesettings_dir` belong to `profile` and `id`.
fn target_ini_files(gamesettings_dir: &Path, profile: &GameProfile, id: &RomIdentity) -> Vec<PathBuf> {
    let serial = detected_serial(profile, id);
    let mut out = Vec::new();

    // 1. If the user or ARMSX2 already created a `<SERIAL>_*.ini` file for this disc serial, target it directly.
    if let Some(ser) = serial.as_deref() {
        let dashed = crate::disc_serial::api_serial("ps2", ser);
        let prefix = format!("{dashed}_");
        if let Ok(entries) = std::fs::read_dir(gamesettings_dir) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".ini") && n.to_ascii_uppercase().starts_with(&prefix))
                })
                .collect();
            found.sort();
            if !found.is_empty() {
                return found;
            }
        }
        // 2. Otherwise pick the matching curated `ini_file` for this serial.
        for &ini in profile.ini_files {
            if ini.to_ascii_uppercase().starts_with(&prefix) {
                out.push(gamesettings_dir.join(ini));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }

    // 3. Fallback when matched by title only (no serial in cache or filename): check existing files matching any of
    // the profile's known serials first; if none exist, write the curated `ini_files` list.
    if let Ok(entries) = std::fs::read_dir(gamesettings_dir) {
        let prefixes: Vec<String> = profile
            .serials
            .iter()
            .map(|s| format!("{}_", crate::disc_serial::api_serial("ps2", s)))
            .collect();
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        let up = n.to_ascii_uppercase();
                        up.ends_with(".INI") && prefixes.iter().any(|pref| up.starts_with(pref))
                    })
            })
            .collect();
        found.sort();
        if !found.is_empty() {
            return found;
        }
    }

    for &ini in profile.ini_files {
        out.push(gamesettings_dir.join(ini));
    }
    out
}

fn detected_serial(profile: &GameProfile, id: &RomIdentity) -> Option<String> {
    let norm = |s: &str| -> String {
        s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
    };
    if let Some(s) = id.disc_serial.as_deref() {
        let n = norm(s);
        if profile.serials.iter().any(|&ps| ps == n) {
            return Some(n);
        }
    }
    for stem in std::iter::once(id.file_stem.as_str()).chain(id.alt_stem.as_deref()) {
        let words: Vec<String> = stem
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_ascii_uppercase())
            .collect();
        for w in &words {
            if profile.serials.iter().any(|&ps| ps == w) {
                return Some(w.clone());
            }
        }
        for pair in words.windows(2) {
            let joined = format!("{}{}", pair[0], pair[1]);
            if profile.serials.iter().any(|&ps| ps == joined) {
                return Some(joined);
            }
        }
    }
    None
}

#[derive(Default, Debug)]
struct Ledger {
    rows: Vec<[String; 6]>,
    changed: bool,
}

impl Ledger {
    fn load(data: &Path) -> Self {
        let text = std::fs::read_to_string(data.join(LEDGER)).unwrap_or_default();
        let rows = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                (f.len() == 6).then(|| std::array::from_fn(|i| f[i].to_string()))
            })
            .collect();
        Self { rows, changed: false }
    }

    fn save(&self, data: &Path) {
        if !self.changed {
            return;
        }
        let path = data.join(LEDGER);
        if self.rows.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let text: String = self.rows.iter().map(|r| r.join("\t") + "\n").collect();
        if let Err(e) = crate::fsutil::write_atomic(&path, text.as_bytes()) {
            eprintln!("standalone_profiles: {}: {e}", path.display());
        }
    }

    fn find(&self, file: &str, section: &str, key: &str) -> Option<usize> {
        self.rows.iter().position(|r| r[1] == file && r[2] == section && r[3] == key)
    }

    fn record(&mut self, profile_id: &str, file: &str, section: &str, key: &str, ours: &str, before: &str) {
        if self.find(file, section, key).is_none() {
            self.rows.push([
                profile_id.to_string(),
                file.to_string(),
                section.to_string(),
                key.to_string(),
                ours.to_string(),
                before.to_string(),
            ]);
            self.changed = true;
        }
    }

    fn remove(&mut self, file: &str, section: &str, key: &str) {
        if let Some(i) = self.find(file, section, key) {
            self.rows.remove(i);
            self.changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (crate::testutil::TestDir, PathBuf, PathBuf) {
        let dir = crate::testutil::TestDir::new(name);
        let gs = dir.join("ARMSX2/gamesettings");
        let data = dir.join("pocket-ui");
        std::fs::create_dir_all(&gs).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        (dir, gs, data)
    }

    #[test]
    fn ssx3_sm8250_profile_sets_hw_download_mode_and_ee_cycle_rate_without_touching_user_ini() {
        let (_dir, gs, data) = setup("sp-ssx3-sm8250");
        let rom = Path::new("/storage/roms/ps2/SSX 3 (USA) [SLUS-20772].chd");

        // 1. Fresh launch on High tier (SM8250): writes HWDownloadMode=2 and EECycleRate=-1.
        let applied = before_start_in(&gs, &data, "ps2", Some(Emu::Armsx2), rom, DeviceTier::High)
            .expect("SSX 3 profile resolves on High tier");
        assert_eq!(applied.profile_id, "ssx-3");
        assert_eq!(applied.keys_written, 2);
        assert_eq!(applied.keys_preserved, 0);

        let ini_path = gs.join("SLUS-20772_D32955A6.ini");
        let text = std::fs::read_to_string(&ini_path).expect("INI created");
        assert_eq!(ini_get(&text, "EmuCore/GS", "HWDownloadMode").as_deref(), Some("2"));
        assert_eq!(ini_get(&text, "EmuCore/Speedhacks", "EECycleRate").as_deref(), Some("-1"));
        assert!(!has_custom_overrides_in(&gs, &data, rom, DeviceTier::High));

        // 2. Player edits HWDownloadMode=0 in ARMSX2's menu and adds their own upscale_multiplier=2.
        let user_edited = text.replace("HWDownloadMode = 2", "HWDownloadMode = 0")
            + "\n[EmuCore/GS]\nupscale_multiplier = 2\n";
        std::fs::write(&ini_path, &user_edited).unwrap();
        assert!(has_custom_overrides_in(&gs, &data, rom, DeviceTier::High));

        // 3. Next launch: player's edited value MUST NOT be overwritten!
        let again = before_start_in(&gs, &data, "ps2", Some(Emu::Armsx2), rom, DeviceTier::High).unwrap();
        assert_eq!(again.keys_written, 0);
        assert_eq!(again.keys_preserved, 2);
        let after = std::fs::read_to_string(&ini_path).unwrap();
        assert_eq!(after, user_edited, "user's later tweak must stay byte-for-byte untouched");

        // 4. Reset to recommended restores profile keys while keeping unrelated user tweaks (upscale_multiplier=2).
        assert!(reset_to_recommended_in(&gs, &data, rom, DeviceTier::High));
        let reset = std::fs::read_to_string(&ini_path).unwrap();
        assert_eq!(ini_get(&reset, "EmuCore/GS", "HWDownloadMode").as_deref(), Some("2"));
        assert_eq!(ini_get(&reset, "EmuCore/Speedhacks", "EECycleRate").as_deref(), Some("-1"));
        assert_eq!(ini_get(&reset, "EmuCore/GS", "upscale_multiplier").as_deref(), Some("2"));
        assert!(!has_custom_overrides_in(&gs, &data, rom, DeviceTier::High));
    }

    #[test]
    fn fill_only_never_overwrites_preexisting_user_key_while_filling_missing_keys() {
        let (_dir, gs, data) = setup("sp-preexisting");
        let rom = Path::new("/storage/roms/ps2/SSX 3 (USA) [SLUS-20772].chd");
        let ini_path = gs.join("SLUS-20772_D32955A6.ini");
        // User already created the INI with HWDownloadMode=0 before pocket-ui ever ran.
        let preexisting = "[EmuCore/GS]\nHWDownloadMode = 0\n";
        std::fs::write(&ini_path, preexisting).unwrap();

        let applied = before_start_in(&gs, &data, "ps2", Some(Emu::Armsx2), rom, DeviceTier::High).unwrap();
        assert_eq!(applied.keys_written, 1, "only the missing EECycleRate is filled");
        assert_eq!(applied.keys_preserved, 1, "pre-existing HWDownloadMode is preserved");

        let after = std::fs::read_to_string(&ini_path).unwrap();
        assert_eq!(ini_get(&after, "EmuCore/GS", "HWDownloadMode").as_deref(), Some("0"), "user key untouched");
        assert_eq!(ini_get(&after, "EmuCore/Speedhacks", "EECycleRate").as_deref(), Some("-1"), "missing key filled");
        assert!(has_custom_overrides_in(&gs, &data, rom, DeviceTier::High));
    }

    #[test]
    fn ultra_tier_leaves_ssx3_without_underclock_and_other_emulators_are_noop() {
        let (_dir, gs, data) = setup("sp-ultra");
        let rom = Path::new("/storage/roms/ps2/SSX 3 (USA) [SLUS-20772].chd");
        // Ultra tier (Steam Deck / SM8550+) needs no EE underclock rule.
        assert!(before_start_in(&gs, &data, "ps2", Some(Emu::Armsx2), rom, DeviceTier::Ultra).is_none());
        // Other emulators get nothing.
        assert!(before_start_in(&gs, &data, "gamecube", Some(Emu::Dolphin), rom, DeviceTier::High).is_none());
        assert!(std::fs::read_dir(&gs).unwrap().next().is_none());
    }

    #[test]
    fn disc_serial_cache_resolves_opaque_ps2_filename_into_matching_ini() {
        let (_dir, gs, data) = setup("sp-disc-cache");
        let rom = Path::new("/storage/roms/ps2/disc01.iso");
        let identify = data.join("identify");
        std::fs::create_dir_all(&identify).unwrap();
        std::fs::write(
            identify.join("discs.tsv"),
            format!("ps2\t1024\t1700000000\tSLUS20772\t{}\n", rom.display()),
        )
        .unwrap();

        let applied = before_start_in(&gs, &data, "ps2", Some(Emu::Armsx2), rom, DeviceTier::High)
            .expect("opaque filename matched via discs.tsv serial");
        assert_eq!(applied.profile_id, "ssx-3");
        assert!(gs.join("SLUS-20772_D32955A6.ini").is_file());
        assert!(!gs.join("SLES-51808_41B842F6.ini").exists(), "only USA INI written for SLUS20772");
    }
}
