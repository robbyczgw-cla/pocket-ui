//! Which core starts a Game Boy Advance game by default, by who made its moments. H700 GBA uses bundled ARM64 gpSP,
//! retaining mGBA for existing Continue moments. Where armGBA is the default (the Brick first, then
//! the H700 class after a check on an RK3326 handheld, `armgba_default`), every game starts on armGBA except one whose
//! newest Continue (else newest slot) gpSP or mGBA made: that game keeps its core, as the H700 keeps mGBA's, because no
//! core loads another core's moment (`armgba`).
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;

pub const CORES: &[&str] = &["gpsp", "mgba"];
pub fn is_gba(system: &str) -> bool { matches!(system, "gba" | "gbah" | "gbav") }

/// Beside the programs in the version directory, so OTA rollback also rolls back the core. A card that keeps its cores
/// apart from the programs names their folder in POCKETUI_CORES (BaseOS: the program folder's `cores`, seen as
/// /storage/cores): gpSP is looked for there next, so the Continue check below runs there too.
pub fn bundled_path() -> PathBuf {
    if let Some(p) = std::env::var_os("POCKETUI_GBA_CORE") {
        return PathBuf::from(p);
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default().join("cores/gpsp_libretro.so");
    if beside.is_file() {
        return beside;
    }
    std::env::var("POCKETUI_CORES")
        .ok()
        .and_then(|d| d.split(':').filter(|p| !p.is_empty()).map(|p| Path::new(p).join("gpsp_libretro.so")).find(|p| p.is_file()))
        .unwrap_or(beside)
}
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| armgba_default() || ((crate::device::current().model.is_some_and(|m| m.h700_class())
        || std::env::var_os("POCKETUI_GBA_CORE").is_some()) && bundled_path().is_file()))
}

/// armGBA is the Game Boy Advance default here: on the Brick (and the Smart Pro, which shares its card) where armGBA is
/// on the card (device runs of 04./05.12.: mGBA's picture and saves byte for byte, about half
/// mGBA's core time, Boktai's sun sensor where gpSP fails). The H700 class keeps gpSP until an RK3326 handheld is
/// measured (start time and core time per frame against gpSP). Android decides in `play_route` (its own player).
pub fn armgba_default() -> bool {
    // Only the Brick's build knows the Brick (`device::brick`).
    #[cfg(feature = "brick")]
    {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| crate::device::brick() && crate::armgba::available())
    }
    #[cfg(not(feature = "brick"))]
    {
        false
    }
}

/// The core a game without moments starts on.
pub fn fresh_core() -> &'static str {
    if armgba_default() { crate::armgba::CORE } else { "gpsp" }
}

type Owners = HashMap<(String, String), &'static str>;

#[derive(Default)]
struct OwnerCache {
    owners: Option<Owners>,
    pending: Option<JoinHandle<Owners>>,
}

impl OwnerCache {
    fn finish(&mut self, root: &Path, fresh: &'static str) {
        if let Some(pending) = self.pending.take() {
            // A failed worker must not leave stale ownership after a game wrote a new moment.
            self.owners = pending.join().ok();
        }
        if self.owners.is_none() {
            self.owners = Some(scan(root, fresh));
        }
    }

    fn preload(&mut self, root: PathBuf, fresh: &'static str) {
        // No older scan may publish its result after this refresh. The worker never locks this cache.
        if let Some(pending) = self.pending.take() {
            let _ = pending.join();
        }
        self.owners = None;
        self.pending = std::thread::Builder::new().name("gba-continue".into()).spawn(move || scan(&root, fresh)).ok();
    }

    /// `fresh`: the core of a game without moments (gpSP on the H700, armGBA where it is the default).
    fn core(&mut self, root: &Path, system: &str, stem: &str, fresh: &'static str) -> &'static str {
        self.finish(root, fresh);
        self.owners.as_ref().and_then(|owners| owners.get(&(system.to_string(), stem.to_string()))).copied().unwrap_or(fresh)
    }
}

static OWNERS: Mutex<OwnerCache> = Mutex::new(OwnerCache { owners: None, pending: None });

/// The default only: explicit game/console choices still win in emu_choice. A fast start waits for the
/// startup/post-exit worker: guessing either core could retire the other core's Continue moment.
pub fn default_core(system: &str, rom: Option<&Path>) -> &'static str {
    let fresh = fresh_core();
    let Some(stem) = rom.and_then(Path::file_stem).and_then(|s| s.to_str()) else { return fresh };
    OWNERS.lock().unwrap_or_else(|e| e.into_inner()).core(&crate::slots::states_dir(), system, stem, fresh)
}

