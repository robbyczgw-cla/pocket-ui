//! arqGBA: a core of pocket-ui's own player for Game Boy Advance, Game Boy and Game Boy Color (measured
//! in a bench run: as fast as gpSP, higher peaks, about 1 s more to load a 32 MB game). Since 05.12.2026 ("armGBA
//! ok") it is the Game Boy Advance default on Android and the Brick, where it replaces mGBA and gpSP: the same picture and
//! saves as mGBA in 40 games, about half its core time. A game whose moment gpSP or mGBA made keeps that core
//! ([`shared_folder_owns`], `h700_gba::default_core`). The H700 class keeps gpSP until an RK3326 handheld is measured;
//! Gambatte (or mGBA) stays the Game Boy one. A player picks any of them under Runs on, for a console or for one game.
//!
//! Its saved moments are its own (`.cores/armgba/` beside the console's states, as DSperate's are): the moments of the
//! other cores stay where they are, byte for byte, and a start that has none of its own says where the others are
//! ([`note_for`]). The in-game save (`.srm`) is the one every core reads and writes.
use std::path::{Path, PathBuf};

pub const CORE: &str = "armgba";
pub const LABEL: &str = "arqGBA";

/// Whether a running core is this one, by the `library_name` it gives itself: "arqGBA", or "armGBA" in the versions
/// before the project was renamed (2.1.1 was one). The core's id, its file name and its moments' folder kept the older name ([`CORE`]).
pub fn is_name(library_name: &str) -> bool {
    matches!(library_name, LABEL | "armGBA")
}
/// Optional dual-screen Game Boy Advance core (`kyannon/gba-ds`): keeps its own moments in `.cores/gba_ds/`.
pub const GBA_DS_CORE: &str = "gba_ds";
pub const GBA_DS_LABEL: &str = "GBA DS";
/// Android's Plays with / Runs on choice for arqGBA (`play_route::own_choice`): launcher.json's `plays_with` and
/// `plays_with_game` hold it where they hold an app's package, as DS's "own:dsperate".
pub const OWN_CHOICE: &str = "own:armgba";

/// Beside the programs in the version folder, as gpSP, DSperate and bsnes-hd (`scripts/armgba-files.sh`): updating or
/// rolling back brings its core along. The packaging scripts look for this name in the program (`--armgba`).
pub const BUNDLED: &str = "cores/armgba_libretro.so";

/// The last session's mark of the game (pocket-ui's recent games), handed to pocket-core for [`retain_mark`].
pub const LAST_MARK_ENV: &str = "POCKET_LAST_MARK";

/// The consoles arqGBA plays: ROCKNIX's Game Boy Advance, Game Boy and Game Boy Color folders and their hack folders.
pub const SYSTEMS: &[&str] = &["gba", "gbah", "gbav", "gb", "gbc", "gbh", "gbch"];

pub fn is_system(system: &str) -> bool {
    SYSTEMS.contains(&system)
}

/// The bytes of a game's start and end that [`is_blank`] reads.
pub const HEAD: usize = 0x200;
pub const TAIL: usize = 0x200;

/// Whether a game file is blank: empty, or only zeros (or only 0xFF, erased flash) at its start and end. arqGBA starts
/// anything it is given and draws a white picture forever for such a file (Android device check 01.12.2026: a 16 MiB
/// copy that held only zeros), where mGBA says the game couldn't start; the player refuses it before arqGBA sees it, the
/// same way. Only blank files: arqGBA reads more than mGBA does (link pair files, Mega Duck, Xploder carts, patches it
/// applies itself), so no header rule of ours decides for it.
pub fn is_blank(head: &[u8], tail: &[u8]) -> bool {
    let mut bytes = head.iter().chain(tail);
    match bytes.next() {
        None => true,
        Some(&first) => (first == 0 || first == 0xFF) && bytes.all(|&b| b == first),
    }
}

/// [`BUNDLED`] beside the running program (`POCKETUI_ARMGBA_CORE` for tests and the virtual device). The override must keep
/// the file name: pocket-core takes the core's id from it, and only "armgba" keeps its moments apart (a `custom.so` would
/// write arqGBA's moments over the other cores').
pub fn bundled_path() -> PathBuf {
    std::env::var_os("POCKETUI_ARMGBA_CORE").map(PathBuf::from)
        .filter(|p| p.file_name().is_some_and(|n| n == "armgba_libretro.so")).unwrap_or_else(|| {
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default().join(BUNDLED)
    })
}

/// Whether pocket-core can play arqGBA here: its core beside the programs, or one installed (`store::core_path`).
/// Asked once: a start never waits on the card for it twice.
pub fn available() -> bool {
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    {
        false
    }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    {
        static HERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *HERE.get_or_init(|| crate::store::core_path(CORE).is_file())
    }
}

/// arqGBA is a choice for this console here.
pub fn offered(system: &str) -> bool {
    is_system(system) && available()
}

/// pocket-core's verified extra cores (`emu_choice::Ctx::pocket_cores`) with arqGBA added: the H700's gpSP and mGBA, or
/// none besides the console's own core.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn with_armgba(cores: &'static [&'static str]) -> &'static [&'static str] {
    const ALONE: &[&str] = &[CORE];
    const H700: &[&str] = &["gpsp", "mgba", CORE];
    if cores.is_empty() {
        ALONE
    } else if cores == crate::h700_gba::CORES {
        H700
    } else {
        cores
    }
}

/// `with_armgba` where arqGBA is offered for the console, else `cores` as they are.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn pocket_cores(system: &str, cores: &'static [&'static str]) -> &'static [&'static str] {
    if offered(system) { with_armgba(cores) } else { cores }
}

