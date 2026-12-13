//! One meaning of "ever played": recorded use, any save/state belonging to the game, or known save progress.
//! File names are indexed on a worker, once per folder, never from a paint call. No time or date is invented.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct Evidence {
    pub recorded: bool,
    pub files: bool,
    pub progress: bool,
}

impl Evidence {
    pub fn ever_played(self) -> bool { self.recorded || self.files || self.progress }

    /// No measured time here; a save or other evidence still means this is not a fresh game.
    pub fn untimed(self) -> &'static str {
        if self.ever_played() { "Not here yet" } else { "Not played yet" }
    }
}

/// A scan's directory listings. A 5,000-game system lists and indexes each shared folder once, and
/// Android's per-game `<player>/saves/<key>` and `<player>/states/<key>` folders index their parent
/// directory once so unplayed games issue zero per-ROM `read_dir` syscalls.
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
#[derive(Default)]
pub struct Files {
    dirs: HashMap<PathBuf, Folder>,
    /// Parent directory name index (`<player>/saves`, `<player>/states`) so missing per-game folders skip `read_dir`.
    children: HashMap<PathBuf, HashSet<OsString>>,
    /// Number of `std::fs::read_dir` syscalls issued by this scan (for tests and diagnostics).
    read_dirs: usize,
}

#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
#[derive(Default)]
struct Folder {
    any: bool,
    directories: Vec<PathBuf>,
    saves: HashSet<String>,
    states: HashSet<String>,
}

/// Extracts `(states_root, key_name)` when `state_dir` is an Android game-private directory
/// (`<player>/states/<key>` or `<player>/states/<key>/.cores/<core>`).
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
fn private_states_key(state_dir: &Path) -> Option<(&Path, &OsStr)> {
    let parent = state_dir.parent()?;
    if parent.file_name() == Some(OsStr::new("states")) {
        return Some((parent, state_dir.file_name()?));
    }
    if parent.file_name() == Some(OsStr::new(".cores")) {
        let key_dir = parent.parent()?;
        let states_root = key_dir.parent()?;
        if states_root.file_name() == Some(OsStr::new("states")) {
            return Some((states_root, key_dir.file_name()?));
        }
    }
    None
}

#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
impl Files {
    /// Number of `std::fs::read_dir` calls made so far by this index.
    pub fn read_dir_calls(&self) -> usize {
        self.read_dirs
    }

    fn has_child_entry(&mut self, parent: &Path, name: &OsStr) -> bool {
        if !self.children.contains_key(parent) {
            self.read_dirs += 1;
            let entries: HashSet<OsString> = std::fs::read_dir(parent)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name())
                .collect();
            self.children.insert(parent.to_path_buf(), entries);
        }
        self.children.get(parent).is_some_and(|set| set.contains(name))
    }

    fn folder(&mut self, dir: &Path) -> &Folder {
        if !self.dirs.contains_key(dir) {
            self.read_dirs += 1;
            let mut out = Folder::default();
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_dir() { out.directories.push(path); continue; }
                if !kind.is_file() && !kind.is_symlink() { continue; }
                out.any = true;
                if path.extension().and_then(|s| s.to_str()).is_some_and(|e| crate::game_files::SAVE_EXTS.iter().any(|ext| e.eq_ignore_ascii_case(ext))) {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) { out.saves.insert(stem.to_lowercase()); }
                }
                if let Some(name) = path.file_name().and_then(|s| s.to_str()).filter(|n| !n.ends_with(".png")) {
                    if let Some(base) = crate::timeline::base_of(name) { out.states.insert(base.to_string()); }
                    for (at, _) in name.match_indices('.') {
                        let base = &name[..at];
                        let kept = name[at..].strip_prefix(".pstate.auto.z.kept").or_else(|| name[at..].strip_prefix(".pstate.auto.kept"));
                        if crate::game_files::is_state_of(name, base) || kept.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                            out.states.insert(base.to_string());
                        }
                    }
                }
            }
            self.dirs.insert(dir.to_path_buf(), out);
        }
        self.dirs.get(dir).expect("inserted above")
    }

    fn any_private_file(&mut self, dir: &Path) -> bool {
        let folder = self.folder(dir);
        if folder.any { return true; }
        let children = folder.directories.clone();
        children.iter().any(|child| self.any_private_file(child))
    }

    /// Explicit base permits the Android resolver's game-private directory as well as Linux's shared folder.
    pub fn of(&mut self, system: &str, rom: &Path, base: &Path) -> bool {
        let (Some(stem), Some(file)) = (rom.file_stem().and_then(|s| s.to_str()), rom.file_name().and_then(|s| s.to_str())) else { return false };
        let state_dir = base.parent().unwrap_or(Path::new(""));
        let private = private_states_key(state_dir).map(|(root, key)| (root.to_path_buf(), key.to_os_string()));
        if let Some((ref states_root, ref key_name)) = private {
            if let Some(player) = states_root.parent() {
                let saves_root = player.join("saves");
                // Index `<player>/saves` once: skip `read_dir` on non-existent per-game folders.
                if self.has_child_entry(&saves_root, key_name)
                    && self.any_private_file(&saves_root.join(key_name))
                {
                    return true;
                }
            }
        }
        let mut saves = vec![crate::showcase::save_dir(system, rom)];
        if let Some(dir) = rom.parent() { saves.push(dir.to_path_buf()); }
        if saves.into_iter().any(|dir| self.folder(&dir).saves.contains(&stem.to_lowercase())) { return true; }
        let check_state_dir = match &private {
            // Index `<player>/states` once: skip `read_dir` on `<player>/states/<key>` and nested `.cores/<core>` when absent.
            Some((states_root, key_name)) => self.has_child_entry(states_root, key_name),
            None => true,
        };
        if check_state_dir {
            let folder = self.folder(state_dir);
            if folder.states.contains(stem) || folder.states.contains(file) {
                return true;
            }
        }
        if let Some(dir) = rom.parent() {
            let folder = self.folder(dir);
            if folder.states.contains(stem) || folder.states.contains(file) {
                return true;
            }
        }
        false
    }
}

