//! Soft-patching through `libretro::Core::load` (`softpatch`), against a stub core built from C here that keeps what it
//! was handed: the patched bytes for a core that takes data, a patched copy in /tmp for one that opens the file itself,
//! the save under the ROM's own name, and no start at all when the patch doesn't fit.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pocket_ui::libretro::Core;
use pocket_ui::softpatch;

const STUB: &str = concat!(r#"#define WIDTH 160
#define HEIGHT 144
#define FPS 60.0
#define RATE 48000.0
#define SRAM_SIZE 8
#define STUB_FULLPATH FULLPATH
#define retro_load_game stub_default_load
#define retro_serialize_size stub_default_size
#define retro_serialize stub_default_serialize
#define retro_unserialize stub_default_unserialize

"#, include_str!("../scripts/crash-sweep/stub-core.c"), r#"
#undef retro_load_game
#undef retro_serialize_size
#undef retro_serialize
#undef retro_unserialize
#include <stdio.h>
static char got_path[4096];
static unsigned char got_data[64], file_bytes[64];
static size_t got_size;
static long file_len = -1;
static int loads;
bool retro_load_game(const struct game *g) {
    if (!stub_default_load(g)) return false;
    loads++;
    strncpy(got_path, g->path, sizeof got_path - 1);
    got_size = g->size;
    if (g->data && g->size <= sizeof got_data) memcpy(got_data, g->data, g->size);
    /* What a core that opens the file itself would read. */
    FILE *f = fopen(g->path, "rb");
    file_len = -1;
    if (f) { file_len = (long)fread(file_bytes, 1, sizeof file_bytes, f); fclose(f); }
    memcpy(sram, "SAVED!!!", 8);
    return true;
}

size_t retro_serialize_size(void) { return 0; }
bool retro_serialize(void *d, size_t s) { (void)d; (void)s; return false; }
bool retro_unserialize(const void *d, size_t s) { (void)d; (void)s; return false; }
int stub_loads(void) { return loads; }
const char *stub_path(void) { return got_path; }
size_t stub_size(void) { return got_size; }
const unsigned char *stub_data(void) { return got_data; }
long stub_file_len(void) { return file_len; }
const unsigned char *stub_file(void) { return file_bytes; }

"#);
/// One test at a time: the stub's globals and pocket-core's per-thread host state.
static ONE: Mutex<()> = Mutex::new(());

/// A folder with the stub core (taking data, or `fullpath`) and room for a game; removed when the `Setup` is dropped.
struct Setup {
    _guard: tempfile::TempDir,
    dir: PathBuf,
    core: PathBuf,
}

impl Setup {
    fn new(name: &str, fullpath: bool) -> Setup {
        let guard = tempfile::Builder::new().prefix(&format!("pocketui-softpatch-core-{name}-")).tempdir().unwrap();
        let dir = guard.path().to_path_buf();
        std::fs::create_dir_all(dir.join("roms")).unwrap();
        std::fs::write(dir.join("stub.c"), STUB).unwrap();
        let core = dir.join("stub_libretro.so");
        let out = std::process::Command::new("cc")
            .args(["-shared", "-fPIC", &format!("-DFULLPATH={}", fullpath as u8), "-o"])
            .arg(&core)
            .arg(dir.join("stub.c")).arg("-lm")
            .output()
            .expect("the soft-patching tests build a stub core and need a C compiler (cc)");
        assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
        Setup { _guard: guard, dir, core }
    }

    fn roms(&self) -> PathBuf {
        self.dir.join("roms")
    }

    fn load(&self, rom: &Path) -> Result<Core, String> {
        Core::load(&self.core, rom, &self.dir, &self.roms(), &[])
    }

    /// The stub's record of what it was handed; the same library, opened again (dlopen shares it).
    fn seen(&self) -> Seen {
        unsafe {
            let lib = libloading::Library::new(&self.core).unwrap();
            let loads: libloading::Symbol<unsafe extern "C" fn() -> i32> = lib.get(b"stub_loads").unwrap();
            let path: libloading::Symbol<unsafe extern "C" fn() -> *const std::ffi::c_char> = lib.get(b"stub_path").unwrap();
            let size: libloading::Symbol<unsafe extern "C" fn() -> usize> = lib.get(b"stub_size").unwrap();
            let data: libloading::Symbol<unsafe extern "C" fn() -> *const u8> = lib.get(b"stub_data").unwrap();
            let file_len: libloading::Symbol<unsafe extern "C" fn() -> i64> = lib.get(b"stub_file_len").unwrap();
            let file: libloading::Symbol<unsafe extern "C" fn() -> *const u8> = lib.get(b"stub_file").unwrap();
            let n = size().min(64);
            let f = file_len();
            Seen {
                loads: loads(),
                path: PathBuf::from(std::ffi::CStr::from_ptr(path()).to_string_lossy().into_owned()),
                data: std::slice::from_raw_parts(data(), n).to_vec(),
                file: (f >= 0).then(|| std::slice::from_raw_parts(file(), f as usize).to_vec()),
            }
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Debug)]
struct Seen {
    loads: i32,
    path: PathBuf,
    data: Vec<u8>,
    file: Option<Vec<u8>>,
}

fn ips(offset: usize, bytes: &[u8]) -> Vec<u8> {
    let mut p = b"PATCH".to_vec();
    p.extend_from_slice(&[(offset >> 16) as u8, (offset >> 8) as u8, offset as u8, 0, bytes.len() as u8]);
    p.extend_from_slice(bytes);
    p.extend_from_slice(b"EOF");
    p
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn a_core_that_takes_data_gets_the_patched_bytes_and_the_save_is_isolated_by_patch_key() {
    let _l = lock();
    let s = Setup::new("data", false);
    let rom = s.roms().join("Game (USA).gb");
    std::fs::write(&rom, b"ORIGINAL").unwrap();
    let patch = s.roms().join("Game (USA).ips");
    std::fs::write(&patch, ips(0, b"PATCHED")).unwrap();
    // Pre-existing original save must never be overwritten when the patch runs.
    let orig_srm = s.roms().join("Game (USA).srm");
    std::fs::write(&orig_srm, b"ORIGSAVE").unwrap();
    let core = s.load(&rom).unwrap();
    let seen = s.seen();
    assert_eq!(seen.data, b"PATCHEDL", "the core sees the patched game");
    assert_eq!(seen.path, rom, "and the game's own path");
    assert_eq!(core.patches, ["Game (USA).ips"], "for Pixel Path");
    let expected_srm = s.roms().join(format!("{}.srm", softpatch::save_stem(&rom, &[patch])));
    assert_eq!(core.sram_path(), expected_srm, "isolated patch SRAM path");
    drop(core);
    assert_eq!(std::fs::read(&rom).unwrap(), b"ORIGINAL", "the file on the SD card is never changed");
    assert_eq!(std::fs::read(&orig_srm).unwrap(), b"ORIGSAVE", "the unmodified original save is untouched");
    assert_eq!(std::fs::read(&expected_srm).unwrap(), b"SAVED!!!", "the patch wrote its own isolated save");
}

#[test]
fn a_game_without_a_patch_is_handed_over_as_it_is() {
    let _l = lock();
    let s = Setup::new("plain", false);
    let rom = s.roms().join("Game.gb");
    std::fs::write(&rom, b"ORIGINAL").unwrap();
    std::fs::write(s.roms().join("Other Game.ips"), ips(0, b"X")).unwrap();
    let core = s.load(&rom).unwrap();
    assert_eq!(s.seen().data, b"ORIGINAL");
    assert!(core.patches.is_empty());
}

#[test]
fn a_core_that_opens_the_file_gets_a_patched_copy_that_goes_with_the_game() {
    let _l = lock();
    let s = Setup::new("fullpath", true);
    let rom = s.roms().join("Game.gb");
    std::fs::write(&rom, b"ORIGINAL").unwrap();
    let patch = s.roms().join("Game.ips");
    std::fs::write(&patch, ips(4, b"FIX!")).unwrap();
    let core = s.load(&rom).unwrap();
    let seen = s.seen();
    assert!(seen.data.is_empty(), "no bytes: the core reads the file");
    assert_eq!(seen.path.file_name().unwrap(), "Game.gb", "the copy keeps the game's file name and ending");
    assert!(seen.path.starts_with(std::env::temp_dir()), "{}", seen.path.display());
    assert_eq!(seen.file.as_deref(), Some(&b"ORIGFIX!"[..]), "what the core read is patched");
    assert!(seen.path.exists(), "kept while the game runs");
    drop(core);
    assert!(!seen.path.exists(), "removed after the game");
    assert!(!seen.path.parent().unwrap().exists(), "with its folder");
    let expected_srm = s.roms().join(format!("{}.srm", softpatch::save_stem(&rom, &[patch])));
    assert!(expected_srm.exists(), "the isolated patch save is next to the ROM, not in /tmp");
    assert!(!s.roms().join("Game.srm").exists(), "original save slot stays untouched");
}

#[test]
fn original_patch_a_and_patch_b_keep_sram_and_continue_states_strictly_isolated() {
    let _l = lock();
    let s = Setup::new("isolate-multi", false);
    let data_dir = s.dir.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let rom = s.roms().join("Super Mario World.sfc");
    std::fs::write(&rom, b"BASE_ROM").unwrap();
    let pdir = s.roms().join("patches").join("Super Mario World");
    std::fs::create_dir_all(&pdir).unwrap();
    let patch_a = pdir.join("Kaizo.ips");
    let patch_b = pdir.join("German.ips");
    std::fs::write(&patch_a, ips(0, b"KAIZ")).unwrap();
    std::fs::write(&patch_b, ips(0, b"DEUT")).unwrap();

    // 1. Original (unpatched) creates and owns `Super Mario World.srm`.
    let orig_srm = s.roms().join("Super Mario World.srm");
    assert!(softpatch::set_selected_choice(&data_dir, &rom, Some(softpatch::CHOICE_NONE)));
    assert!(softpatch::active_patches(&data_dir, &rom).is_empty());
    let core_orig = Core::load_with_patches(&s.core, &rom, &s.dir, &s.roms(), &[], &[]).unwrap();
    assert_eq!(s.seen().data, b"BASE_ROM");
    assert_eq!(core_orig.sram_path(), orig_srm);
    drop(core_orig);
    assert_eq!(std::fs::read(&orig_srm).unwrap(), b"SAVED!!!");
    // Overwrite original save with a sentinel so we prove Patch A & Patch B never load or overwrite it.
    std::fs::write(&orig_srm, b"KEEP_ORG").unwrap();

    // 2. Patch A runs under its own deterministic key.
    let all = softpatch::find_all(&rom);
    let entry_a = all.iter().find(|e| e.label == "Kaizo").unwrap().clone();
    let entry_b = all.iter().find(|e| e.label == "German").unwrap().clone();
    assert!(softpatch::set_selected_choice(&data_dir, &rom, Some(&entry_a.id)));
    let files_a = softpatch::active_patches(&data_dir, &rom);
    assert_eq!(files_a, [patch_a.clone()]);
    let core_a = Core::load_with_patches(&s.core, &rom, &s.dir, &s.roms(), &[], &files_a).unwrap();
    assert_eq!(s.seen().data, b"KAIZ_ROM");
    let srm_a = core_a.sram_path().to_path_buf();
    assert_ne!(srm_a, orig_srm);
    drop(core_a);
    assert_eq!(std::fs::read(&srm_a).unwrap(), b"SAVED!!!");
    std::fs::write(&srm_a, b"KEEP_P_A").unwrap();
    assert_eq!(std::fs::read(&orig_srm).unwrap(), b"KEEP_ORG", "Patch A never overwrites Original");

    // 3. Patch B runs under a second distinct deterministic key.
    assert!(softpatch::set_selected_choice(&data_dir, &rom, Some(&entry_b.id)));
    let files_b = softpatch::active_patches(&data_dir, &rom);
    assert_eq!(files_b, [patch_b.clone()]);
    let core_b = Core::load_with_patches(&s.core, &rom, &s.dir, &s.roms(), &[], &files_b).unwrap();
    assert_eq!(s.seen().data, b"DEUT_ROM");
    let srm_b = core_b.sram_path().to_path_buf();
    assert_ne!(srm_b, orig_srm);
    assert_ne!(srm_b, srm_a, "Patch A and Patch B must never share SRAM");
    drop(core_b);
    assert_eq!(std::fs::read(&srm_b).unwrap(), b"SAVED!!!");
    assert_eq!(std::fs::read(&srm_a).unwrap(), b"KEEP_P_A", "Patch B never overwrites Patch A");
    assert_eq!(std::fs::read(&orig_srm).unwrap(), b"KEEP_ORG", "Patch B never overwrites Original");

    // 4. Continue state namespaces and marks are 100% isolated across Original, Patch A, and Patch B.
    let states_root = s.dir.join("states");
    let base_orig = pocket_ui::slots::apply_patch_key(states_root.join("snes").join("Super Mario World"), &[]);
    let base_a = pocket_ui::slots::apply_patch_key(states_root.join("snes").join("Super Mario World"), &files_a);
    let base_b = pocket_ui::slots::apply_patch_key(states_root.join("snes").join("Super Mario World"), &files_b);
    assert_ne!(base_orig, base_a);
    assert_ne!(base_orig, base_b);
    assert_ne!(base_a, base_b);
    std::fs::create_dir_all(base_orig.parent().unwrap()).unwrap();
    let auto_orig = pocket_ui::slots::auto_path(&base_orig);
    let auto_a = pocket_ui::slots::auto_path(&base_a);
    let auto_b = pocket_ui::slots::auto_path(&base_b);
    pocket_ui::state_file::lay_out(&auto_orig, b"orig-moment").unwrap();
    pocket_ui::state_file::lay_out(&auto_a, b"patch-a-moment").unwrap();
    pocket_ui::state_file::lay_out(&auto_b, b"patch-b-moment").unwrap();
    assert_eq!(pocket_ui::state_file::read(&auto_orig).unwrap(), b"orig-moment");
    assert_eq!(pocket_ui::state_file::read(&auto_a).unwrap(), b"patch-a-moment");
    assert_eq!(pocket_ui::state_file::read(&auto_b).unwrap(), b"patch-b-moment");

    // 5. `game_files::saves_of` finds Original + Patch A + Patch B saves for this ROM.
    let found_saves = pocket_ui::game_files::saves_of(&rom);
    assert!(found_saves.contains(&orig_srm));
    assert!(found_saves.contains(&srm_a));
    assert!(found_saves.contains(&srm_b));
}

#[test]
fn a_patch_for_another_version_stops_the_start_and_says_why() {
    let _l = lock();
    let s = Setup::new("refused", false);
    let rom = s.roms().join("Game.gb");
    std::fs::write(&rom, b"EUROPE").unwrap();
    // A BPS made for "USA!!!": its source checksum doesn't match this file.
    let mut p = b"BPS1".to_vec();
    p.extend_from_slice(&[0x80 | 6, 0x80 | 6, 0x80]);
    p.extend_from_slice(&crc32fast::hash(b"USA!!!").to_le_bytes());
    p.extend_from_slice(&crc32fast::hash(b"USA!!?").to_le_bytes());
    let own = crc32fast::hash(&p);
    p.extend_from_slice(&own.to_le_bytes());
    std::fs::write(s.roms().join("Game.bps"), p).unwrap();
    let err = s.load(&rom).err().expect("the game must not start unpatched");
    assert_eq!(err, softpatch::message(softpatch::Refusal::OtherVersion, "Game.bps"));
    assert!(err.starts_with("The patch Game.bps is for another version of the game."), "{err}");
    assert_eq!(s.seen().loads, 0, "the core never got the game");
    assert!(!pocket_ui::fallback::should_retry(false, pocket_ui::fallback::StartOutcome::NoFrame, false, Some(&err)), "nor RetroArch, which would start the original");
}

#[test]
fn pre_010_beside_rom_hack_keeps_sram_and_continue_across_upgrade() {
    let _l = lock();
    let s = Setup::new("pre-010-upgrade", false);
    let data = s.dir.join("data");
    let states = s.dir.join("states/snes");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&states).unwrap();

    // 0.9 fixture: ROM + beside-ROM patch + legacy Game.srm + legacy Continue state & Mark.
    let rom = s.roms().join("Chrono.sfc");
    let patch = s.roms().join("Chrono.ips");
    std::fs::write(&rom, b"ORIGINAL").unwrap();
    std::fs::write(&patch, ips(0, b"FANHACK!")).unwrap();
    let legacy_srm = s.roms().join("Chrono.srm");
    std::fs::write(&legacy_srm, b"HACKSAVE").unwrap();

    let legacy_base = states.join("Chrono");
    let legacy_auto = pocket_ui::slots::auto_path(&legacy_base);
    pocket_ui::state_file::lay_out(&legacy_auto, b"HACK_CONT").unwrap();
    let patches = softpatch::active_patches(&data, &rom);
    assert_eq!(patches, [patch.clone()]);
    let mark = pocket_ui::frozen::Mark::new_for_patches("pocket-core", "stub", &rom, &patches, None).unwrap();

    // Pre-0.10 migration runs before the core loads.
    let patched_base = pocket_ui::slots::apply_patch_key(legacy_base.clone(), &patches);
    let outcome = softpatch::migrate_legacy(&data, &rom, "stub", &patches, Some(&s.roms()), Some((&legacy_base, &patched_base)), Some(&mark));
    assert_eq!(outcome.saves_copied, 1);
    assert!(outcome.states_copied >= 1);

    // Core loads the patched game and reads the migrated SRAM (overwriting stub's blank "SAVED!!!" in RAM).
    let core = Core::load_with_patches(&s.core, &rom, &s.dir, &s.roms(), &[], &patches).unwrap();
    let patched_srm = core.sram_path().to_path_buf();
    assert_ne!(patched_srm, legacy_srm);
    drop(core);

    // The patched game kept the player's 0.9 hack save; the hack's files left the Original's place.
    assert_eq!(std::fs::read(&patched_srm).unwrap(), b"HACKSAVE", "patched start loaded the migrated 0.9 save");
    assert!(!legacy_srm.exists(), "the Original no longer finds the hack's save");
    assert_eq!(pocket_ui::state_file::read(&pocket_ui::slots::auto_path(&patched_base)).unwrap(), b"HACK_CONT");
    assert!(pocket_ui::state_file::read(&legacy_auto).is_err(), "nor the hack's Continue");

    // The Original starts with its own empty save and writes its own; the hack's stays as it was.
    let original = Core::load_with_patches(&s.core, &rom, &s.dir, &s.roms(), &[], &[]).unwrap();
    assert_eq!(original.sram_path(), legacy_srm.as_path());
    drop(original);
    assert_ne!(std::fs::read(&legacy_srm).ok().as_deref(), Some(&b"HACKSAVE"[..]), "the Original never loaded the hack's save");
    assert_eq!(std::fs::read(&patched_srm).unwrap(), b"HACKSAVE");
}