/// The start of an isolated Game Boy core's files (`armgba`, `gba_ds`): `<states>/<system>/.cores/<core>/<stem>`.
/// The other cores keep `legacy` (`<states>/<system>/<stem>`), which isolated cores never write.
pub fn state_base(legacy: &Path, core: &str) -> PathBuf {
    if !matches!(core, CORE | GBA_DS_CORE) {
        return legacy.to_path_buf();
    }
    legacy.parent().unwrap_or(Path::new("")).join(".cores").join(core).join(legacy.file_name().unwrap_or_default())
}

/// The other cores' start of a game's files, from an isolated core's (`state_base`); None for a shared base.
pub fn legacy_from(current: &Path) -> Option<PathBuf> {
    let namespace = current.parent()?;
    let ns_name = namespace.file_name()?.to_str()?;
    if !matches!(ns_name, CORE | GBA_DS_CORE) || namespace.parent()?.file_name()? != ".cores" {
        return None;
    }
    Some(namespace.parent()?.parent()?.join(current.file_name()?))
}

/// Every base a game's moments may be in on this console: the shared one, arqGBA's, and (for GBA) GBA DS's. For lists
/// that count or move a game's moments (Game info, Restore a save, the switcher's pictures): none of them may miss one.
pub fn bases(system: &str, legacy: &Path) -> Vec<PathBuf> {
    let mut v = vec![legacy.to_path_buf()];
    if is_system(system) {
        v.push(state_base(legacy, CORE));
    }
    if matches!(system, "gba" | "gbah" | "gbav") {
        v.push(state_base(legacy, GBA_DS_CORE));
    }
    v
}

/// The base has a moment: a Continue (also one set aside after a crash), a filled slot, or an Earlier one.
pub fn has_moments(base: &Path) -> bool {
    crate::slots::auto_candidates(&crate::slots::auto_path(base), true).iter().any(|p| p.is_file())
        || (0..crate::slots::SLOTS).any(|s| crate::slots::state_path(base, s).is_file())
        || !crate::timeline::entries(base).is_empty()
}

/// The files of a base's Continue in the order a start tries them (`slots::auto_candidates` without the retired retry):
/// the last quit (compressed and the older uncompressed name), then the one set aside after a crash. Only regular files,
/// each with its time.
fn continue_stages(base: &Path) -> [Vec<(PathBuf, std::time::SystemTime)>; 2] {
    let auto = crate::slots::auto_path(base);
    let mut groups = vec![auto.clone()];
    groups.extend(crate::state_file::legacy_path(&auto));
    let there = |paths: Vec<PathBuf>| -> Vec<(PathBuf, std::time::SystemTime)> {
        paths.into_iter().filter_map(|p| {
            let m = std::fs::metadata(&p).ok().filter(|m| m.is_file())?;
            Some((p, m.modified().ok()?))
        }).collect()
    };
    [there(groups.clone()), there(groups.iter().map(|p| crate::slots::taken_auto_path(p)).collect())]
}

/// The least a raw (uncompressed) Game Boy Advance moment can be: gpSP's are 416 KiB, mGBA's 389 KiB, arqGBA's 770 KiB
/// (device runs of 05.12.2026). A shorter raw file is a cut-off one that no core loads.
pub const MIN_RAW_STATE: u64 = 64 * 1024;

/// A Continue file a start can load: compressed ones must read back whole (`state_file::read`, as `Core::resume` does),
/// raw ones must be a regular file of a moment's size ([`MIN_RAW_STATE`]).
pub fn loads(path: &Path) -> bool {
    // Compressed or raw as the reader decides it (`state_file::legacy_path`), not by a name a game's own name may contain.
    if crate::state_file::legacy_path(path).is_some() {
        std::fs::metadata(path).is_ok_and(|m| m.is_file()) && crate::state_file::read(path).is_ok()
    } else {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() >= MIN_RAW_STATE)
    }
}

/// Where arqGBA is the default: whether a game the player made no choice for stays with the core of
/// the shared folder (`legacy`: gpSP's and mGBA's moments) because the moment a start would go on with is there. As a
/// start tries them: the last quit before the one set aside after a crash, the newest first across both folders; where
/// both folders have one, only a file that loads counts (a damaged newest moment must not take the game away from the
/// core whose moment loads). Without any Continue, the newest slot. No core loads another core's moment, so starting
/// such a game on arqGBA would start it fresh and leave its Continue behind (device runs of 05.12.: 25 games on the
/// Brick). A game without moments, or whose moment arqGBA made: arqGBA. Only stats unless both folders have a Continue.
/// One folder with a Continue that doesn't load: that folder's core all the same (its start begins fresh either way,
/// as before this rule).
pub fn shared_folder_owns(legacy: &Path) -> bool {
    // A game never played has no folder of its own on Android (`states/<key>/`): one look, nothing more on the shelf's
    // pass over every game.
    if !legacy.parent().is_some_and(Path::is_dir) {
        return false;
    }
    let own = state_base(legacy, CORE);
    let (shared, mine) = (continue_stages(legacy), continue_stages(&own));
    let (any_shared, any_mine) = (shared.iter().any(|v| !v.is_empty()), mine.iter().any(|v| !v.is_empty()));
    if any_shared != any_mine {
        // One folder has a Continue: its core is the only one that can go on (only stats).
        return any_shared;
    }
    if any_shared {
        // Both: in the order a start tries them (stage by stage, newest first; on a tie arqGBA's, the default), the first
        // that loads decides; a damaged one gives way, also to the other folder's moment set aside after a crash.
        for stage in 0..2 {
            let mut both: Vec<(&PathBuf, std::time::SystemTime, bool)> = shared[stage].iter().map(|(p, t)| (p, *t, true))
                .chain(mine[stage].iter().map(|(p, t)| (p, *t, false))).collect();
            both.sort_by_key(|(_, t, from_shared)| std::cmp::Reverse((*t, !*from_shared)));
            if let Some((_, _, from_shared)) = both.into_iter().find(|(p, _, _)| loads(p)) {
                return from_shared;
            }
        }
    }
    // No Continue that loads: the newest slot.
    let slot = |b: &Path| (0..crate::slots::SLOTS).filter_map(|s| std::fs::metadata(crate::slots::state_path(b, s)).ok()
        .filter(|m| m.is_file())?.modified().ok()).max();
    match (slot(legacy), slot(&own)) {
        (Some(shared), Some(own)) => shared > own,
        (Some(_), None) => true,
        _ => false,
    }
}