#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn scan(systems: &[crate::library::System]) -> HashSet<PathBuf> {
    let mut files = Files::default();
    // Each game as its folder's system (`region_pairs`: a game in `genesis/` keeps its states there).
    systems.iter().flat_map(|s| s.games.iter().map(move |g| (s.own_id(&g.path), &g.path)))
        .filter_map(|(system, rom)| {
            let base = crate::slots::base_at(system, rom);
            (files.of(system, rom, &base) || (system == "nds" && files.of(system, rom, &crate::ds::state_base(&base, "dsperate")))
                || (system == "psx" && files.of(system, rom, &crate::frozen_phone::swanstation_state_base(&base, crate::frozen_phone::SWANSTATION_CORE)))
                || (crate::armgba::is_system(system) && files.of(system, rom, &crate::armgba::state_base(&base, crate::armgba::CORE)))).then(|| rom.clone())
        }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_states_clocks_and_memory_cards_are_play_evidence_without_recents() {
        for name in ["Game.srm", "Game.SAV", "Game.eep", "Game.rtc", "Game.mcr", "Game.mcd", "Game.state", "Game.state3", "Game.pstate7", "Game.pstate.earlier2", "Game.pstate.started1", "Game.pstate.auto.z.kept123", "Game.pstate.auto.z.taken", "Game.sfc.s01"] {
            let d = crate::testutil::TestDir::new("play-evidence");
            let rom = d.join("Game.sfc");
            std::fs::write(&rom, b"rom").unwrap();
            let base = d.join("states/snes/Game");
            std::fs::create_dir_all(base.parent().unwrap()).unwrap();
            let dir = if name.contains("state") || name.ends_with("s01") { base.parent().unwrap() } else { &d };
            std::fs::write(dir.join(name), if name.ends_with("rtc") { &b""[..] } else { &b"save"[..] }).unwrap();
            let evidence = Evidence { files: Files::default().of("snes", &rom, &base), ..Default::default() };
            assert!(evidence.ever_played(), "{name}");
            assert_ne!(evidence.untimed(), "Not played yet", "{name}");
        }
    }

    #[test]
    fn a_fresh_game_and_unrelated_saves_or_preview_alone_are_still_fresh() {
        let d = crate::testutil::TestDir::new("fresh-evidence");
        let rom = d.join("Game.sfc");
        for name in ["Other.srm", "Game Two.state", "Game.pstate.png"] { std::fs::write(d.join(name), b"other").unwrap(); }
        assert!(!Files::default().of("snes", &rom, &d.join("states/snes/Game")));
        assert!(!Evidence::default().ever_played());
        assert_eq!(Evidence::default().untimed(), "Not played yet");
        assert!(Evidence { progress: true, ..Default::default() }.ever_played());
    }

    #[test]
    fn android_private_save_and_state_folders_count_without_history() {
        for folder in ["saves", "states", "saves/nested"] {
            let d = crate::testutil::TestDir::new("private-evidence");
            let base = d.join("states/0123456789abcdef/Game");
            let dir = if folder == "saves/nested" { d.join("saves/0123456789abcdef/core/cards") } else { d.join(format!("{folder}/0123456789abcdef")) };
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(if folder.starts_with("saves") { "memory-card.mcd" } else { "Game.pstate1" }), b"save").unwrap();
            assert!(Files::default().of("psx", &d.join("roms/Game.chd"), &base), "{folder}");
        }
    }

    #[test]
    fn android_private_game_folders_index_parent_once_instead_of_per_rom() {
        let d = crate::testutil::TestDir::new("private-parent-index");
        let roms = d.join("roms/gba");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(d.join("saves/0000000000000003")).unwrap();
        std::fs::write(d.join("saves/0000000000000003/Game3.srm"), b"sram").unwrap();
        std::fs::create_dir_all(d.join("states/0000000000000007")).unwrap();
        std::fs::write(d.join("states/0000000000000007/Game7.pstate1"), b"state").unwrap();
        std::fs::create_dir_all(d.join("states/0000000000000009/.cores/armgba")).unwrap();
        std::fs::write(d.join("states/0000000000000009/.cores/armgba/Game9.pstate1"), b"armgba").unwrap();

        let mut files = Files::default();
        let mut played = Vec::new();
        for i in 0..200usize {
            let rom = roms.join(format!("Game{i}.gba"));
            let base = d.join(format!("states/{i:016x}/Game{i}"));
            let armgba_base = crate::armgba::state_base(&base, crate::armgba::CORE);
            if files.of("gba", &rom, &base) || files.of("gba", &rom, &armgba_base) {
                played.push(i);
            }
        }
        assert_eq!(played, vec![3, 7, 9], "saves, states, and isolated core states must all be found");
        // Without parent indexing, 200 ROMs x (saves + states + armgba) caused ~600 read_dir syscalls.
        // With parent indexing on `<player>/saves` and `<player>/states`, only the few present folders are read.
        assert!(files.read_dir_calls() <= 16, "expected <= 16 read_dir calls for 200 ROMs, got {}", files.read_dir_calls());
    }
}
