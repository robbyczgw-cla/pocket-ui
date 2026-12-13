//! RetroAchievements for games on pocket-core, through the official rcheevos library (vendor/rcheevos, MIT; built by
//! build.rs, glued in src/rc_shim.c).
//!
//! - [`account`]: the user name and token in `<data>/retroachievements.json` (0600). Settings > RetroAchievements signs
//!   in once with the password ([`api::login`]); only the token is kept.
//! - [`session`]: pocket-core's rc_client for the running game. The game starts at once; signing in, hashing the ROM and
//!   loading the game's achievements happen on threads of their own, as do all network calls (curl, [`http`]). The game
//!   thread only calls `rc_client_do_frame` after each emulated frame, which reads the game's memory through the core's
//!   memory map (`libretro::Core::achievement_memory`).
//! - [`offline`]: what the last online session learnt (the game's achievements, the unlocks) is kept, so a game started
//!   without network still counts; unlocks the server hasn't confirmed are kept in `pending.json` and sent later.
//! - [`snapshot`]: the files pocket-ui reads: the running game's list for the pause menu, and a tally per game for the
//!   game card and the console page ([`lookup`] fills it in for a game not played yet).
//! - [`case_line`]: "34 of 60 achievements · 56%" on the case of a game whose save pocket-ui can't read, from its tally.
//! - [`mastery`]: a game with every achievement unlocked, handed to the Android launcher for the golden sticker.
//! - [`cards`]: the unlock cards and notes a game shows (the Android player paints them; Linux's HUD has its own line).
//! - [`chime`]: the unlock sound, mixed into the game's own sound when UI sounds are on.
//!
//! - [`rocknix`]: ROCKNIX's emulators (PS2, GameCube/Wii, PSP, RetroArch) get the same account through system.cfg,
//!   softcore only (docs/user/achievements.md "In PS2 games").
//! - [`hardcore`]: Hardcore, switched on Settings > RetroAchievements: no state loads, rewind, fast-forward or cheats,
//!   Continue starts from the in-game save; softcore otherwise (docs/user/achievements.md "Hardcore").

pub mod account;
pub mod api;
pub mod case_line;
pub mod cards;
pub mod chime;
pub mod consoles;
pub mod ffi;
// pocket-core's HUD side; Android's player has its own (android/player/src/player_achievements.rs).
#[cfg(not(target_os = "android"))]
pub mod game;
pub mod hardcore;
pub mod http;
pub mod lookup;
pub mod mastery;
pub mod offline;
// ROCKNIX's emulators (ARMSX2, Dolphin, PPSSPP, RetroArch) sign in with the same account through system.cfg.
#[cfg(not(target_os = "android"))]
pub mod rocknix;
pub mod session;
pub mod snapshot;

use std::ffi::{c_char, CString};
use std::path::{Path, PathBuf};

/// The directory under the data directory with everything achievements keep (tallies, the offline copy, badges).
pub fn dir(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("achievements")
}

/// The folder name of a RetroAchievements account: its user name in lower case (the server reads user names without
/// regard to case), or a hash of it when the name holds anything a folder name can't. Never `~none`, the folder of
/// what is kept while nobody is signed in.
pub fn account_key(username: &str) -> String {
    let lower = username.trim().to_lowercase();
    let plain = !lower.is_empty() && !lower.starts_with('.') && lower.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if plain {
        return lower;
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in lower.bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("u{hash:016x}")
}

/// Everything one account keeps for itself (tallies, lists with its unlocks, its offline sessions, its unlocks waiting
/// for the server): `<data>/achievements/users/<account_key>`. None: nobody is signed in.
pub fn user_dir(data_dir: &Path, username: Option<&str>) -> PathBuf {
    let key = username.map_or_else(|| "~none".to_string(), account_key);
    dir(data_dir).join("users").join(key)
}

/// Whether the files kept before every account had a folder of its own (`games/`, `sets/`, `progress/`, `pending.json`
/// and the unlocks in `offline/`) are `username`'s: they go to the first account that looks for them, once, and never to
/// another one after it.
pub fn owns_legacy(data_dir: &Path, username: &str) -> bool {
    let marker = dir(data_dir).join("users").join("legacy-owner");
    let key = account_key(username);
    match std::fs::read_to_string(&marker) {
        Ok(owner) => owner.trim() == key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let had_legacy = ["games", "sets", "progress", "offline", "pending.json"].iter().any(|n| dir(data_dir).join(n).exists());
            had_legacy && crate::fsutil::write_atomic(&marker, key.as_bytes()).is_ok()
        }
        Err(_) => false,
    }
}