/// The line a start shows when it has no moment of its own to continue but the other namespace has some: the player
/// switched between arqGBA and another core. Named after the core that made them where its mark says so.
pub const NOTE_NAMED: &str = "Your other saved moments of this game are for {s}: choose it in Runs on to load them. Your in-game save is shared.";
pub const NOTE: &str = "Your other saved moments of this game are for another emulator: choose it in Runs on to load them. Your in-game save is shared.";

/// [`NOTE_NAMED`] or [`NOTE`] for a start of `core` whose files begin at `current`; None when this start has a moment of
/// its own to continue, or the other namespace has nothing.
pub fn note_for(current: &Path, core: &str) -> Option<String> {
    // Linux keeps a console's moments in its own folder: the folder of `current` (or its legacy base for isolated
    // cores) names the console.
    let system_base = if matches!(core, CORE | GBA_DS_CORE) {
        legacy_from(current)?
    } else {
        current.to_path_buf()
    };
    let system = system_base.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    note_for_system(system, current, core)
}

fn other_note_marker(current: &Path, core: &str, isolated: bool) -> PathBuf {
    let mut p = current.as_os_str().to_owned();
    if isolated {
        p.push(".other-note-seen");
    } else {
        p.push(".");
        p.push(core);
        p.push(".other-note-seen");
    }
    PathBuf::from(p)
}

fn system_time_nanos(t: std::time::SystemTime) -> u128 {
    t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
}

fn read_seen_marker(marker: &Path) -> Option<u128> {
    let text = std::fs::read_to_string(marker).ok()?;
    if let Ok(nanos) = text.trim().parse::<u128>() {
        return Some(nanos);
    }
    std::fs::metadata(marker).ok()?.modified().ok().map(system_time_nanos)
}

fn newest_moment(base: &Path) -> Option<std::time::SystemTime> {
    let mut files = crate::slots::auto_candidates(&crate::slots::auto_path(base), true);
    files.extend((0..crate::slots::SLOTS).map(|s| crate::slots::state_path(base, s)));
    let saved = files.into_iter().filter_map(|p| {
        let m = std::fs::metadata(&p).ok()?;
        m.is_file().then(|| m.modified().unwrap_or(std::time::UNIX_EPOCH))
    });
    saved.chain(crate::timeline::entries(base).into_iter().map(|e| e.at)).max()
}