/// gpSP's pinned BSON state header (savestate.c, GBA_STATE_MAGIC 0x06BAC0DE).
fn owner(len: u64, header: &[u8]) -> &'static str {
    let gpsp = len == 416 * 1024 && header.get(4..20) == Some(b"\x10info-magic\0\xde\xc0\xba\x06");
    if gpsp { "gpsp" } else { "mgba" }
}

fn file_owner(path: &Path, compressed: bool) -> Option<&'static str> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if compressed {
        // Use the player's format and checksum validation. Damaged compressed bytes must never
        // switch an existing mGBA Continue moment to gpSP merely because its payload looks like gpSP.
        let state = crate::state_file::read(path).ok()?;
        Some(owner(state.len() as u64, &state))
    } else {
        // Raw states only need their length and BSON header, never a full state read at launch.
        let mut header = [0; 20];
        file.take(20).read_exact(&mut header).ok()?;
        Some(owner(len, &header))
    }
}

fn compressed_auto_name(name: &str) -> bool {
    name.ends_with(".pstate.auto.z") || name.ends_with(".pstate.auto.z.taken")
}

/// The game's name of a save slot's file (`slots::state_path`: `<stem>.pstate`, `<stem>.pstate1` to `.pstate7`).
fn slot_stem(name: &str) -> Option<&str> {
    if let Some(stem) = name.strip_suffix(".pstate") {
        return Some(stem);
    }
    let (stem, n) = name.rsplit_once(".pstate")?;
    (n.len() == 1 && n.parse::<usize>().is_ok_and(|n| (1..crate::slots::SLOTS).contains(&n))).then_some(stem)
}