/// A short, stable name for the file at `rom` (FNV-1a of its path): two games with one file name in two folders keep
/// two lists.
pub fn path_tag(rom: &Path) -> String {
    let mut hash: u32 = 0x811c9dc5;
    for b in rom.as_os_str().as_encoded_bytes() {
        hash = (hash ^ u32::from(*b)).wrapping_mul(0x01000193);
    }
    format!("{hash:08x}")
}

/// A game of a folder Android's handheld view reads through Android: the file on the shelf is a placeholder, not the
/// game's bytes, so nothing can be hashed from it.
pub fn is_placeholder(rom: &Path) -> bool {
    #[cfg(any(not(target_os = "android"), feature = "handheld"))]
    return crate::android_handheld::picked::is_placeholder(rom);
    #[cfg(not(any(not(target_os = "android"), feature = "handheld")))]
    {
        let _ = rom;
        false
    }
}

/// RetroAchievements' hash of the game in `rom` for `console` under explicit `patches` (empty = unpatched original).
pub fn hash_rom_with_patches(console: u32, rom: &Path, patches: &[PathBuf]) -> Option<String> {
    // A placeholder's bytes describe the document, not the game: their hash would name no game, or another one.
    if is_placeholder(rom) && !consoles::hashes_file_name(console) {
        return None;
    }
    let archive = crate::archive::archive_type(rom);
    // rcheevos reads a DOS game's zip itself, and no 7z.
    if archive == Some("7z") && consoles::hashes_zip(console) {
        return None;
    }
    let by_content = !consoles::hashes_file_name(console) && !consoles::hashes_zip(console);
    let unpack = archive.is_some() && by_content;
    // A patched game (`softpatch`) is hashed as it is played, as RetroArch hashes it: RetroAchievements knows some
    // translations and hacks by that hash, and the original's hash is never sent for a patched game. A patch that
    // doesn't apply gives no hash (the game doesn't start either).
    let patched = if by_content { crate::softpatch::patched_content_with(rom, patches) } else { None };
    let (name, data) = if let Some(p) = patched {
        p.ok()?
    } else if unpack {
        let (name, data) = crate::archive::extract_rom(rom, &[]).ok()?;
        (rom.parent().unwrap_or(Path::new("")).join(name), data)
    } else {
        (rom.to_path_buf(), Vec::new())
    };
    let path = CString::new(name.as_os_str().as_encoded_bytes()).ok()?;
    let mut out = [0u8; 33];
    let ok = unsafe {
        ffi::pocket_rc_hash(
            out.as_mut_ptr() as *mut c_char,
            console,
            path.as_ptr(),
            if data.is_empty() { std::ptr::null() } else { data.as_ptr() },
            data.len(),
        )
    };
    let hash = String::from_utf8_lossy(&out[..32]).into_owned();
    (ok != 0 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

/// RetroAchievements' hash of the game in `rom` for `console`: the file itself, or the ROM inside a zip or 7z (the
/// game `archive::extract_rom` picks; arcade and DOS zips are hashed as they are), patched when a patch is active.
/// None when it can't be read or hashed (a broken archive, a DOS 7z, a patch that doesn't apply).
pub fn hash_rom(console: u32, rom: &Path) -> Option<String> {
    let patches = crate::softpatch::find(rom);
    hash_rom_with_patches(console, rom, &patches)
}

#[cfg(test)]
mod hash_tests;

/// A CHD disc image: RetroAchievements can only identify it through a CHD reader the host provides, and pocket-ui has none.
pub fn is_chd(rom: &Path) -> bool {
    rom.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("chd"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn scratch(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("ra-hash-{name}"))
    }

    /// A zip with one stored file, as `archive` reads them.
    pub(super) fn zip_of(name: &str, data: &[u8]) -> Vec<u8> {
        let crc = {
            let mut c = 0xffff_ffffu32;
            for b in data {
                c ^= *b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
                }
            }
            !c
        };
        let mut z = Vec::new();
        let local = |z: &mut Vec<u8>| {
            z.extend_from_slice(&[0x50, 0x4b, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            z.extend_from_slice(&crc.to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&[0, 0]);
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(data);
        };
        local(&mut z);
        let cd = z.len() as u32;
        z.extend_from_slice(&[0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0; 12]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name.as_bytes());
        let cd_len = z.len() as u32 - cd;
        z.extend_from_slice(&[0x50, 0x4b, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_len.to_le_bytes());
        z.extend_from_slice(&cd.to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        z
    }

    #[test]
    fn roms_hash_like_retroarch_also_inside_a_zip() {
        let d = scratch("rom");
        // A Game Boy ROM is hashed whole: the MD5 of the file.
        let rom: Vec<u8> = (0..32768u32).map(|i| (i * 7 + 3) as u8).collect();
        std::fs::write(d.join("Game.gb"), &rom).unwrap();
        let gb = hash_rom(4, &d.join("Game.gb")).unwrap();
        assert_eq!(gb.len(), 32);
        std::fs::write(d.join("Game.zip"), zip_of("Game.gb", &rom)).unwrap();
        assert_eq!(hash_rom(4, &d.join("Game.zip")).as_deref(), Some(gb.as_str()), "the zip's ROM, not the zip");
        // An NES ROM's 16-byte iNES header is left out of the hash.
        let mut nes = b"NES\x1a\x02\x01\0\0\0\0\0\0\0\0\0\0".to_vec();
        nes.extend_from_slice(&rom);
        std::fs::write(d.join("Game.nes"), &nes).unwrap();
        std::fs::write(d.join("Bare.nes"), &rom).unwrap();
        assert_eq!(hash_rom(7, &d.join("Game.nes")), hash_rom(7, &d.join("Bare.nes")));
        assert_eq!(hash_rom(4, &d.join("missing.gb")), None);
        // A 7z: the ROM inside, as a zip (red before 7z support: None).
        let seven = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z/lzma.7z")).unwrap();
        std::fs::write(d.join("Game.7z"), seven).unwrap();
        let demo: Vec<u8> = (0..4096u32).map(|i| ((i * 31 + i / 7) & 255) as u8).collect();
        std::fs::write(d.join("Demo.zip"), zip_of("Demo.gba", &demo)).unwrap();
        assert!(hash_rom(4, &d.join("Game.7z")).is_some());
        assert_eq!(hash_rom(4, &d.join("Game.7z")), hash_rom(4, &d.join("Demo.zip")), "the 7z's ROM, as the zip's");
        assert_eq!(hash_rom(26, &d.join("Game.7z")), None, "a DOS 7z: rcheevos reads only zips");
    }

    /// A patched game (`softpatch`) is hashed as it is played, as RetroArch hashes it; never as the original.
    #[test]
    fn a_patched_game_hashes_as_patched_and_a_refused_patch_gives_none() {
        let d = scratch("patched");
        let rom: Vec<u8> = (0..32768u32).map(|i| (i * 7 + 3) as u8).collect();
        std::fs::write(d.join("Game.gb"), &rom).unwrap();
        let original = hash_rom(4, &d.join("Game.gb")).unwrap();
        // "HACK" at 0x100 by IPS; the same bytes in a file of their own hash the same.
        std::fs::write(d.join("Game.ips"), b"PATCH\x00\x01\x00\x00\x04HACKEOF").unwrap();
        let mut patched = rom.clone();
        patched[0x100..0x104].copy_from_slice(b"HACK");
        std::fs::write(d.join("Prepatched.gb"), &patched).unwrap();
        let hash = hash_rom(4, &d.join("Game.gb")).unwrap();
        assert_ne!(hash, original);
        assert_eq!(Some(hash.clone()), hash_rom(4, &d.join("Prepatched.gb")));
        std::fs::write(d.join("Game.zip"), zip_of("Game.gb", &rom)).unwrap();
        assert_eq!(hash_rom(4, &d.join("Game.zip")), Some(hash), "a zipped game with the zip's patch");
        // A patch that doesn't apply: no hash at all (the game doesn't start either).
        std::fs::write(d.join("Game.ips"), b"PATCH\x00\x01").unwrap();
        assert_eq!(hash_rom(4, &d.join("Game.gb")), None);
    }
}