/// [`note_for`] where the folder of `current` doesn't name the console: Android keeps a game's moments under its key
/// (`frozen_phone::base`), so its player hands the console in. Shown once per namespace until a newer moment is saved
/// in another namespace.
pub fn note_for_system(system: &str, current: &Path, core: &str) -> Option<String> {
    let isolated = matches!(core, CORE | GBA_DS_CORE);
    let legacy = if isolated {
        legacy_from(current)?
    } else {
        // Only on its consoles.
        if !is_system(system) {
            return None;
        }
        current.to_path_buf()
    };
    let own = crate::slots::auto_candidates(&crate::slots::auto_path(current), true).iter().any(|p| p.is_file());
    if own {
        return None;
    }
    let mut candidates: Vec<(PathBuf, Option<&'static str>)> = Vec::new();
    if isolated {
        candidates.push((legacy.clone(), None));
        if core == GBA_DS_CORE {
            candidates.push((state_base(&legacy, CORE), Some(LABEL)));
        } else if matches!(system, "gba" | "gbah" | "gbav") {
            candidates.push((state_base(&legacy, GBA_DS_CORE), Some(GBA_DS_LABEL)));
        }
    } else {
        candidates.push((state_base(&legacy, CORE), Some(LABEL)));
        if matches!(system, "gba" | "gbah" | "gbav") {
            candidates.push((state_base(&legacy, GBA_DS_CORE), Some(GBA_DS_LABEL)));
        }
    }
    let mut first_other: Option<(PathBuf, Option<&'static str>)> = None;
    let mut latest: Option<std::time::SystemTime> = None;
    for (p, fixed_label) in candidates {
        if let Some(t) = newest_moment(&p) {
            if first_other.is_none() {
                first_other = Some((p, fixed_label));
            }
            latest = Some(latest.map_or(t, |cur| cur.max(t)));
        }
    }
    let (other, fixed_label) = first_other?;
    let latest_nanos = system_time_nanos(latest?);
    let marker = other_note_marker(current, core, isolated);
    if read_seen_marker(&marker).is_some_and(|seen| latest_nanos <= seen) {
        return None;
    }
    let _ = crate::fsutil::replace_file(&marker, format!("{latest_nanos}\n").as_bytes());
    let maker = match fixed_label {
        Some(name) => Some(name.to_string()),
        None => crate::frozen_phone::read_mark(&other)
            .filter(|m| m.emulator == crate::frozen_phone::EMULATOR && m.core != core)
            .map(|m| core_label(&m.core)),
    };
    Some(match maker {
        Some(name) => NOTE_NAMED.replace("{s}", &name),
        None => NOTE.to_string(),
    })
}

/// The name of a core that made moments on these consoles, as Runs on shows it.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
fn core_label(core: &str) -> String {
    crate::emu_choice::core_label(core)
}
/// Android's player has no `emu_choice`: its own Game Boy cores (android/cores.lock.json) by name.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
fn core_label(core: &str) -> String {
    match core {
        "mgba" => "mGBA",
        "gambatte" => "Gambatte",
        "gpsp" => "gpSP",
        GBA_DS_CORE => GBA_DS_LABEL,
        other => other,
    }
    .to_string()
}

/// Before this start writes anything: the last session's mark (pocket-ui's recent games, [`LAST_MARK_ENV`]) goes
/// with the moments it describes when their namespace has none yet, so switching cores never makes an older moment look
/// like another runner's (it would be set aside instead of continued).
pub fn retain_mark(system: &str, current: &Path, core: &str, mark: &crate::frozen::Mark) {
    if !is_system(system) || mark.emulator != crate::frozen_phone::EMULATOR || mark.core == core {
        return;
    }
    let legacy = if matches!(core, CORE | GBA_DS_CORE) {
        match legacy_from(current) {
            Some(b) => b,
            None => return,
        }
    } else {
        current.to_path_buf()
    };
    let base = state_base(&legacy, &mark.core);
    if base == current {
        return;
    }
    if crate::frozen_phone::read_mark(&base).is_none() && has_moments(&base) {
        crate::frozen_phone::write_mark(&base, mark);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_blank_file_is_no_game_and_anything_with_content_is_armgba_s() {
        assert!(super::is_blank(&[0; 0x200], &[0; 0x200]), "zeros (the 16 MiB WarioWare copy on the Mini V2)");
        assert!(super::is_blank(&[], &[]), "an empty file");
        assert!(super::is_blank(&[0xFF; 0x200], &[0xFF; 0x200]), "erased flash");
        let mut gba = [0u8; 0x200];
        gba[3] = 0xEA;
        assert!(!super::is_blank(&gba, &[0; 0x200]), "a GBA game's branch");
        let mut end = [0u8; 0x200];
        end[0x1F0..].copy_from_slice(b"\0\0\0\x40\0\0\0\x01\0\0\0\0GBX!");
        assert!(!super::is_blank(&[0; 0x200], &end), "a GBX footer at the end");
        assert!(!super::is_blank(b"Game A.gba\nGame B.gba\n", &[]), "a link pair file");
        assert!(!super::is_blank(&[0, 0xFF], &[]), "mixed is content");
    }

    use super::*;

    /// The blank-file check on every device and Android's cheats go by the name the running core gives itself.
    #[test]
    fn the_core_is_known_by_its_name_and_the_one_it_had_before() {
        assert!(is_name("arqGBA"), "2.6.1");
        assert!(is_name("armGBA"), "2.1.1");
        for other in ["mGBA", "GBA DS", "gpSP", "Gambatte", "armgba", ""] {
            assert!(!is_name(other), "{other:?} is another core");
        }
    }

    #[test]
    fn armgba_moments_live_apart_and_the_others_stay_where_they_are() {
        let legacy = Path::new("/s/gba/Golden Sun");
        let own = state_base(legacy, CORE);
        assert_eq!(own, Path::new("/s/gba/.cores/armgba/Golden Sun"));
        for other in ["gpsp", "mgba", "gambatte", ""] {
            assert_eq!(state_base(legacy, other), legacy, "{other}");
        }
        assert_eq!(legacy_from(&own).as_deref(), Some(legacy));
        assert_eq!(legacy_from(legacy), None);
        assert_eq!(bases("gbc", Path::new("/s/gbc/Zelda")), [PathBuf::from("/s/gbc/Zelda"), PathBuf::from("/s/gbc/.cores/armgba/Zelda")]);
        assert_eq!(bases("snes", Path::new("/s/snes/Mario")).len(), 1);
    }

    #[test]
    fn gba_ds_moments_keep_their_own_namespace_and_never_collide_with_mgba_or_armgba() {
        let d = crate::testutil::TestDir::new("gba-ds-namespace");
        let legacy = d.join("gba/Metroid Fusion");
        let arm = state_base(&legacy, CORE);
        let gds = state_base(&legacy, GBA_DS_CORE);
        assert_eq!(gds, d.join("gba/.cores/gba_ds/Metroid Fusion"));
        assert_ne!(gds, arm);
        assert_ne!(gds, legacy);
        assert_eq!(legacy_from(&gds).as_deref(), Some(legacy.as_path()));
        assert_eq!(bases("gba", &legacy), [legacy.clone(), arm.clone(), gds.clone()]);
        std::fs::create_dir_all(gds.parent().unwrap()).unwrap();
        std::fs::create_dir_all(arm.parent().unwrap()).unwrap();
        std::fs::write(crate::slots::auto_path(&arm), b"armgba moment").unwrap();
        assert_eq!(note_for(&gds, GBA_DS_CORE), Some(NOTE_NAMED.replace("{s}", "arqGBA")));
        std::fs::write(crate::slots::auto_path(&gds), b"gba_ds moment").unwrap();
        assert_eq!(note_for(&gds, GBA_DS_CORE), None);
        std::fs::remove_file(crate::slots::auto_path(&arm)).unwrap();
        assert_eq!(note_for(&arm, CORE), Some(NOTE_NAMED.replace("{s}", "GBA DS")));
        assert_eq!(note_for(&legacy, "mgba"), Some(NOTE_NAMED.replace("{s}", "GBA DS")));
    }

    #[test]
    fn armgba_joins_the_h700_cores_and_stands_alone_elsewhere() {
        assert_eq!(with_armgba(crate::h700_gba::CORES), ["gpsp", "mgba", "armgba"]);
        assert_eq!(with_armgba(&[]), ["armgba"]);
        for system in ["gba", "gbah", "gbav", "gb", "gbc", "gbh", "gbch"] {
            assert!(is_system(system), "{system}");
        }
        for system in ["nds", "snes", "nes", "gamegear"] {
            assert!(!is_system(system), "{system}");
        }
    }

    #[test]
    fn switching_to_armgba_and_back_keeps_every_moment_and_says_where_they_are() {
        let d = crate::testutil::TestDir::new("armgba-notes");
        let legacy = d.join("gba/Game");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let own = state_base(&legacy, CORE);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        // Nothing anywhere: no line.
        assert_eq!(note_for(&own, CORE), None);
        assert_eq!(note_for(&legacy, "gpsp"), None);
        // gpSP's Continue and a slot: arqGBA's first start says so, once, and with gpSP's name from its mark.
        std::fs::write(crate::slots::auto_path(&legacy), b"gpsp moment").unwrap();
        std::fs::write(crate::slots::state_path(&legacy, 2), b"gpsp slot").unwrap();
        assert_eq!(note_for(&own, CORE).as_deref(), Some(NOTE));
        assert_eq!(note_for(&own, CORE), None, "repeated start without newer other-core moments stays quiet");
        let _ = std::fs::remove_file(other_note_marker(&own, CORE, true));
        let rom = d.join("Game.gba");
        std::fs::write(&rom, b"game").unwrap();
        let gpsp = crate::frozen::Mark::new("pocket-core", "gpsp", &rom, None).unwrap();
        retain_mark("gba", &own, CORE, &gpsp);
        assert_eq!(crate::frozen_phone::read_mark(&legacy).as_ref(), Some(&gpsp), "the old moments keep their maker");
        assert_eq!(note_for(&own, CORE), Some(NOTE_NAMED.replace("{s}", "gpSP")));
        assert_eq!(note_for(&own, CORE), None);
        // A newer gpSP moment re-arms the note once when arqGBA has no Continue of its own.
        let slot3 = crate::slots::state_path(&legacy, 3);
        std::fs::write(&slot3, b"newer gpsp slot").unwrap();
        std::fs::File::options().write(true).open(&slot3).unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(note_for(&own, CORE), Some(NOTE_NAMED.replace("{s}", "gpSP")));
        assert_eq!(note_for(&own, CORE), None);
        // arqGBA's own Continue: no line any more.
        std::fs::write(crate::slots::auto_path(&own), b"armgba moment").unwrap();
        assert_eq!(note_for(&own, CORE), None);
        // Back on gpSP: its own Continue is there, no line; without it the line names arqGBA.
        assert_eq!(note_for(&legacy, "gpsp"), None);
        std::fs::remove_file(crate::slots::auto_path(&legacy)).unwrap();
        assert_eq!(note_for(&legacy, "gpsp"), Some(NOTE_NAMED.replace("{s}", "arqGBA")));
        // Every file is still there, byte for byte.
        assert_eq!(std::fs::read(crate::slots::state_path(&legacy, 2)).unwrap(), b"gpsp slot");
        assert_eq!(std::fs::read(crate::slots::auto_path(&own)).unwrap(), b"armgba moment");
        // Not on another console's folder.
        let snes = d.join("snes/Game");
        std::fs::create_dir_all(snes.parent().unwrap()).unwrap();
        assert_eq!(note_for(&snes, "snes9x"), None);
    }

    /// arqGBA the default: a game whose Continue (else slot) is in the shared folder stays with its
    /// core; one with nothing, or whose moment arqGBA made, starts on arqGBA. As a start tries them: the last quit before
    /// the one set aside after a crash, a damaged newest one gives way, the retired retry never counts.
    #[test]
    fn the_continue_a_start_would_load_then_the_newest_slot_says_whose_game_it_is() {
        let d = crate::testutil::TestDir::new("armgba-owner");
        let legacy = d.join("states/00c0ffee/Game");
        let own = state_base(&legacy, CORE);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        let at = |p: &Path, secs: u64| {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        };
        let (mgba_auto, own_auto) = (crate::slots::auto_path(&legacy), crate::slots::auto_path(&own));
        let (mgba_taken, own_taken) = (crate::slots::taken_auto_path(&mgba_auto), crate::slots::taken_auto_path(&own_auto));
        assert!(!shared_folder_owns(&legacy), "nothing saved: arqGBA");
        // Slots only: the newest.
        std::fs::write(crate::slots::state_path(&legacy, 3), b"mgba slot").unwrap();
        assert!(shared_folder_owns(&legacy), "mGBA's slot");
        std::fs::write(crate::slots::state_path(&own, 0), b"armgba slot").unwrap();
        at(&crate::slots::state_path(&legacy, 3), 1_700_000_000);
        at(&crate::slots::state_path(&own, 0), 1_700_000_100);
        assert!(!shared_folder_owns(&legacy), "arqGBA's slot is newer");
        // A Continue comes before any slot, also one set aside after a crash.
        crate::state_file::lay_out(&mgba_taken, b"mgba moment").unwrap();
        at(&mgba_taken, 1_600_000_000);
        assert!(shared_folder_owns(&legacy), "mGBA's Continue, though older than arqGBA's slot");
        // The last quit comes before the one set aside after a crash, whatever their times.
        crate::state_file::lay_out(&own_auto, b"armgba moment").unwrap();
        at(&own_auto, 1_500_000_000);
        assert!(!shared_folder_owns(&legacy), "arqGBA's last quit before mGBA's crash moment");
        // Both quit: the newest one that loads.
        crate::state_file::lay_out(&mgba_auto, b"mgba moment").unwrap();
        at(&mgba_auto, 1_600_000_200);
        assert!(shared_folder_owns(&legacy), "mGBA's is newer");
        at(&own_auto, 1_600_000_300);
        assert!(!shared_folder_owns(&legacy), "arqGBA's is newer");
        let mut damaged = std::fs::read(&own_auto).unwrap();
        damaged[24] ^= 1;
        std::fs::write(&own_auto, &damaged).unwrap();
        at(&own_auto, 1_600_000_300);
        assert!(shared_folder_owns(&legacy), "arqGBA's newer moment doesn't load: mGBA's does");
        // A damaged last quit gives way to the other folder's moment set aside after a crash.
        std::fs::remove_file(&mgba_auto).unwrap();
        crate::state_file::lay_out(&mgba_taken, b"mgba moment").unwrap();
        assert!(shared_folder_owns(&legacy), "arqGBA's last quit doesn't load, mGBA's crash moment does");
        crate::state_file::lay_out(&mgba_auto, b"mgba moment").unwrap();
        // The retired retry is never tried by a start, so it never decides.
        std::fs::remove_file(&mgba_auto).unwrap();
        std::fs::remove_file(&mgba_taken).unwrap();
        crate::state_file::lay_out(&own_taken, b"armgba moment").unwrap();
        std::fs::remove_file(&own_auto).unwrap();
        crate::state_file::lay_out(&crate::slots::retry_auto_path(&mgba_auto), b"mgba retry").unwrap();
        assert!(!shared_folder_owns(&legacy), "arqGBA's crash moment, not mGBA's retired retry");
        // A folder with a moment's name is no moment.
        std::fs::remove_file(&own_taken).unwrap();
        std::fs::remove_file(crate::slots::state_path(&own, 0)).unwrap();
        std::fs::remove_file(crate::slots::state_path(&legacy, 3)).unwrap();
        std::fs::create_dir_all(&mgba_auto).unwrap();
        assert!(!shared_folder_owns(&legacy), "a folder named like a Continue");
    }

    /// Android keeps a game's files under its key (`frozen_phone::base`: `states/<key>/<stem>`), not under the console's
    /// folder: the player's namespace and its start line work there too, and mGBA's files and the shared save stay as they
    /// were (01.12.2026, arqGBA on Android).
    #[test]
    fn on_android_s_key_folders_the_namespaces_and_the_start_line_hold_too() {
        let d = crate::testutil::TestDir::new("armgba-android-keys");
        let mgba = crate::frozen_phone::base_for_core(&d, "00c0ffee12345678", "Game.gba", "mgba");
        let own = crate::frozen_phone::base_for_core(&d, "00c0ffee12345678", "Game.gba", CORE);
        assert_eq!(mgba, crate::frozen_phone::base(&d, "00c0ffee12345678", "Game.gba"), "mGBA's files stay where they were");
        assert_eq!(own, d.join("states/00c0ffee12345678/.cores/armgba/Game"));
        assert_eq!(crate::frozen_phone::namespace(&mgba, "gambatte"), mgba);
        assert_eq!(crate::frozen_phone::namespace(&mgba, "dsperate"), crate::ds::state_base(&mgba, "dsperate"));
        std::fs::create_dir_all(mgba.parent().unwrap()).unwrap();
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        // mGBA's Continue with its mark: arqGBA's first start names it.
        let rom = d.join("Game.gba");
        std::fs::write(&rom, b"game").unwrap();
        std::fs::write(crate::slots::auto_path(&mgba), b"mgba moment").unwrap();
        crate::frozen_phone::write_mark(&mgba, &crate::frozen::Mark::new(crate::frozen_phone::EMULATOR, "mgba", &rom, None).unwrap());
        assert_eq!(note_for_system("gba", &own, CORE), Some(NOTE_NAMED.replace("{s}", "mGBA")));
        // Back on mGBA without its Continue, arqGBA's moments there: the key folder names no console, the system does.
        std::fs::write(crate::slots::auto_path(&own), b"armgba moment").unwrap();
        std::fs::remove_file(crate::slots::auto_path(&mgba)).unwrap();
        assert_eq!(note_for(&mgba, "mgba"), None, "a key folder says nothing about the console");
        assert_eq!(note_for_system("gba", &mgba, "mgba"), Some(NOTE_NAMED.replace("{s}", "arqGBA")));
        assert_eq!(note_for_system("gb", &mgba, "gambatte"), Some(NOTE_NAMED.replace("{s}", "arqGBA")));
        assert_eq!(note_for_system("snes", &mgba, "snes9x"), None);
        assert_eq!(std::fs::read(crate::slots::auto_path(&own)).unwrap(), b"armgba moment");
    }

    /// Switching gpSP → arqGBA → gpSP → arqGBA: each core continues its own moment, the start of the other has no
    /// Continue taken for another runner's (it would be set aside), and a changed game file still starts fresh.
    #[test]
    fn continue_follows_each_core_through_switches() {
        const CHILD: &str = "POCKET_ARMGBA_CONTINUE_TEST";
        let Ok(root) = std::env::var(CHILD) else {
            let d = crate::testutil::TestDir::new("armgba-continue");
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "armgba::tests::continue_follows_each_core_through_switches", "--nocapture"])
                .env(CHILD, d.as_os_str()).env("POCKETUI_STATES", d.join("states")).status().unwrap();
            assert!(status.success());
            return;
        };
        let rom = Path::new(&root).join("Game.gba");
        std::fs::write(&rom, b"owned test game").unwrap();
        let gpsp_base = crate::slots::base_for_core("gba", "Game", "gpsp");
        let own_base = crate::slots::base_for_core("gba", "Game", CORE);
        assert_eq!(gpsp_base, crate::slots::base("gba", "Game"), "gpSP keeps the shared place");
        assert_eq!(own_base, state_base(&gpsp_base, CORE));
        std::fs::create_dir_all(own_base.parent().unwrap()).unwrap();
        let game = |core: &str, mark: &crate::frozen::Mark| crate::frozen::Game {
            system: "gba".into(), path: rom.clone(), emulator: "pocket-core".into(), core: core.into(), mark: Some(mark.clone()), patches: Vec::new(),
        };
        let frozen = |g: &crate::frozen::Game| crate::frozen::is_frozen(g, &crate::frozen::resume_files(g));
        // gpSP played last (a moment from before arqGBA: no mark beside it).
        crate::state_file::lay_out(&crate::slots::auto_path(&gpsp_base), b"gpsp moment").unwrap();
        let gpsp = crate::frozen::Mark::new("pocket-core", "gpsp", &rom, None).unwrap();
        assert!(frozen(&game("gpsp", &gpsp)));
        // arqGBA chosen: no Continue of its own, and its start files gpSP's mark with gpSP's moment.
        assert!(!frozen(&game(CORE, &gpsp)), "arqGBA has nothing to continue yet");
        retain_mark("gba", &own_base, CORE, &gpsp);
        // arqGBA played and quit.
        crate::state_file::lay_out(&crate::slots::auto_path(&own_base), b"armgba moment").unwrap();
        let armgba = crate::frozen::Mark::new("pocket-core", CORE, &rom, None).unwrap();
        crate::frozen_phone::write_mark(&own_base, &armgba);
        assert!(frozen(&game(CORE, &armgba)));
        // Back on gpSP: its own moment continues, it isn't another runner's.
        let back = game("gpsp", &armgba);
        assert!(frozen(&back), "gpSP continues its own moment after arqGBA");
        assert_eq!(crate::frozen::at_launch(&back, true), crate::frozen::AtLaunch::Normal);
        // gpSP played and quit; arqGBA again continues its moment.
        let gpsp2 = crate::frozen::Mark::new("pocket-core", "gpsp", &rom, None).unwrap();
        crate::frozen_phone::write_mark(&gpsp_base, &gpsp2);
        assert!(frozen(&game(CORE, &gpsp2)), "arqGBA continues its own moment after gpSP");
        // A detour through RetroArch on the same game: each pocket-core namespace still knows its own moment.
        let retroarch = crate::frozen::Mark::new("retroarch", "mgba", &rom, None).unwrap();
        assert!(frozen(&game(CORE, &retroarch)), "arqGBA after RetroArch");
        assert!(frozen(&game("gpsp", &retroarch)), "gpSP after RetroArch");
        // Another game file of that name: neither moment is taken for it.
        std::fs::write(&rom, b"a different game file, longer").unwrap();
        assert!(!frozen(&game(CORE, &gpsp2)));
        assert!(!frozen(&game("gpsp", &armgba)));
        // Nothing was deleted or moved.
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&gpsp_base)).unwrap(), b"gpsp moment");
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&own_base)).unwrap(), b"armgba moment");
    }

    /// What the pause menu needs from a core, with the real arqGBA through pocket-ui's own libretro host: Continue
    /// (`Core::resume` from a compressed moment), slots and Earlier (a state that plays the same frames again), slot
    /// pictures (a frame to keep), screen frames (the console's own picture size), RetroAchievements (rcheevos maps the
    /// console's memory through the core's map), cheats (a code changes the game's memory), fast-forward (frames far
    /// faster than 60 a second) and the shared in-game save. Rumble is the libretro rumble interface pocket-core answers
    /// for every core; arqGBA asks for it only with a rumble cartridge. Needs the core and games the repository doesn't
    /// carry, so it is ignored:
    ///   POCKETUI_TEST_ARMGBA_CORE=<armgba_libretro.so> POCKETUI_TEST_GBA_ROM=<game.gba> [POCKETUI_TEST_GB_ROM=<game.gb>]
    ///   cargo test --profile gate --lib armgba::tests::real_core -- --ignored --nocapture --test-threads=1
    /// Run with arqGBA 2.6.1 for aarch64 and homebrew games.
    #[test]
    #[ignore = "needs the arqGBA core and a game: POCKETUI_TEST_ARMGBA_CORE, POCKETUI_TEST_GBA_ROM"]
    fn real_core_gives_the_pause_menu_everything_it_needs() {
        let (Some(core), Some(gba)) = (std::env::var_os("POCKETUI_TEST_ARMGBA_CORE"), std::env::var_os("POCKETUI_TEST_GBA_ROM")) else {
            eprintln!("needs POCKETUI_TEST_ARMGBA_CORE and POCKETUI_TEST_GBA_ROM");
            return;
        };
        let mut games = vec![(PathBuf::from(gba), "gba")];
        if let Some(gb) = std::env::var_os("POCKETUI_TEST_GB_ROM") {
            games.push((PathBuf::from(gb), "gb"));
        }
        for (rom, system) in games {
            real_core_check(Path::new(&core), &rom, system);
        }
    }

    fn real_core_check(core_path: &Path, rom: &Path, system: &str) {
        use crate::libretro::{Core, Resume};
        let d = crate::testutil::TestDir::new(&format!("armgba-real-{system}"));
        let (bios, saves) = (d.join("bios"), d.join("saves"));
        std::fs::create_dir_all(&bios).unwrap();
        std::fs::create_dir_all(&saves).unwrap();
        // Options: the curated set must name options the core has, and its defaults go in as the player gets them.
        let probed = Core::probe_options(core_path).expect("options");
        let curation = crate::core_options::curation(CORE);
        for key in curation.only.iter().chain(curation.defaults.iter().map(|(k, _)| k)) {
            assert!(probed.options.iter().any(|o| o.key == *key), "{key} is no arqGBA option");
        }
        // Every value we set is one the core offers for that option: ours, the Console boot screen's, and a choice saved
        // under the core's older names (`core_options::rename_old_choices`).
        let offers = |key: &str, value: &str| {
            let option = probed.options.iter().find(|o| o.key == key).unwrap_or_else(|| panic!("{key} is no arqGBA option"));
            assert!(option.values.iter().any(|(v, _)| v == value), "{key} has no {value}");
        };
        curation.defaults.iter().for_each(|(k, v)| offers(k, v));
        let boot = d.join("boot");
        std::fs::create_dir_all(&boot).unwrap();
        for (file, bytes) in [("gba_bios.bin", 16384), ("gb_bios.bin", 256), ("gbc_bios.bin", 2304)] {
            std::fs::write(boot.join(file), vec![1u8; bytes]).unwrap();
        }
        let crate::boot_screen::Boot::Screen(shown) = crate::boot_screen::plan(CORE, system, rom, &boot) else { panic!("{system}: no boot screen") };
        assert!(!shown.is_empty());
        shown.iter().for_each(|(k, v)| offers(k, v));
        let mut old = std::collections::BTreeMap::from([("opt.armgba_player1_saves".to_string(), "armgba".to_string()),
            ("opt.armgba_color_correction".to_string(), "enabled".to_string()), ("opt.armgba_gb_screen".to_string(), "pocket measured".to_string())]);
        crate::core_options::rename_old_choices(&mut old);
        crate::core_options::saved_from(&old).iter().for_each(|(k, v)| offers(k, v));
        let core = Core::load(core_path, rom, &bios, &saves, curation.defaults).expect("arqGBA loads the game");
        assert_eq!(core.name, LABEL);
        assert!(is_name(&core.name), "the blank-file check and Android's cheats go by this name");
        // Screen frames and slot pictures go by the console's own picture.
        let want = if system == "gba" { (240, 160) } else { (160, 144) };
        assert_eq!((core.av.geometry.base_width, core.av.geometry.base_height), want, "{system}: picture size");
        let mut frame = None;
        let started = std::time::Instant::now();
        for _ in 0..600 {
            let (f, _audio, _, _) = core.run(0);
            frame = f.or(frame);
        }
        let fps = 600.0 / started.elapsed().as_secs_f64();
        let f = frame.expect("frames to show and to keep as slot pictures");
        assert_eq!((f.width, f.height), want);
        assert_eq!(f.to_rgb().len(), (f.width * f.height * 3) as usize, "a slot picture");
        // Fast-forward runs the core several frames per shown one: it must have plenty of room.
        assert!(fps > 240.0, "{system}: {fps:.0} frames a second");
        // Slots and Earlier: a moment plays the same frames again after loading it.
        let state = core.save_state().expect("a moment");
        let run = |n: usize| {
            let mut hash = 0u64;
            for i in 0..n {
                let buttons = if i % 20 < 5 { 1 << 8 } else { 0 }; // A pressed now and then
                if let (Some(f), _, _, _) = core.run(buttons) {
                    hash = f.data.iter().fold(hash.rotate_left(5), |h, b| h.wrapping_mul(31).wrapping_add(*b as u64));
                }
            }
            hash
        };
        let first = run(120);
        core.load_state(&state).expect("the moment loads");
        assert_eq!(run(120), first, "{system}: the moment plays the same again");
        // Continue: pocket-core's compressed moment file, loaded the way a start does.
        let base = d.join(system).join("Game");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        let auto = crate::slots::auto_path(&base);
        crate::state_file::lay_out(&auto, &state).unwrap();
        let mut core = core;
        assert!(matches!(crate::libretro::resume_at(&mut core, &auto), Resume::Resumed), "{system}: Continue");
        assert_eq!(run_after(&core, 120), first, "{system}: Continue goes on where it was");
        // RetroAchievements: rcheevos reaches the console's memory through the core.
        let console = crate::achievements::consoles::console_id(system).expect("console id");
        let name = std::ffi::CString::new(core.name.clone()).unwrap();
        assert!(unsafe { crate::achievements::ffi::pocket_rc_is_core_allowed(name.as_ptr(), console) } != 0, "rcheevos allows arqGBA");
        let m = core.achievement_memory();
        let bytes = unsafe {
            unsafe extern "C" fn call(_: *mut std::ffi::c_void, _: *const std::ffi::c_char, _: *const std::ffi::c_char, _: *const std::ffi::c_char,
                _: crate::achievements::ffi::ServerCallback, _: *mut std::ffi::c_void) {}
            unsafe extern "C" fn event(_: *mut std::ffi::c_void, _: u32, _: std::ffi::c_int, _: *const crate::achievements::ffi::RawAchievement, _: *const std::ffi::c_char) {}
            unsafe extern "C" fn log(_: *mut std::ffi::c_void, _: *const std::ffi::c_char) {}
            let hooks = crate::achievements::ffi::Hooks { userdata: std::ptr::null_mut(), server_call: call, event, log };
            let client = crate::achievements::ffi::pocket_rc_create(&hooks, 0, 0);
            let n = crate::achievements::ffi::pocket_rc_init_memory(client, m.descriptors.as_ptr() as *const std::ffi::c_void,
                m.descriptors.len() as std::ffi::c_uint, m.data, m.size, console);
            crate::achievements::ffi::pocket_rc_destroy(client);
            n
        };
        // GBA: 32 KB IWRAM and 256 KB EWRAM at least; Game Boy: its 8 KB work RAM at least.
        let least = if system == "gba" { 0x48000 } else { 0x2000 };
        assert!(bytes >= least, "{system}: rcheevos reaches {bytes} bytes");
        // Cheats: a code writes the game's memory (GBA: CodeBreaker, 0x02000000; Game Boy: GameShark, 0xC000).
        let code = if system == "gba" { "32000000 00AB" } else { "01AB00C0" };
        core.set_cheats(&[code.to_string()]);
        let _ = core.run(0);
        let _ = core.run(0);
        assert_eq!(core.peek_ram(0), Some(0xAB), "{system}: the cheat writes memory");
        core.set_cheats(&[]);
        // The in-game save: arqGBA leaves it to pocket-core (the same .srm as gpSP, mGBA and Gambatte).
        let save = m.size.map(|size| unsafe { size(0) }).unwrap_or(0);
        println!("armgba {system}: {fps:.0} fps, state {} bytes, rcheevos {bytes} bytes, save {save} bytes", state.len());
        assert!(core.write_sram().is_ok());
    }

    fn run_after(core: &crate::libretro::Core, n: usize) -> u64 {
        let mut hash = 0u64;
        for i in 0..n {
            let buttons = if i % 20 < 5 { 1 << 8 } else { 0 };
            if let (Some(f), _, _, _) = core.run(buttons) {
                hash = f.data.iter().fold(hash.rotate_left(5), |h, b| h.wrapping_mul(31).wrapping_add(*b as u64));
            }
        }
        hash
    }
}