/// Who made each game's moments: gpSP or mGBA by the state's header (the folder they share), and, where armGBA is the
/// default (`fresh` is armGBA), armGBA for its own folder (`armgba::state_base`). Only games with moments are named.
fn scan(root: &Path, fresh: &'static str) -> Owners {
    let mut found = HashMap::new();
    let with_armgba = fresh == crate::armgba::CORE;
    for system in ["gba", "gbah", "gbav"] {
        let shared = std::fs::read_dir(root.join(system)).into_iter().flatten().flatten().map(|e| (e, false));
        // armGBA's own moments sit beside them; on the H700 they don't make a default (it stays gpSP until measured).
        let own = with_armgba.then(|| std::fs::read_dir(root.join(system).join(".cores").join(crate::armgba::CORE)))
            .into_iter().flatten().flatten().flatten().map(|e| (e, true));
        let mut files: Vec<_> = shared.chain(own).collect();
        // Games with a Continue in the shared folder: there an armGBA moment that doesn't load must give way (below).
        let shared_continue: std::collections::HashSet<String> = files.iter().filter(|(_, armgba)| !*armgba).filter_map(|(e, _)| {
            let name = e.file_name();
            let name = name.to_str()?;
            [".pstate.auto", ".pstate.auto.z", ".pstate.auto.taken", ".pstate.auto.z.taken"].iter().find_map(|s| name.strip_suffix(s)).map(str::to_string)
        }).collect();
        // Current quit first, then taken. Within a stage the latest real capture wins, including raw/compressed, and
        // across both folders: the core that made the newest Continue goes on with it.
        // As slots::auto_candidates does: compressed precedes raw when capture times tie.
        files.sort_by_key(|(e, _)| std::cmp::Reverse((
            e.metadata().and_then(|m| m.modified()).ok(),
            e.file_name().to_str().is_some_and(compressed_auto_name),
        )));
        let mut unreadable = Vec::new();
        for taken in [false, true] {
            for (entry, armgba) in &files {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let suffixes = if taken { [".pstate.auto.taken", ".pstate.auto.z.taken"] } else { [".pstate.auto", ".pstate.auto.z"] };
                let Some(stem) = suffixes.iter().find_map(|suffix| name.strip_suffix(suffix)) else { continue };
                let key = (system.to_string(), stem.to_string());
                if found.contains_key(&key) { continue }
                if *armgba {
                    // As `Core::resume` tries them: a folder of that name is no moment, and where the shared folder has a
                    // Continue too, an armGBA one that doesn't read back whole gives way to the next (else
                    // the shelf would say Continue and armGBA would start fresh).
                    let usable = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file())
                        && (!shared_continue.contains(stem) || crate::armgba::loads(&entry.path()));
                    if usable {
                        found.insert(key, crate::armgba::CORE);
                    }
                    continue;
                }
                let compressed = compressed_auto_name(name);
                // Where armGBA is the default, a shared Continue that is no file or doesn't read gives way to the next
                // one, armGBA's too, as `Core::resume` passes over it; the H700 keeps its rule below.
                // Checked before anything is opened (no read of a pipe or a folder of that name): a regular file, and a raw one
                // of a moment's size (`armgba::MIN_RAW_STATE`); `file_owner` reads a compressed one back whole.
                let regular = std::fs::metadata(entry.path()).ok().filter(|m| m.is_file()); // follows a link, as `Path::is_file`
                if with_armgba && !regular.is_some_and(|m| compressed || m.len() >= crate::armgba::MIN_RAW_STATE) {
                    unreadable.push(key);
                    continue;
                }
                let owner = file_owner(&entry.path(), compressed);
                if with_armgba && owner.is_none() {
                    unreadable.push(key);
                    continue;
                }
                match owner {
                    Some(core) => {
                        found.insert(key, core);
                    }
                    // As `Core::resume` does: a compressed moment that can't be read gives way to the next one, whose core
                    // goes on. With none readable behind it, the slots decide (below), else the conservative mGBA as before.
                    None if compressed => unreadable.push(key),
                    None => {
                        found.insert(key, "mgba");
                    }
                }
            }
        }
        // No Continue moment: the newest save slot decides (raw `.pstate`, `.pstate1`..`.pstate7`). A player who saved
        // in slots on mGBA (Continue off, or quit without keeping) would otherwise get gpSP, which refuses every slot
        // (an mGBA state is 397,888 bytes, gpSP takes only its 425,984: "wrong size").
        for (entry, armgba) in &files {
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(slot_stem) else { continue };
            let key = (system.to_string(), stem.to_string());
            if found.contains_key(&key) { continue }
            // Where armGBA is the default, only regular files are slots, in both folders (a folder of a slot's name is none).
            if with_armgba && !std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()) { continue }
            let core = if *armgba { crate::armgba::CORE } else { file_owner(&entry.path(), false).unwrap_or("mgba") };
            found.insert(key, core);
        }
        // A game whose Continue moments can't be read and that has no slot: the conservative mGBA as before (where armGBA is
        // the default, a fresh start on it: no core would go on with such a moment).
        for key in unreadable {
            found.entry(key).or_insert(if with_armgba { crate::armgba::CORE } else { "mgba" });
        }
    }
    found
}

/// Warm at startup and refresh after a game exits (including Quit without keeping a moment).
pub fn preload() {
    if !enabled() { return }
    OWNERS.lock().unwrap_or_else(|e| e.into_inner()).preload(crate::slots::states_dir(), fresh_core());
}

#[cfg(test)]
mod tests {

    /// BaseOS keeps the cores in the program folder's `cores` (POCKETUI_CORES=/storage/cores), not beside the programs:
    /// gpSP is found there, so the GBA default and its Continue check are on, and pocket-core loads that gpSP. Red before:
    /// only `bin/cores` was looked at, the check was off and an mGBA moment could be started on gpSP.
    #[test]
    fn gpsp_in_the_cards_core_folder_is_the_bundled_one() {
        const CHILD: &str = "POCKETUI_TEST_GBA_CORE_DIR";
        if let Ok(file) = std::env::var(CHILD) {
            assert_eq!(bundled_path(), PathBuf::from(&file));
            assert!(enabled(), "the GBA default and its Continue check are on");
            assert_eq!(crate::store::core_path("gpsp"), PathBuf::from(&file));
            return;
        }
        let dir = crate::testutil::TestDir::new("gba-core-dir");
        let cores = dir.join("cores");
        std::fs::create_dir_all(&cores).unwrap();
        std::fs::write(cores.join("gpsp_libretro.so"), b"core").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["h700_gba::tests::gpsp_in_the_cards_core_folder_is_the_bundled_one", "--exact"])
            .env(CHILD, cores.join("gpsp_libretro.so"))
            .env("POCKETUI_CORES", format!("{}:/nonexistent", cores.display()))
            .env("POCKETUI_DEVICE", "rg35xx-plus")
            .env("POCKETUI_HOST", "baseos")
            .env_remove("POCKETUI_GBA_CORE")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }
    use super::*;

    fn gpsp_state() -> Vec<u8> {
        let mut state = vec![0; 416 * 1024];
        state[4..20].copy_from_slice(b"\x10info-magic\0\xde\xc0\xba\x06");
        state
    }

    #[test]
    fn fast_start_waits_for_gpsp_continue_instead_of_retiring_it_with_mgba() {
        let d = crate::testutil::TestDir::new("gba-fast-start");
        std::fs::create_dir_all(d.join("gba")).unwrap();
        let auto = d.join("gba/Fast.pstate.auto");
        let state = gpsp_state();
        std::fs::write(&auto, &state).unwrap();
        let mut cache = OwnerCache::default();
        cache.preload(d.to_path_buf(), "gpsp");
        assert_eq!(cache.core(&d, "gba", "Fast", "gpsp"), "gpsp");
        assert_eq!(std::fs::read(auto).unwrap(), state, "Continue remains untouched");
    }

    #[test]
    fn immediate_relaunch_uses_the_new_moment_and_worker_failure_rescans() {
        let d = crate::testutil::TestDir::new("gba-fast-relaunch");
        std::fs::create_dir_all(d.join("gba")).unwrap();
        let auto = d.join("gba/Game.pstate.auto");
        std::fs::write(&auto, b"old mGBA moment").unwrap();
        let mut cache = OwnerCache::default();
        assert_eq!(cache.core(&d, "gba", "Game", "gpsp"), "mgba");
        std::fs::write(&auto, gpsp_state()).unwrap();
        cache.preload(d.to_path_buf(), "gpsp");
        assert_eq!(cache.core(&d, "gba", "Game", "gpsp"), "gpsp", "post-exit scan replaces stale mGBA ownership before launch");
        std::fs::write(&auto, b"another mGBA session").unwrap();
        cache.preload(d.to_path_buf(), "gpsp");
        assert_eq!(cache.core(&d, "gba", "Game", "gpsp"), "mgba");
        std::fs::write(&auto, gpsp_state()).unwrap();
        cache.pending = Some(std::thread::spawn(|| panic!("failed owner worker")));
        assert_eq!(cache.core(&d, "gba", "Game", "gpsp"), "gpsp", "worker failure must rescan instead of using stale mGBA ownership");
        std::fs::remove_file(&auto).unwrap();
        cache.preload(d.to_path_buf(), "gpsp");
        assert_eq!(cache.core(&d, "gba", "Game", "gpsp"), "gpsp", "fresh starts use the lighter core");
    }
    #[test]
    fn upgrading_keeps_old_mgba_moments_and_new_gpsp_moments_separate() {
        let d = crate::testutil::TestDir::new("gba-upgrade");
        let gba = d.join("gba"); std::fs::create_dir_all(&gba).unwrap();
        let old = gba.join("Old.pstate.auto"); std::fs::write(&old, b"existing mGBA moment").unwrap();
        let state = gpsp_state();
        std::fs::write(gba.join("New.pstate.auto.taken"), &state).unwrap();
        let owners = scan(&d, "gpsp");
        assert_eq!(owners.get(&("gba".into(), "Old".into())), Some(&"mgba"));
        assert_eq!(owners.get(&("gba".into(), "New".into())), Some(&"gpsp"));
        assert_eq!(std::fs::read(&old).unwrap(), b"existing mGBA moment");
        std::fs::remove_file(&old).unwrap();
        assert!(!scan(&d, "gpsp").contains_key(&("gba".into(), "Old".into())), "a fresh start no longer pins mGBA");
    }

    /// Review 0.3: slots saved on mGBA (0.2) with no Continue moment: the game stays on mGBA, so they still load.
    /// gpSP refuses them ("wrong size"), and nothing on the shelf says why.
    #[test]
    fn mgba_save_slots_keep_a_game_without_continue_on_mgba() {
        let d = crate::testutil::TestDir::new("gba-slot-owner");
        let gba = d.join("gba");
        std::fs::create_dir_all(&gba).unwrap();
        let at = |p: &Path, secs: u64| {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        };
        std::fs::write(gba.join("Emerald.pstate"), b"an mGBA slot 1").unwrap();
        std::fs::write(gba.join("Emerald.pstate3"), b"an mGBA slot 4").unwrap();
        std::fs::write(gba.join("Fresh.pstate2"), gpsp_state()).unwrap();
        let owners = scan(&d, "gpsp");
        assert_eq!(owners.get(&("gba".into(), "Emerald".into())), Some(&"mgba"), "mGBA's slots still load");
        assert_eq!(owners.get(&("gba".into(), "Fresh".into())), Some(&"gpsp"));
        // The newest slot decides; a Continue moment still comes first.
        std::fs::write(gba.join("Both.pstate"), b"old mGBA slot").unwrap();
        std::fs::write(gba.join("Both.pstate1"), gpsp_state()).unwrap();
        at(&gba.join("Both.pstate"), 1_700_000_000);
        at(&gba.join("Both.pstate1"), 1_700_000_100);
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Both".into())), Some(&"gpsp"));
        std::fs::write(gba.join("Emerald.pstate.auto"), gpsp_state()).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Emerald".into())), Some(&"gpsp"), "Continue first");
        assert_eq!(slot_stem("Game.pstate8"), None, "eight slots: .pstate to .pstate7");
        assert_eq!(slot_stem("Game.pstate.auto"), None);
    }

    #[test]
    fn compressed_continue_uses_its_core_and_damaged_data_does_not_switch_cores() {
        let d = crate::testutil::TestDir::new("gba-compressed-owner");
        std::fs::create_dir_all(d.join("gba")).unwrap();
        let auto = d.join("gba/Game.pstate.auto.z");
        let key = ("gba".into(), "Game".into());
        crate::state_file::lay_out(&auto, &gpsp_state()).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&key), Some(&"gpsp"));
        let mut bytes = std::fs::read(&auto).unwrap();
        bytes[24] ^= 1; // Payload still inflates, but its recorded raw checksum is damaged.
        std::fs::write(&auto, &bytes).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&key), Some(&"mgba"), "a damaged header cannot claim gpSP ownership");
        assert_eq!(std::fs::read(&auto).unwrap(), bytes, "the Continue moment is retained for recovery");
        crate::state_file::lay_out(&auto, b"existing mGBA moment").unwrap();
        let taken = crate::slots::taken_auto_path(&auto);
        std::fs::rename(&auto, &taken).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&key), Some(&"mgba"), "compressed crash recovery keeps mGBA too");
        crate::state_file::lay_out(&auto, &gpsp_state()).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&key), Some(&"gpsp"), "a new quit wins over the old taken moment");
    }

    #[test]
    fn a_damaged_newest_moment_gives_way_to_the_core_of_the_one_continue_takes() {
        // `Core::resume` passes over a compressed moment it can't read and takes the next one: its core must play it.
        let d = crate::testutil::TestDir::new("gba-damaged-newest");
        std::fs::create_dir_all(d.join("gba")).unwrap();
        let auto = d.join("gba/Game.pstate.auto.z");
        crate::state_file::lay_out(&crate::slots::taken_auto_path(&auto), &gpsp_state()).unwrap();
        std::fs::write(&auto, b"PCKSTZ\x01\0 cut off").unwrap();
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Game".into())), Some(&"gpsp"));
        // Nothing readable behind it: the slots decide, as without a Continue moment; with none either, mGBA.
        std::fs::remove_file(crate::slots::taken_auto_path(&auto)).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Game".into())), Some(&"mgba"));
        std::fs::write(d.join("gba/Game.pstate2"), gpsp_state()).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Game".into())), Some(&"gpsp"));
    }

    #[test]
    fn continue_core_matches_player_when_capture_times_tie_and_names_contain_state_suffixes() {
        let d = crate::testutil::TestDir::new("gba-owner-tie");
        std::fs::create_dir_all(d.join("gba")).unwrap();
        let raw = d.join("gba/Tied.pstate.auto");
        let packed = d.join("gba/Tied.pstate.auto.z");
        std::fs::write(&raw, b"existing mGBA moment").unwrap();
        crate::state_file::lay_out(&packed, &gpsp_state()).unwrap();
        let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for p in [&raw, &packed] {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(at).unwrap();
        }
        let selected = crate::slots::auto_candidates(&packed, false).into_iter().find(|p| p.is_file());
        assert_eq!(selected, Some(packed), "the player prefers the compressed moment on a tie");
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), "Tied".into())), Some(&"gpsp"), "core ownership must select that same moment");
        let stem = "Unusual.pstate.auto.z";
        let unusual = d.join(format!("gba/{stem}.pstate.auto"));
        std::fs::write(&unusual, gpsp_state()).unwrap();
        assert_eq!(scan(&d, "gpsp").get(&("gba".into(), stem.into())), Some(&"gpsp"), "the ROM name cannot turn a raw state into a compressed one");
    }
    /// ArmGBA the default (Brick first): every game starts on armGBA, except one whose newest Continue
    /// (else newest slot) gpSP or mGBA made: it keeps that core, so the shelf's Continue is the one the start loads. No core
    /// loads another's moment, so without this rule every Continue would start fresh (device runs of 05.12.: 25 games on the Brick).
    #[test]
    fn where_armgba_is_the_default_old_moments_keep_their_core_and_everything_else_starts_on_armgba() {
        let d = crate::testutil::TestDir::new("gba-armgba-owner");
        let gba = d.join("gba");
        let own = gba.join(".cores/armgba");
        std::fs::create_dir_all(&own).unwrap();
        let at = |p: &Path, secs: u64| {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        };
        let owner = |stem: &str| {
            let mut cache = OwnerCache::default();
            cache.core(&d, "gba", stem, crate::armgba::CORE)
        };
        // Nothing saved: armGBA.
        assert_eq!(owner("Fresh"), "armgba", "a new game starts on armGBA");
        // A gpSP Continue, an mGBA Continue, mGBA's slots only: each keeps its core, the files stay as they are.
        std::fs::write(gba.join("Golden Sun.pstate.auto"), gpsp_state()).unwrap();
        // mGBA's moment is 397,888 bytes (review 0.3); a few bytes would be a damaged file that gives way.
        std::fs::write(gba.join("Emerald.pstate.auto"), vec![7u8; 397_888]).unwrap();
        std::fs::write(gba.join("Minish Cap.pstate3"), b"an mGBA slot").unwrap();
        crate::state_file::lay_out(&gba.join("Boktai.pstate.auto.z"), &gpsp_state()).unwrap();
        assert_eq!(owner("Golden Sun"), "gpsp");
        assert_eq!(owner("Emerald"), "mgba");
        assert_eq!(owner("Minish Cap"), "mgba", "slots saved on mGBA still load");
        assert_eq!(owner("Boktai"), "gpsp", "a compressed gpSP Continue");
        assert_eq!(std::fs::read(gba.join("Emerald.pstate.auto")).unwrap(), vec![7u8; 397_888]);
        // armGBA's own Continue: armGBA, and the newest Continue of the two folders decides.
        std::fs::write(own.join("Metroid.pstate.auto"), b"an armGBA moment").unwrap();
        assert_eq!(owner("Metroid"), "armgba");
        std::fs::write(own.join("Golden Sun.pstate.auto"), vec![9u8; 788_824]).unwrap(); // armGBA's moment size
        at(&gba.join("Golden Sun.pstate.auto"), 1_700_000_000);
        at(&own.join("Golden Sun.pstate.auto"), 1_700_000_100);
        assert_eq!(owner("Golden Sun"), "armgba", "played on armGBA last");
        at(&gba.join("Golden Sun.pstate.auto"), 1_700_000_200);
        assert_eq!(owner("Golden Sun"), "gpsp", "played on gpSP last");
        // A Continue comes before slots: armGBA's slots don't take a game whose Continue mGBA made.
        std::fs::write(own.join("Emerald.pstate2"), b"an armGBA slot").unwrap();
        assert_eq!(owner("Emerald"), "mgba");
        // Slots only on both sides: the newest slot.
        std::fs::write(own.join("Minish Cap.pstate"), b"an armGBA slot").unwrap();
        at(&gba.join("Minish Cap.pstate3"), 1_700_000_000);
        at(&own.join("Minish Cap.pstate"), 1_700_000_100);
        assert_eq!(owner("Minish Cap"), "armgba");
        // A cut-off raw moment is none: armGBA's few bytes give way to gpSP's Continue.
        std::fs::write(own.join("Golden Sun.pstate.auto"), b"cut off").unwrap();
        at(&own.join("Golden Sun.pstate.auto"), 1_700_000_300);
        assert_eq!(owner("Golden Sun"), "gpsp", "a cut-off armGBA moment");
                // A newer armGBA Continue that doesn't read back whole gives way to the shared one that does (the shelf would else say
        // Continue and armGBA start fresh); without a shared Continue it stays armGBA's game. A folder of that name is no moment.
        crate::state_file::lay_out(&gba.join("Ruby.pstate.auto.z"), &gpsp_state()).unwrap();
        crate::state_file::lay_out(&own.join("Ruby.pstate.auto.z"), b"an armGBA moment").unwrap();
        at(&gba.join("Ruby.pstate.auto.z"), 1_700_000_000);
        at(&own.join("Ruby.pstate.auto.z"), 1_700_000_100);
        assert_eq!(owner("Ruby"), "armgba");
        let mut damaged = std::fs::read(own.join("Ruby.pstate.auto.z")).unwrap();
        damaged[24] ^= 1;
        std::fs::write(own.join("Ruby.pstate.auto.z"), &damaged).unwrap();
        at(&own.join("Ruby.pstate.auto.z"), 1_700_000_100);
        assert_eq!(owner("Ruby"), "gpsp", "armGBA's newer moment doesn't load");
        std::fs::create_dir_all(own.join("Sapphire.pstate.auto")).unwrap();
        assert_eq!(owner("Sapphire"), "armgba", "nothing saved: a fresh start on armGBA");
        std::fs::write(gba.join("Sapphire.pstate1"), b"an mGBA slot").unwrap();
        assert_eq!(owner("Sapphire"), "mgba", "the folder is no Continue: mGBA's slot decides");
        // The H700 keeps gpSP as its default and doesn't look into armGBA's folder (unchanged until an RK3326 check).
        let mut h700 = OwnerCache::default();
        assert_eq!(h700.core(&d, "gba", "Metroid", "gpsp"), "gpsp");
        assert_eq!(h700.core(&d, "gba", "Fresh", "gpsp"), "gpsp");
        assert_eq!(h700.core(&d, "gba", "Emerald", "gpsp"), "mgba");
    }

    #[test]
    fn file_source_rule_gba_state_headers() {
        let d = crate::testutil::TestDir::new("gba-state-file-rule");
        let compressed = d.join("Game.pstate.auto.z");
        crate::state_file::lay_out(&compressed, &gpsp_state()).unwrap();
        let packed = std::fs::read(&compressed).unwrap();
        for (is_packed, seed) in [(false, gpsp_state()), (true, packed)] {
            let file = if is_packed { d.join("mutant.pstate.auto.z") } else { d.join("mutant") };
            for (label, bytes) in crate::file_faults::faults(&seed) {
                let _ = std::fs::remove_file(&file);
                if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
                let core = file_owner(&file, is_packed);
                if label == "valid" { assert_eq!(core, Some("gpsp")); }
                assert!(core.is_none() || matches!(core, Some("gpsp" | "mgba")), "{label}: unnamed state owner");
            }
        }
    }

}
