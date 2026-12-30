//! The systems pocket-core can host besides the handhelds it started with: which libretro core plays
//! each ROCKNIX system, which BIOS files that needs, which pad it presents and which core options
//! differ from the core's own defaults.
//!
//! `verified` says whether a system has been played through on the device and measured against
//! RetroArch (see docs/HOST.md), or, for the systems added on 2026-10-23 (`VERIFIED_2026_10_23`), checked in the
//! virtual device with homebrew and self-made test ROMs and still to be confirmed on the Mini V2. pocket-ui only
//! routes verified systems to pocket-core (`host_core`, `route`); the others stay on their default emulator until
//! they have been checked.

use crate::fsutil;
use std::path::{Path, PathBuf};

/// PPSSPP's system files ([`prepare_ppsspp`]).
#[path = "psp_system.rs"]
pub mod psp_system;

/// ROCKNIX's BIOS folder, the system directory pocket-core gives the cores.
pub const BIOS_DIR: &str = "/storage/roms/bios";

/// The BIOS folder in use: `BIOS_DIR` on the handhelds. `POCKETUI_BIOS` moves it where there is no `/storage`
pub fn bios_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| bios_dir_from(std::env::var("POCKETUI_BIOS").ok().as_deref())).clone()
}

fn bios_dir_from(value: Option<&str>) -> PathBuf {
    match value.map(str::trim) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(BIOS_DIR),
    }
}

/// The games folders whose `bios` folders hold the BIOS (`set_games_roots`): Android's handheld view, which reads several.
static GAMES_ROOTS: std::sync::OnceLock<fn() -> Vec<PathBuf>> = std::sync::OnceLock::new();

/// Android's handheld view: the BIOS is in the `bios` folder (any case) of each games folder it reads (`ROMs` on internal
/// storage and on each card, the folders taken on the first start), as its player takes them (`android_handheld::bios_files`).
/// Without it the BIOS checks looked in `/storage/roms/bios`, which Android doesn't have, and said "missing" for every file.
pub fn set_games_roots(roots: fn() -> Vec<PathBuf>) {
    let _ = GAMES_ROOTS.set(roots);
}

/// The BIOS folders the checks look in (the Console page, Add games, Game check, a start that failed): [`bios_dir`], or on
/// Android the `bios` folder of each games folder ([`set_games_roots`], [`bios_dirs_in`]). Read again at most every 2 s: Add
/// games asks while it paints, and on Android a listing of shared storage costs a few milliseconds.
pub fn bios_dirs() -> Vec<PathBuf> {
    games_bios_dirs().unwrap_or_else(|| vec![bios_dir()])
}

#[cfg(test)]
thread_local! {
    static TEST_GAMES_ROOTS: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` on the current thread with configured games roots, as Android registers via [`set_games_roots`], without
/// mutating the process-wide `OnceLock` shared by other tests.
#[cfg(test)]
pub(crate) fn with_test_games_roots<T>(roots: Vec<PathBuf>, f: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_GAMES_ROOTS.with(|c| *c.borrow_mut() = None);
        }
    }
    TEST_GAMES_ROOTS.with(|c| *c.borrow_mut() = Some(roots));
    let _reset = Reset;
    f()
}

/// The configured games folders looked at now (`set_games_roots`), or None where `bios_dir` alone names the games
/// folder (Linux handhelds, or when `POCKETUI_BIOS` overrides it).
pub fn games_roots_now() -> Option<Vec<PathBuf>> {
    #[cfg(test)]
    if let Some(roots) = TEST_GAMES_ROOTS.with(|c| c.borrow().clone()) {
        return (!bios_moved()).then_some(roots);
    }
    GAMES_ROOTS.get().filter(|_| !bios_moved()).map(|roots| roots())
}

/// [`games_bios_dirs`] looked at now, not from the 2 s memory: Game check, which a player starts right after copying files.
pub fn games_bios_dirs_now() -> Option<Vec<PathBuf>> {
    games_roots_now().map(|roots| bios_dirs_in(&roots))
}

/// [`bios_dirs`] when the games folders say where the BIOS is ([`set_games_roots`]); None where `bios_dir` alone does.
pub fn games_bios_dirs() -> Option<Vec<PathBuf>> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static SEEN: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);
    let roots = GAMES_ROOTS.get().filter(|_| !bios_moved())?;
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, dirs)) = seen.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(2)) {
        return Some(dirs.clone());
    }
    let dirs = bios_dirs_in(&roots());
    *seen = Some((Instant::now(), dirs.clone()));
    Some(dirs)
}

/// The `bios` folder of each of `roots`, in their order, whatever its case (`BIOS`, `Bios`: a card set up on a computer); the
/// first root's `bios` while none has one yet (so a message still names where it goes), `bios_dir` without any root.
pub fn bios_dirs_in(roots: &[PathBuf]) -> Vec<PathBuf> {
    let found: Vec<PathBuf> = roots.iter().filter_map(|r| child_dir_ci(r, "bios")).collect();
    if !found.is_empty() {
        return found;
    }
    vec![roots.first().map_or_else(bios_dir, |r| r.join("bios"))]
}

/// The folder `name` in `dir` in any case, the exact name first.
fn child_dir_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_dir() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// Whether the launcher moved the BIOS folder (`POCKETUI_BIOS`): checks that otherwise look beside the
/// games (`<roms>/bios` on a card) then look in `bios_dir()` instead.
pub fn bios_moved() -> bool {
    std::env::var("POCKETUI_BIOS").ok().as_deref().map(str::trim).is_some_and(|v| !v.is_empty())
}

/// Whether Android's player reads the BIOS (`set_games_roots`): it takes a file under any name of
/// `document_library::bios_file` and only at its exact size, so the checks count the same files.
fn player_reads_bios() -> bool {
    #[cfg(test)]
    if TEST_GAMES_ROOTS.with(|c| c.borrow().is_some()) {
        return true;
    }
    GAMES_ROOTS.get().is_some()
}

/// The files in the BIOS folder `dir` that stand for the BIOS `name`, whatever their size ([`bios_fits`]): `name` itself,
/// for Android's player its other names too. Shared storage finds a name in any case by itself; the placeholders of a
/// folder read through Android (`android_handheld::picked`) lie in the app's own storage, which doesn't, so they are listed.
pub(crate) fn bios_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    use crate::document_library::{bios_aliases, bios_file};
    if player_reads_bios() && bios_file(name).is_some() && crate::android_handheld::picked::is_placeholder(dir) {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter(|e| bios_file(&e.file_name().to_string_lossy()).is_some_and(|b| b.1 == name))
            .map(|e| e.path()).filter(|p| p.is_file()).collect();
        found.sort();
        return found;
    }
    let others = if player_reads_bios() { bios_aliases(name) } else { &[] };
    std::iter::once(&name).chain(others).map(|n| dir.join(n)).filter(|p| p.is_file()).collect()
}

/// Whether the start takes `path` as the BIOS `name`: Android's player only at its exact size, the others by its name.
pub(crate) fn bios_fits(path: &Path, name: &str) -> bool {
    let size = crate::document_library::bios_file(name).filter(|_| player_reads_bios()).map(|b| b.2 as u64);
    size.is_none_or(|size| path.metadata().is_ok_and(|m| m.len() == size))
}

/// One BIOS requirement: any one of `files` (in the bios folder) satisfies it.
pub struct Bios {
    pub label: &'static str,
    pub files: &'static [&'static str],
    /// The core also finds the file beside the games (FBNeo's neogeo.zip in roms/neogeo or the game's own folder).
    pub beside_games: bool,
}

impl Bios {
    /// The first of `files` in `bios_dir`, or beside the games in one of `folders` when the core looks there too.
    pub fn found(&self, bios_dir: &Path, folders: &[PathBuf]) -> Option<&'static str> {
        self.found_in(std::slice::from_ref(&bios_dir.to_path_buf()), folders)
    }

    /// [`found`](Self::found) in any of `bios_dirs` (Android's, one per games folder: `bios_dirs`).
    pub fn found_in(&self, bios_dirs: &[PathBuf], folders: &[PathBuf]) -> Option<&'static str> {
        self.files.iter().copied().find(|f| {
            bios_dirs.iter().any(|d| bios_candidates(d, f).iter().any(|p| bios_fits(p, f)))
                || self.beside_games
                    && Path::new(f).file_name().is_some_and(|name| folders.iter().any(|d| d.join(name).is_file()))
        })
    }
}

pub struct HostSystem {
    /// ROCKNIX system names that share this core and setup (they are also the ROM folder names).
    pub names: &'static [&'static str],
    /// libretro core, `<core>_libretro.so` in /usr/lib/libretro.
    pub core: &'static str,
    /// BIOS files the game cannot start without.
    pub bios: &'static [Bios],
    /// DualShock-style pad: the sticks go to the core. Otherwise the left stick acts as the D-pad.
    pub analog: bool,
    /// Core options that differ from the core's own defaults.
    pub options: &'static [(&'static str, &'static str)],
    /// Extension of the battery save next to the ROM: RetroArch's `srm`, or the default emulator's where
    /// that differs, so switching between the two keeps the save (standalone melonDS: `.sav`).
    pub save_ext: &'static str,
    pub verified: bool,
    /// The system's default emulator plays it without the BIOS (standalone YabaSanshiro's HLE BIOS): with
    /// the BIOS missing, pocket-ui leaves the game there (`route`) instead of showing the BIOS message.
    pub default_without_bios: bool,
    /// The console's button names by RetroPad id (what the Mini V2 button of that id presses), for the pause
    /// menu's Controls page when the core names none (`controls::targets_for`). Empty: the standard names.
    pub buttons: &'static [(u8, &'static str)],
    /// What the pause menu says instead of saving, for a core without save states (ScummVM: the game's own saves).
    pub no_states: Option<&'static str>,
    /// The core's state size grows while a game runs and it reads its own length, without saying so
    /// (SET_SERIALIZATION_QUIRKS): a saved state shorter than the size now is fine (DOSBox Pure).
    pub states_vary: bool,
    /// Extensions of the files pocket-core takes; the others the shelf lists stay with the default emulator
    /// (ROCKNIX's `.sh` scripts in ScummVM's list). Empty: all of them.
    pub exts: &'static [&'static str],
    /// Extensions the shelf lists besides es_systems.cfg's (DOSBox Pure's zips, which ROCKNIX leaves out).
    pub extra_exts: &'static [&'static str],
    /// Folders that are games: DOS games unpacked into a folder, ScummVM games not scanned by ROCKNIX yet.
    pub folders: Folders,
    /// The system's default emulator is a program the user adds (the official PICO-8): while it is there
    /// pocket-ui leaves the game with it (`route`), otherwise `Official::otherwise` stands in as the default.
    pub official: Option<Official>,
}

/// Where a system's game folders are (`HostSystem::folders`).
pub enum Folders {
    No,
    /// Folders in the system's ROM folder (roms/pc).
    Here,
    /// Folders in this folder of `/storage/roms` (ScummVM's list lives in /storage/.config, its games in roms/scummvm).
    Under(&'static str),
}

/// A default emulator the user installs (`HostSystem::official`).
pub struct Official {
    /// Whether it is installed, given `/storage/roms`.
    pub installed: fn(&Path) -> bool,
    /// The emulator and core (as in es_systems.cfg) that stand in for it when it isn't.
    pub otherwise: (&'static str, &'static str),
}

const NO_BIOS: &[Bios] = &[];
const NO_OPTS: &[(&str, &str)] = &[];

const SEGA_CD_BIOS: &[Bios] = &[Bios {
    label: "Sega CD",
    files: &["bios_CD_U.bin", "bios_CD_E.bin", "bios_CD_J.bin"],
    beside_games: false,
}];
const PCE_CD_BIOS: &[Bios] = &[Bios {
    label: "PC Engine CD",
    files: &["syscard3.pce", "syscard2.pce", "syscard1.pce", "gexpress.pce"],
    beside_games: false,
}];

const SATURN_BIOS: &[Bios] = &[Bios {
    label: "Saturn",
    files: &["saturn_bios.bin", "sega_101.bin", "mpr-17933.bin"],
    beside_games: false,
}];

/// Nestopia reads the Disk System's BIOS from roms/bios itself (its info file: `disksys.rom`, md5
/// ca30b50f880eb660a320674ed365ef7a); without it no disk boots, in RetroArch either.
const FDS_BIOS: &[Bios] = &[Bios {
    label: "Famicom Disk System",
    files: &["disksys.rom"],
    beside_games: false,
}];

/// Flycast reads the arcade BIOS sets (MAME's zips) from `bios/dc`, the folder ROCKNIX's standalone Flycast uses as
/// its data folder too (start_flycast.sh links roms/dreamcast/data to it). NAOMI 2 games want naomi2.zip; a few
/// boards have their own set as well (hod2bios.zip, f355bios.zip, airlbios.zip), which Flycast names when it is missing.
const NAOMI_BIOS: &[Bios] = &[Bios {
    label: "NAOMI",
    files: &["dc/naomi.zip", "dc/naomi2.zip"],
    beside_games: false,
}];
/// FBNeo's Neo Geo games need the console's BIOS set, which FBNeo looks for in the system directory (also its `fbneo`
/// folder) and in the game's own folder, so a player's roms/neogeo/neogeo.zip counts (20.11.2026: without it the notice
/// said "damaged, or needs a BIOS" and named no file).
const NEOGEO_BIOS: &[Bios] = &[Bios {
    label: "Neo Geo",
    files: &["neogeo.zip", "fbneo/neogeo.zip"],
    beside_games: true,
}];
const ATOMISWAVE_BIOS: &[Bios] = &[Bios {
    label: "Atomiswave",
    files: &["dc/awbios.zip"],
    beside_games: false,
}];

/// The Saturn pad as yabasanshiro lays it on the RetroPad (RetroArch's layout too): bottom row A B C on
/// B, A, L1; top row X Y Z on Y, X, R1; the shoulder buttons L and R on L2 / R2.
const SATURN_PAD: &[(u8, &str)] = &[(0, "A"), (8, "B"), (10, "C"), (1, "X"), (9, "Y"), (11, "Z"), (12, "L"), (13, "R"), (3, "Start")];

const fn system(names: &'static [&'static str], core: &'static str, bios: &'static [Bios], analog: bool, verified: bool) -> HostSystem {
    HostSystem {
        names,
        core,
        bios,
        analog,
        options: NO_OPTS,
        save_ext: "srm",
        verified,
        default_without_bios: false,
        buttons: &[],
        no_states: None,
        states_vary: false,
        exts: &[],
        extra_exts: &[],
        folders: Folders::No,
        official: None,
    }
}

pub const SYSTEMS: &[HostSystem] = &[
    // Played on the device with a real game (Old Towers, Mega Drive homebrew) and measured.
    system(
        &["megadrive", "megadrive-japan", "genesis", "genh", "megadriveh"],
        "genesis_plus_gx",
        NO_BIOS,
        false,
        true,
    ),
    // ROCKNIX's default core for these is gearsystem. Checked with a self-made test ROM (scripts/testroms.py).
    system(&["mastersystem", "gamegear", "ggh", "sg-1000"], "gearsystem", NO_BIOS, false, true),
    // Needs a Sega CD BIOS (bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin); missing BIOS shows a clear message.
    system(&["segacd", "megacd", "megacdjp"], "genesis_plus_gx", SEGA_CD_BIOS, false, true),
    system(&["sega32x"], "picodrive", NO_BIOS, false, false),
    // Real games: Reflectron and Santatlantean.
    system(&["pcengine", "tg16"], "beetle_pce_fast", NO_BIOS, false, true),
    system(&["pcenginecd", "tg16cd"], "beetle_pce_fast", PCE_CD_BIOS, false, false),
    system(&["ngp", "ngpc"], "beetle_ngp", NO_BIOS, false, false),
    // Self-made test ROM.
    system(&["wonderswan", "wonderswancolor"], "beetle_wswan", NO_BIOS, false, true),
    system(&["atarilynx"], "handy", NO_BIOS, false, false),
    // Self-made test ROM.
    system(&["atari2600"], "stella", NO_BIOS, false, true),
    system(&["atari7800"], "prosystem", NO_BIOS, false, false),
    system(&["pokemini"], "pokemini", NO_BIOS, false, false),
    // Real game (Crash Bandicoot 2, PAL). DualShock pad.
    system(&["psx"], "pcsx_rearmed", NO_BIOS, true, true),
    system(&["neogeo"], "fbneo", NEOGEO_BIOS, false, false),
    system(&["cps1", "cps2", "cps3", "fbn", "fbneo"], "fbneo", NO_BIOS, false, false),
    // 3D and dual-screen systems, measured against ROCKNIX's default emulator (docs/HOST.md).
    // N64 (default RetroArch): Mario Kart 64, less CPU and steadier frames than RetroArch.
    system(&["n64"], "mupen64plus_next", NO_BIOS, true, true),
    // PSP (default standalone PPSSPP, Vulkan): Bomberman, same CPU, 60 fps either way. Both use roms/psp as
    // the memory stick, so game saves are shared.
    system(&["psp"], "ppsspp", NO_BIOS, true, true),
    // Dreamcast (default standalone Flycast, Vulkan): Sonic Adventure 2, same CPU, far steadier frames.
    // Boots without bios/dc/dc_boot.bin too (Flycast's HLE BIOS). Memory cards shared (vfs.rs).
    system(&["dreamcast"], "flycast", NO_BIOS, true, true),
    // NDS (default standalone melonDS): New Super Mario Bros., a third less CPU, both screens stacked
    // and larger. Touch: right stick moves the pointer, R2 touches. Saves as melonDS's `.sav`.
    HostSystem {
        save_ext: "sav",
        ..system(&["nds"], "melondsds", NO_BIOS, false, true)
    },
    // Saturn (default standalone YabaSanshiro): yabasanshiro, the same emulator as a libretro core. Checked with
    // Twelve Snakes (homebrew) in HLE mode, as there is no Saturn BIOS on the device (docs/HOST.md). The core
    // refuses to start without a BIOS file; without one the game stays on the standalone emulator (`route`).
    HostSystem {
        default_without_bios: true,
        buttons: SATURN_PAD,
        ..system(&["saturn"], "yabasanshiro", SATURN_BIOS, false, true)
    },
    // DOS (default RetroArch with the same core). Folders and zips are games too; the touch screen is DOSBox
    // Pure's touchpad (drag moves, tap clicks), L3 its on-screen keyboard (docs/HOST.md "DOS, ScummVM, PICO-8, TIC-80").
    HostSystem {
        options: DOS_OPTS,
        extra_exts: &["zip"],
        folders: Folders::Here,
        states_vary: true,
        ..system(&["pc"], "dosbox_pure", NO_BIOS, false, true)
    },
    // ScummVM (default standalone ScummVM). ROCKNIX's list is /storage/.config/scummvm/games, written by its
    // "Scan ScummVM Games" tool; folders in roms/scummvm play without the scan. The core has no save states.
    HostSystem {
        options: SCUMMVM_OPTS,
        no_states: Some("No save states for ScummVM: START opens its own Save and Load"),
        exts: &["scummvm", "svm"],
        folders: Folders::Under("scummvm"),
        ..system(&["scummvm"], "scummvm", NO_BIOS, false, true)
    },
    // PICO-8: fake08, unless the official PICO-8 is in roms/pico-8 (ROCKNIX's start_pico8.sh then, as before).
    // ROCKNIX's fake08 writes its states without the cart's Lua state (its size field is 0, any cart): a load puts
    // the PICO-8 memory back and nothing of the game. So no slots and no resume, as for TIC-80.
    HostSystem {
        official: Some(Official {
            installed: pico8_installed,
            otherwise: ("retroarch", "fake08"),
        }),
        no_states: Some("No save states for PICO-8: carts keep their own saves"),
        ..system(&["pico-8"], "fake08", NO_BIOS, false, true)
    },
    // TIC-80 (default RetroArch with the same core).
    // Its states hold only the cart's 1 KB of persistent memory, not the game: a load changes nothing on screen.
    // So no slots and no resume (docs/HOST.md); a game's own saves are that memory.
    HostSystem {
        options: TIC80_OPTS,
        no_states: Some("No save states for TIC-80: games keep their own saves"),
        ..system(&["tic-80"], "tic80", NO_BIOS, false, true)
    },
    // NEC PC-98 (Neko Project II Kai): games keep their own disk/HDD saves; no save-state menu or resume states.
    // Kept unverified on ROCKNIX so ROCKNIX routing stays unchanged; Brick and BaseOS route via brick_profile.
    HostSystem {
        no_states: Some(crate::state_policy::NP2KAI_NO_STATES),
        ..system(&["pc-9800", "pc98"], "np2kai", NO_BIOS, false, false)
    },
    // ROCKNIX's second folders for the consoles of main.rs `HOST_CORES` (Famicom, the "hacks" folders, Super Famicom,
    // GBA Video): the same default core, so the same setup as roms/nes, roms/snes, roms/gb and roms/gba.
    system(&["famicom", "nesh"], "nestopia", NO_BIOS, false, VERIFIED_2026_10_23),
    system(&["sfc", "snesh"], "snes9x", NO_BIOS, false, VERIFIED_2026_10_23),
    system(&["gbh", "gbch"], "gambatte", NO_BIOS, false, VERIFIED_2026_10_23),
    system(&["gbah", "gbav"], "mgba", NO_BIOS, false, VERIFIED_2026_10_23),
    // Famicom Disk System (default RetroArch with the same core): Nestopia, as for the NES, with disksys.rom. Its input
    // descriptors name L1 "(FDS) Disk Side Change" and R1 "(FDS) Eject Disk". Its states vary in size like the NES's
    // (`core_states_vary`).
    system(&["fds"], "nestopia", FDS_BIOS, false, VERIFIED_2026_10_23),
    // SuperGrafx (default RetroArch with the same core): HuCards (.pce, .sgx). CD games (.cue, .ccd, .chd) need a
    // System Card and stay with RetroArch, like roms/pcenginecd.
    HostSystem {
        exts: &["pce", "sgx", "zip"],
        ..system(&["supergrafx"], "beetle_supergrafx", NO_BIOS, false, VERIFIED_2026_10_23)
    },
    // Virtual Boy (default RetroArch with the same core): one eye's picture in red on black, the core's default
    // (`vb_3dmode` anaglyph without a colour preset). The right stick works the right D-pad (`VB_OPTS`).
    HostSystem {
        options: VB_OPTS,
        ..system(&["virtualboy"], "beetle_vb", NO_BIOS, false, VERIFIED_2026_10_23)
    },
    // NAOMI and Atomiswave (default standalone Flycast): the Dreamcast's core, with MAME's BIOS sets in bios/dc. Not
    // verified: no BIOS here to boot one (docs/HOST.md "NAOMI and Atomiswave"); POCKET_UI_HOST_ALL=1 routes them.
    system(&["naomi"], "flycast", NAOMI_BIOS, true, false),
    system(&["atomiswave"], "flycast", ATOMISWAVE_BIOS, true, false),
];

/// The systems checked in the virtual device on 2026-10-23 (docs/HOST.md "More systems"). One switch so that a
/// finding on the Mini V2 can send them all back to their default emulator at once.
const VERIFIED_2026_10_23: bool = true;

/// Virtual Boy: the right stick works the right D-pad (otherwise on L2 / R2 / L3 / R3, beetle_vb's layout).
const VB_OPTS: &[(&str, &str)] = &[("vb_right_analog_to_digital", "enabled")];

/// DOSBox Pure: the touch screen as a touchpad (drag to move, tap to click, two-finger tap right-clicks), L3 opens
/// the on-screen keyboard (its menu for disks and the pad mapper is a tab away), 4:3 as a CRT showed it.
const DOS_OPTS: &[(&str, &str)] = &[
    ("dosbox_pure_mouse_input", "pad"),
    ("dosbox_pure_on_screen_keyboard", "keyboard"),
    ("dosbox_pure_aspect_correction", "true"),
];

/// ScummVM: a tap moves the cursor there and clicks; A (right) clicks, B (bottom) right-clicks, L1 skips a line of
/// dialogue ("."). The core's own layout otherwise: sticks and D-pad move the cursor, X F5 (game menu), Y Escape,
/// Select its keyboard, Start ScummVM's menu (save, load), R1 right click, R2 slow cursor.
const SCUMMVM_OPTS: &[(&str, &str)] = &[
    ("scummvm_pointer_device", "pointer"),
    ("scummvm_mapper_a", "RETROKE_LEFT_BUTTON"),
    ("scummvm_mapper_b", "RETROKE_RIGHT_BUTTON"),
    ("scummvm_mapper_l", "RETROK_PERIOD"),
];

/// TIC-80: the touch screen is its mouse (absolute), not the relative mouse the core reads by default.
const TIC80_OPTS: &[(&str, &str)] = &[("tic80_pointer_device", "touchscreen")];

/// ROCKNIX's start_pico8.sh runs `roms/pico-8/aarch64/pico8_64` when that folder exists, else `roms/pico-8/pico8_64`.
/// An empty `aarch64` folder beside a `pico8_64` one level up counts as installed: [`pico8_tidy`] takes the empty folder
/// away before the start, so start_pico8.sh finds the program (25.11.2026: the empty folder hid it, carts quietly went
/// to FAKE-08). A folder with files but without the program keeps start_pico8.sh's reading: not installed.
fn pico8_installed(roms: &Path) -> bool {
    for folder in ["pico-8", "pico8"] {
        let dir = roms.join(folder);
        let arch = dir.join("aarch64");
        if arch.join("pico8_64").is_file() {
            return true;
        }
        if (!arch.is_dir() || dir_is_empty(&arch)) && dir.join("pico8_64").is_file() {
            return true;
        }
    }
    false
}

fn dir_is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none())
}

/// Before the official PICO-8 starts (start_pico8.sh): an empty `roms/pico-8/aarch64` that would send the script to a
/// program that isn't there, while `pico8_64` sits one level up, is removed (only an empty folder: `remove_dir`).
pub fn pico8_tidy(roms: &Path) {
    let dir = roms.join("pico-8");
    let arch = dir.join("aarch64");
    if arch.is_dir() && dir_is_empty(&arch) && dir.join("pico8_64").is_file() {
        match std::fs::remove_dir(&arch) {
            Ok(()) => println!("pico-8: removed the empty {} so start_pico8.sh finds {}", arch.display(), dir.join("pico8_64").display()),
            Err(e) => eprintln!("pico-8: {}: {e}", arch.display()),
        }
    }
}

/// Cores whose state size changes while a game runs, wherever pocket-ui routes them (the HOST_CORES systems such as
/// GBA have no `HostSystem`). mGBA measures `retro_serialize_size` by writing a state, and the save data in it grows
/// once the game touches it: a resume state written at quit was refused at the next start as "wrong size (430144 of
/// 528448 bytes)" (F-Zero: Maximum Velocity on the device, 2026-10-23), so GBA games never resumed. mGBA reads
/// states through a memory file of the given length, so a shorter one is safe to hand over.
/// Nestopia's states are 9 bytes longer or shorter from one moment to the next (NES and Disk System alike): the
/// state written at quit was refused as "wrong size (46370 of 46379 bytes)" at the next start in one of two runs
/// (Nova the Squirrel, virtual device, 2026-10-23; FDS: 177462 of 177471). Nestopia reads a state from a stream of
/// the given length, so a shorter one is safe too.
pub fn core_states_vary(core_id: &str) -> bool {
    crate::state_policy::core_states_vary(core_id)
}

/// Flycast's state size moves while a game runs: 53217183 bytes right after the start, 36439543 in the state written at
/// quit (Virtua Tennis 2, 2026-11-03), so the quit moment and every slot were refused as "wrong size" (since 0.1.0). Its
/// states are handed over padded with zeros to the size now (`Core::pad_short_states`), but only from this many bytes:
/// real Flycast states are tens of MB. The minimum and the check of a RASTATE container's section lengths protect memory;
/// they do not tell a cut-off state, another game's or a damaged one from a good one (Flycast's own header decides).
/// Defined in `state_policy`, which Android builds too.
pub use crate::state_policy::PADDED_STATE_MIN;

pub fn core_pads_short_states(core_id: &str) -> bool {
    crate::state_policy::core_pads_short_states(core_id)
}

/// The systems pocket-core started with (the handhelds and the two Nintendo home consoles) and their cores: pocket-ui's
/// `HOST_CORES` (src/main.rs) is this list.
pub const HANDHELD_CORES: &[(&str, &str)] = &[("gb", "gambatte"), ("gbc", "gambatte"), ("gba", "mgba"), ("nes", "nestopia"), ("snes", "snes9x")];

/// Every core pocket-ui starts games with on pocket-core (`HANDHELD_CORES` and the verified `SYSTEMS`), each with the
/// systems it plays: what an OS update must still have (`os_compat`).
pub fn routed_cores() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut out: Vec<(&'static str, Vec<&'static str>)> = Vec::new();
    let all = HANDHELD_CORES.iter().map(|(s, c)| (*c, vec![*s])).chain(SYSTEMS.iter().filter(|s| s.verified).map(|s| (s.core, s.names.to_vec())));
    for (core, systems) in all {
        match out.iter_mut().find(|(c, _)| *c == core) {
            Some((_, have)) => have.extend(systems.into_iter().filter(|s| !have.contains(s)).collect::<Vec<_>>()),
            None => out.push((core, systems)),
        }
    }
    out
}

/// The setup for a ROCKNIX system, verified or not.
pub fn find(system: &str) -> Option<&'static HostSystem> {
    SYSTEMS.iter().find(|s| s.names.contains(&system))
}

/// The core pocket-ui should launch a system with in pocket-core, if the system has been verified.
/// POCKET_UI_HOST_ALL=1 (testing) also routes the systems that are wired but not verified yet.
pub fn host_core(system: &str) -> Option<&'static str> {
    let all = std::env::var_os("POCKET_UI_HOST_ALL").is_some();
    find(system).filter(|s| s.verified || all).map(|s| s.core)
}

/// `host_core`, except for a system whose default emulator does without the BIOS that pocket-core's core
/// needs: with that BIOS missing from `bios_dir` the game stays on the default emulator.
/// The official PICO-8 in `roms/pico-8` keeps its games as well (`HostSystem::official`). `bios_dir` is `<roms>/bios`.
pub fn route(system: &str, bios_dir: &Path) -> Option<&'static str> {
    route_for(system, bios_dir, crate::device::current().model)
}

/// `route` on `model`.
pub fn route_for(system: &str, bios_dir: &Path, model: Option<crate::device::Model>) -> Option<&'static str> {
    route_for_host(system, bios_dir, model, crate::card_host::here())
}

/// `route_for` with an explicit `card_host::here` (pure for tests). BaseOS and PaperPlaneOS run all bundled ARM64
/// cores through `pocket-core` rather than delegating N64 and Dreamcast to ROCKNIX standalones.
pub fn route_for_host(system: &str, bios_dir: &Path, model: Option<crate::device::Model>, card_host: bool) -> Option<&'static str> {
    if two_screens_rocknix_first(system, model) {
        return None;
    }
    // Nintendo DS: the same core Runs on starts without a choice (`ds::default_for_model`: DSperate on the small chips and the
    // handhelds that draw its 3D at 2x, melonDS DS elsewhere).
    if system == "nds" {
        return Some(crate::ds::default_for_model(model));
    }
    route_on(system, bios_dir, model.is_some_and(|m| m.small_chip()) && !card_host)
}

/// Systems a two-screen handheld (`Model::two_screens`, the RG DS Plus) starts with ROCKNIX's own emulator: DS, whose
/// DraStic lays one window over both screens as from ROCKNIX's menu (`spans_both_screens`). pocket-core's DS core draws
/// both DS screens into its one window on the upper panel.
pub const TWO_SCREENS_STAY_ON_ROCKNIX: &[&str] = &["nds"];

/// `system` starts with ROCKNIX's own emulator first on `model` because it has two screens (`TWO_SCREENS_STAY_ON_ROCKNIX`):
/// the launch resolver's `rocknix_first` (`app_emu_choice::inputs_for`), the same rule as `route_for`.
pub fn two_screens_rocknix_first(system: &str, model: Option<crate::device::Model>) -> bool {
    model.is_some_and(|m| m.two_screens()) && TWO_SCREENS_STAY_ON_ROCKNIX.contains(&system)
}

/// DraStic's window (ROCKNIX's sway rule `for_window [app_id="drastic"]` in 111-sway-init).
pub const DRASTIC_APP_ID: &str = "drastic";

/// A game whose emulator lays one window over both screens of a two-screen handheld (`Model::two_screens`), the way
/// ROCKNIX's own menu starts it: DraStic (libdrastouch sizes its window to both outputs, 111-sway-init powers the
/// lower one on and maps the touch screen), or RetroArch with a DS core (ROCKNIX's vertical-check floats it over the
/// two stacked outputs). pocket-ui must leave that window as it is: made fullscreen, it squeezes both DS screens onto
/// the upper panel. Everything else, and every game on a one-screen handheld, opens fullscreen as before.
pub fn spans_both_screens(two_screens: bool, system: &str, emulator: &str, core: &str) -> bool {
    two_screens
        && matches!(system, "nds" | "ndsiware")
        && match emulator {
            "drastic" => true,
            // vertical-check's list: `melonds*|desmume`.
            "retroarch" => core.starts_with("melonds") || core == "desmume",
            _ => false,
        }
}

/// Systems whose pocket-core cores are far heavier than an H700's four Cortex-A53 allow (docs/DEVICES.md): on those
/// handhelds they retain the system's own emulators, as an unverified system does.
/// DS uses the bundled lighter core on these devices. PSP left the list for 0.8.1 (29.11.2026, PSP built in on every
/// handheld): the core is the same PPSSPP as ROCKNIX's standalone one, in every ROCKNIX image (scripts/release-routes.json), and
/// on the TrimUI Brick's A133P (four Cortex-A53 at 1.8 GHz, the H700's class) it holds GTA: Chinatown Wars at its full 30 fps
/// with 8.9 ms core time a frame (docs/TRIMUI-BRICK-CORES.md). Standalone PPSSPP stays in Runs on.
pub const H700_STAYS_ON_ROCKNIX: &[&str] = &["n64", "dreamcast"];

/// Systems the RK3326 handhelds (R36S: four Cortex-A35, the slowest chip) start with ROCKNIX's own emulator by default,
/// with pocket-core still a choice in Runs on (`emu_choice::Ctx::rocknix_first`). PSP (0.8.1, 30.11.2026): built in
/// is measured on the A133P (the H700's class), not yet on an A35, so the R36S keeps standalone PPSSPP (with pocket-ui's
/// Options page) until it is measured there (docs/DEVICE-TESTS.md "PSP on an H700").
pub const RK3326_STAYS_ON_ROCKNIX: &[&str] = &["psp"];

/// ROCKNIX's default comes before pocket-core for `system` on this handheld when nobody chose (`rocknix_first_on`).
/// dArkOS plays everything in pocket-core (`darkos_port`).
pub fn rocknix_first(system: &str) -> bool {
    !crate::device::darkos_port() && rocknix_first_on(system, crate::device::current().model)
}

/// `rocknix_first` on `model`: the RK3326's `RK3326_STAYS_ON_ROCKNIX`.
pub fn rocknix_first_on(system: &str, model: Option<crate::device::Model>) -> bool {
    model.is_some_and(|m| m.is_rk3326()) && RK3326_STAYS_ON_ROCKNIX.contains(&system)
}

/// The PSP memory stick on ROCKNIX: standalone PPSSPP's, `<roms>/psp` (`PSP/SAVEDATA` there), for every PSP game, so an
/// in-game save made in one emulator continues in the other. pocket-core used to take the game's own folder, which differs
/// for a game in a subfolder (`roms/psp/Lumines/`) or on a read-only ArkOS card in TF2 (`/storage/games-external/psp`;
/// When the small chips left standalone PPSSPP). None (the game's folder stays the memory stick):
/// the game is in `<roms>/psp` itself, pocket-core already saved in the game's folder before 0.8.1 (a writable `PSP/SAVEDATA`
/// with something in it; PPSSPP makes the empty folder at every start), or there is no `<roms>/psp`. `bios_dir` is `<roms>/bios`.
pub fn psp_memory_stick(rom: &Path, bios_dir: &Path) -> Option<PathBuf> {
    let parent = rom.parent()?;
    let stick = roms_of(bios_dir).join("psp");
    // Old saves beside the game only count where they can still be written (not on the read-only ArkOS card).
    let saves = parent.join("PSP/SAVEDATA");
    let own_saves = std::fs::read_dir(&saves).is_ok_and(|mut d| d.next().is_some()) && crate::game_files::folder_writable(&saves);
    (parent != stick && !own_saves && stick.is_dir()).then_some(stick)
}

/// `route` for an H700 handheld or the RG DS Plus (`h700`, `Model::small_chip`) or any other device.
pub fn route_on(system: &str, bios_dir: &Path, h700: bool) -> Option<&'static str> {
    if system=="nds"&&h700 {return Some("dsperate");}
    if h700 && H700_STAYS_ON_ROCKNIX.contains(&system) {
        return None;
    }
    let core = host_core(system)?;
    let s = find(system)?;
    let without_bios = s.default_without_bios && s.missing_bios(bios_dir).is_some();
    let official = s.official.as_ref().is_some_and(|o| (o.installed)(roms_of(bios_dir)));
    (!without_bios && !official).then_some(core)
}

/// `/storage/roms` for its bios folder.
fn roms_of(bios_dir: &Path) -> &Path {
    bios_dir.parent().unwrap_or(bios_dir)
}

/// The emulator and core that play a game pocket-core doesn't (or can't), when es_systems.cfg's default can't:
/// without the official PICO-8, start_pico8.sh has nothing to start, so RetroArch's fake08 does; Xbox games go to hakuX
/// even when its core still needs to be installed. None: the default.
pub fn default_emulator(system: &str, bios_dir: &Path) -> Option<(&'static str, &'static str)> {
    // Xbox uses hakuX by default. Launch preparation checks whether it is installed.
    if system == "xbox" {
        return Some(("hakux", "hakux"));
    }
    let o = find(system)?.official.as_ref()?;
    (!(o.installed)(roms_of(bios_dir))).then_some(o.otherwise)
}

/// What pocket-core hands the core for `rom`. ROCKNIX's ScummVM list holds standalone ScummVM's arguments
/// (`--path="/storage/roms/scummvm/FOTAQ" queen`, see start_scummvm.sh), which the libretro core can't read:
/// it gets the game folder, where it finds the game itself. Everything else goes as it is.
pub fn content_path(system: &str, rom: &Path) -> std::path::PathBuf {
    if system == "scummvm" && rom.is_file() {
        if let Some(dir) = std::fs::read_to_string(rom).ok().as_deref().and_then(scummvm_path) {
            return dir.into();
        }
    }
    rom.to_path_buf()
}

/// The `--path="..."` of a ROCKNIX `.scummvm` file.
fn scummvm_path(text: &str) -> Option<&str> {
    let rest = &text[text.find("--path=")? + 7..];
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => rest.split_whitespace().next(),
    }
    .filter(|p| !p.is_empty())
}

/// Where standalone ScummVM keeps its saves on ROCKNIX (its default, `$HOME/.local/share/scummvm/saves`; ROCKNIX's
/// scummvm.ini sets none). The core saves there too, so a game saved in one continues in the other.
pub const SCUMMVM_SAVES: &str = "/storage/.local/share/scummvm/saves";
/// ROCKNIX's ScummVM data: engine files (BASS's sky.cpt, the virtual keyboard) and the GUI themes.
const SCUMMVM_DATA: &str = "/usr/share/scummvm";

/// The ScummVM core reads `scummvm.ini` from the BIOS folder and looks for its engine data only in
/// `bios/scummvm/extra`, which ROCKNIX doesn't have. Returns the ini with `extrapath` and `themepath` pointing at
/// ROCKNIX's copy and `savepath` at standalone ScummVM's saves wherever they are missing or name no folder that
/// `exists`; None when nothing needs changing. Other keys and the game sections are kept as they are.
pub fn scummvm_ini(text: &str, exists: impl Fn(&Path) -> bool) -> Option<String> {
    scummvm_ini_with(text, &ScummvmPlace::rocknix(Path::new(BIOS_DIR)), exists)
}

/// Where the ScummVM core runs from (`scummvm_place`): its system directory (where it reads and writes `scummvm.ini`),
/// the ini to start from when that has none yet, and the paths `scummvm_ini_with` fills in.
#[derive(Debug, PartialEq, Eq)]
pub struct ScummvmPlace {
    pub system: PathBuf,
    pub seed: Option<PathBuf>,
    pub extra: String,
    pub themes: String,
    pub saves: String,
}

impl ScummvmPlace {
    /// ROCKNIX: the BIOS folder is the core's system directory, the engine data is standalone ScummVM's.
    fn rocknix(bios_dir: &Path) -> ScummvmPlace {
        ScummvmPlace { system: bios_dir.to_path_buf(), seed: None, extra: SCUMMVM_DATA.into(), themes: SCUMMVM_DATA.into(), saves: SCUMMVM_SAVES.into() }
    }
}

/// The launcher's say on ScummVM (`POCKETUI_SCUMMVM_SYSTEM`, `_EXTRA`, `_THEMES`). dArkOS (deploy/darkos/start.sh) shows
/// the BIOS folder read only, and its `scummvm.ini` there is dArkOS's RetroArch's: the core gets a folder of pocket-ui's own
/// as its system directory, which starts as a copy of that ini, and dArkOS's engine data in /opt/scummvm. Unset: ROCKNIX.
pub fn scummvm_place(bios_dir: &Path, system: Option<&str>, extra: Option<&str>, themes: Option<&str>) -> ScummvmPlace {
    let set = |v: Option<&str>| v.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let mut place = ScummvmPlace::rocknix(bios_dir);
    if let Some(system) = set(system) {
        place.system = PathBuf::from(system);
        place.seed = Some(bios_dir.join("scummvm.ini"));
    }
    if let Some(extra) = set(extra) {
        place.extra = extra;
    }
    if let Some(themes) = set(themes) {
        place.themes = themes;
    }
    place
}

/// [`scummvm_ini`] with the paths of `place`.
pub fn scummvm_ini_with(text: &str, place: &ScummvmPlace, exists: impl Fn(&Path) -> bool) -> Option<String> {
    let wanted = [("extrapath", place.extra.as_str()), ("themepath", place.themes.as_str()), ("savepath", place.saves.as_str())];
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let start = match lines.iter().position(|l| l.trim() == "[scummvm]") {
        Some(i) => i,
        None => {
            lines.insert(0, "[scummvm]".into());
            0
        }
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    let mut changed = !text.contains("[scummvm]");
    let mut add = Vec::new();
    for (key, value) in wanted {
        let at = (start + 1..end).find(|&i| lines[i].split_once('=').is_some_and(|(k, _)| k.trim() == key));
        let good = at.is_some_and(|i| {
            lines[i]
                .split_once('=')
                .is_some_and(|(_, v)| !v.trim().is_empty() && exists(Path::new(v.trim())))
        });
        if !good {
            changed = true;
            if let Some(i) = at {
                lines[i] = format!("{key}={value}");
            } else {
                add.push(format!("{key}={value}"));
            }
        }
    }
    if !changed {
        return None;
    }
    for (n, line) in add.into_iter().enumerate() {
        lines.insert(start + 1 + n, line);
    }
    Some(lines.join("\n") + "\n")
}

/// `scummvm_ini` on `scummvm.ini` in the core's system directory (`scummvm_place` from the launcher's variables), creating
/// the save folder when it is missing. Returns that system directory, the one the core is to be given.
pub fn prepare_scummvm(bios_dir: &Path) -> PathBuf {
    let var = |name: &str| std::env::var(name).ok();
    let place = scummvm_place(
        bios_dir,
        var("POCKETUI_SCUMMVM_SYSTEM").as_deref(),
        var("POCKETUI_SCUMMVM_EXTRA").as_deref(),
        var("POCKETUI_SCUMMVM_THEMES").as_deref(),
    );
    prepare_scummvm_at(&place);
    place.system
}

/// [`prepare_scummvm`] for `place`: writes only in `place.system` (and the saves); `place.seed` is only read.
pub fn prepare_scummvm_at(place: &ScummvmPlace) {
    let _ = std::fs::create_dir_all(&place.saves);
    let _ = std::fs::create_dir_all(&place.system);
    let ini = place.system.join("scummvm.ini");
    let text = std::fs::read_to_string(&ini)
        .or_else(|_| place.seed.as_ref().map_or(Ok(String::new()), std::fs::read_to_string))
        .unwrap_or_default();
    if let Some(new) = scummvm_ini_with(&text, place, |p| p.is_dir()) {
        if let Err(e) = crate::fsutil::write_atomic(&ini, new.as_bytes()) {
            eprintln!("{}: {e}", ini.display());
        }
    }
}

/// ROCKNIX's standalone PPSSPP ships its assets here; its libretro core package installs only the `.so`.
pub const PPSSPP_ASSETS_SRC: &str = "/usr/config/ppsspp/assets";

/// Where `prepare_ppsspp` copies from: `POCKETUI_PPSSPP_ASSETS` when the launcher names another system's copy
/// (dArkOS: its standalone PPSSPP's `/opt/ppsspp/assets`, docs/DARKOS.md), else ROCKNIX's `PPSSPP_ASSETS_SRC`.
pub fn ppsspp_assets_src() -> PathBuf {
    ppsspp_assets_from(std::env::var("POCKETUI_PPSSPP_ASSETS").ok().as_deref())
}

fn ppsspp_assets_from(value: Option<&str>) -> PathBuf {
    match value.map(str::trim) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(PPSSPP_ASSETS_SRC),
    }
}

/// The libretro PPSSPP core reads `ppge_atlas.zim`, `flash0/` and the rest from `<system dir>/PPSSPP` (not `PPSSPP/assets`).
/// Without them its system dialogs (saving!) stay incomplete and games lack their workarounds. This brings the set that
/// belongs to the core in use ([`ppsspp_set`]) into `<bios_dir>/PPSSPP`: what is missing comes, a file of another core
/// version makes way, and whatever the player put there stays (`psp_system`). Does nothing when `src` is missing (a system
/// without PPSSPP's files). Returns how many files came; the log says so, and names what the folder still lacks.
pub fn prepare_ppsspp(src: &Path, bios_dir: &Path) -> usize {
    let (src, mode) = ppsspp_set(&crate::store::core_path("ppsspp"), src);
    let started = std::time::Instant::now();
    let report = psp_system::install(&src, bios_dir, &psp_system::set_id(&src), mode);
    if report.copied() > 0 || !report.failed.is_empty() {
        println!(
            "ppsspp files: {} new, {} updated, {} failed from {} into {}/PPSSPP ({} ms)",
            report.added,
            report.replaced,
            report.failed.len(),
            src.display(),
            bios_dir.display(),
            started.elapsed().as_millis()
        );
    }
    if !report.missing.is_empty() {
        eprintln!("ppsspp files: {} missing or empty in {}/PPSSPP. A file that was deleted comes back at the next PSP start.", report.missing.join(", "), bios_dir.display());
    }
    report.copied()
}

/// The files that belong to `core`: a `system/PPSSPP` beside it, else `src`. For a core from the player's folders no file of
/// another version is replaced, as nobody knows which version it is.
fn ppsspp_set(core: &Path, src: &Path) -> (PathBuf, psp_system::Mode) {
    let beside = core.parent().map(|d| d.join("system").join(psp_system::FOLDER)).filter(|d| d.is_dir());
    let mode = if crate::store::is_players_core(core) { psp_system::Mode::Fill } else { psp_system::Mode::Update };
    (beside.unwrap_or_else(|| src.to_path_buf()), mode)
}

/// Whether pocket-core takes this file of the system (`HostSystem::exts`); folders always.
pub fn hosts_file(system: &str, path: &Path) -> bool {
    let Some(s) = find(system) else { return true };
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    s.exts.is_empty() || ext.is_none() || path.is_dir() || ext.is_some_and(|e| s.exts.contains(&e.as_str()))
}

/// Extensions the shelf lists for the system besides es_systems.cfg's.
pub fn shelf_extensions(system: &str) -> &'static [&'static str] {
    find(system).map_or(&[], |s| s.extra_exts)
}

/// The aspect ratio the picture is shown at: what the core reports (`reported`, width / height), except that a ScummVM
/// game of 200 or 400 lines (320x200, 640x400: the VGA adventures) is 4:3. Its core reports the game's own pixels
/// (1.6) and draws the picture at that shape, but those games were made for monitors that stretched 200 lines to 240;
/// DOSBox Pure's `dosbox_pure_aspect_correction` is the same thing (`DOS_OPTS`). The launcher (1280x720) and the
/// higher resolutions are left as they are.
pub fn display_aspect(system: &str, base_w: u32, base_h: u32, reported: f32) -> f32 {
    if system == "scummvm" && matches!((base_w, base_h), (320, 200) | (640, 400)) {
        return 4.0 / 3.0;
    }
    reported
}

/// Files with a listed extension that are no game: DOSBox Pure's own saves (`<game>.pure.zip`, next to the game),
/// ROCKNIX's own empty "Splore" entry in `pico-8` (written at every boot; start_pico8.sh turns the name into PICO-8's
/// game browser) while the official PICO-8 program is not there to start, and on dArkOS pocket-ui's own launcher in
/// `ports` (the port that starts us).
pub fn not_a_game(system: &str, path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str());
    match system {
        "pc" => name.is_some_and(|n| n.to_ascii_lowercase().ends_with(".pure.zip")),
        "scummvm" => name.is_some_and(|n| n.eq_ignore_ascii_case("Scan_for_new_games.scummvm")),
        "pico-8" => {
            if crate::device::baseos_host() {
                is_splore(path)
                    && !pico8_roms_dir(path)
                        .is_some_and(|roms| crate::pico8_splore::find_baseos_install(roms).is_some())
            } else {
                is_splore(path) && !pico8_roms_dir(path).is_some_and(pico8_installed)
            }
        }
        "ports" => is_portmaster_launcher(path) || crate::device::darkos_port() && is_own_port(path),
        _ => false,
    }
}

/// PortMaster's own launcher (`PortMaster.sh`, in Ports or its `PortMaster` folder): its menu, not a game. pocket-ui
/// runs PortMaster itself (`ports`, `ports_card`), on every handheld (R36S test.7, 23.11.2026).
fn is_portmaster_launcher(path: &Path) -> bool {
    path.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("portmaster"))
}

/// pocket-ui's own port on dArkOS: its folder in Ports or its `pocket-ui.sh`.
fn is_own_port(path: &Path) -> bool {
    path.starts_with("/storage/roms/ports/pocket-ui") || path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pocket-ui.sh"))
}

/// The `<roms>` root holding `pico-8` or `pico8` for a file in that folder or one subfolder below it (such as `roms/pico-8/carts`).
fn pico8_roms_dir(path: &Path) -> Option<&Path> {
    let is_pico8 = |d: &std::ffi::OsStr| d.eq_ignore_ascii_case("pico-8") || d.eq_ignore_ascii_case("pico8");
    let parent = path.parent()?;
    if parent.file_name().is_some_and(is_pico8) {
        return parent.parent();
    }
    let grand = parent.parent()?;
    grand.file_name().is_some_and(is_pico8).then(|| grand.parent()).flatten()
}

/// Whether `path` lives inside a `pico-8` ROM folder (or one subfolder below it).
pub fn in_pico8_dir(path: &Path) -> bool {
    pico8_roms_dir(path).is_some()
}

pub use crate::game_check::is_splore_name;

/// ROCKNIX's "Splore" entry of `pico-8`: `Splore.png` (created at boot) or an empty `.p8`/`.png` trigger
/// whose name opens Splore (`Splore.p8`, `zzzsplore.p8`). A non-empty `.p8` cart stays a regular game.
pub fn is_splore(path: &Path) -> bool {
    let rocknix_png = path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("splore"))
        && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    rocknix_png || (is_splore_name(path) && crate::fsutil::is_empty_file(path))
}

/// Whether `path` is a Splore launcher inside `roms/pico-8` with official PICO-8 (`pico8_64`) installed,
/// so a 0-byte or read-only synthesized trigger starts Splore cleanly.
pub fn is_installed_splore(path: &Path) -> bool {
    if !is_splore(path) {
        return false;
    }
    if crate::device::baseos_host() {
        return pico8_roms_dir(path)
            .is_some_and(crate::pico8_splore::baseos_native_ready);
    }
    pico8_roms_dir(path).is_some_and(pico8_installed)
}

/// Whether the folders of this system are games that pocket-core starts (`folder_games`), so the shelf must not also
/// look into them for files.
pub fn folders_are_games(system: &str) -> bool {
    find(system).is_some_and(|s| !matches!(s.folders, Folders::No))
}

/// Game folders of a system pocket-core hosts, sorted: the folders in `shelf` (its ROM folder) or in a folder of
/// `roms`, without hidden ones and without those a file in `listed` already starts (a ROCKNIX `.scummvm` file).
pub fn folder_games(system: &str, shelf: &Path, roms: &Path, listed: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let Some(s) = find(system).filter(|_| host_core(system).is_some()) else {
        return Vec::new();
    };
    let root = match s.folders {
        Folders::No => return Vec::new(),
        Folders::Here => shelf.to_path_buf(),
        Folders::Under(dir) => roms.join(dir),
    };
    let started: Vec<std::path::PathBuf> = listed.iter().map(|f| content_path(system, f)).collect();
    let mut dirs: Vec<std::path::PathBuf> = crate::background_io::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| crate::background_io::is_dir(p) && !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')))
        .filter(|p| !started.contains(p))
        .collect();
    dirs.sort();
    dirs
}

impl HostSystem {
    /// Whether a missing BIOS is no blocker: the default emulator plays without it (`default_without_bios`), never on Android,
    /// whose player plays Saturn with its own core, which needs the BIOS (`document_library::SATURN_BIOS_MISSING`).
    pub fn plays_without_bios(&self, android: bool) -> bool {
        self.default_without_bios && !android
    }

    /// A message naming the missing BIOS file(s), or None when everything required is in `bios_dir`.
    pub fn missing_bios(&self, bios_dir: &Path) -> Option<String> {
        self.missing_bios_in(std::slice::from_ref(&bios_dir.to_path_buf()))
    }

    /// [`missing_bios`](Self::missing_bios) with the BIOS in any of `bios_dirs` (Android's: one per games folder, `bios_dirs`).
    pub fn missing_bios_in(&self, bios_dirs: &[PathBuf]) -> Option<String> {
        self.missing_bios_beside(bios_dirs, &self.game_folders_in(bios_dirs))
    }

    /// [`missing_bios`](Self::missing_bios) for a start of `game`: a BIOS the core finds beside the games counts in the
    /// game's own folder too.
    pub fn missing_bios_for(&self, bios_dir: &Path, game: &Path) -> Option<String> {
        self.missing_bios_for_in(std::slice::from_ref(&bios_dir.to_path_buf()), game)
    }

    /// [`missing_bios_for`](Self::missing_bios_for) with the BIOS in any of `bios_dirs`.
    pub fn missing_bios_for_in(&self, bios_dirs: &[PathBuf], game: &Path) -> Option<String> {
        let mut folders: Vec<PathBuf> = game.parent().map(Path::to_path_buf).into_iter().collect();
        folders.extend(self.game_folders_in(bios_dirs));
        self.missing_bios_beside(bios_dirs, &folders)
    }

    /// The system's game folders beside the BIOS folder (`/storage/roms/<name>`).
    pub fn game_folders(&self, bios_dir: &Path) -> Vec<PathBuf> {
        self.game_folders_in(std::slice::from_ref(&bios_dir.to_path_buf()))
    }

    /// [`game_folders`](Self::game_folders) beside each of `bios_dirs`.
    pub fn game_folders_in(&self, bios_dirs: &[PathBuf]) -> Vec<PathBuf> {
        bios_dirs.iter().flat_map(|d| self.names.iter().map(move |n| roms_of(d).join(n))).collect()
    }

    fn missing_bios_beside(&self, bios_dirs: &[PathBuf], folders: &[PathBuf]) -> Option<String> {
        let missing: Vec<String> = self
            .bios
            .iter()
            .filter(|b| b.found_in(bios_dirs, folders).is_none())
            .map(|b| {
                let (last, rest) = b.files.split_last().unwrap();
                let names = if rest.is_empty() {
                    last.to_string()
                } else {
                    format!("{} or {last}", rest.join(", "))
                };
                format!("{} needs a BIOS file in roms/bios: {names}", b.label)
            })
            .collect();
        (!missing.is_empty()).then(|| missing.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn xbox_keeps_hakux_as_default_without_the_core() {
        let dir = crate::testutil::TestDir::new("xbox-default");
        let emulators = [crate::emu_choice::EsEmulator {
            name: "xemu".into(),
            cores: vec!["xemu-sa".into()],
            ..Default::default()
        }];
        let ctx = crate::emu_choice::Ctx {
            system: "xbox", emulators: &emulators, pocket_core: None, pocket_cores: &[],
            file_ok: true, fell_back: false, default_override: default_emulator("xbox", &dir), rocknix_first: false,
        };
        use crate::emu_choice::{resolve, Cfg, Runner};
        let automatic = resolve(&ctx, &Cfg::default(), Some("Top Spin.iso"));
        assert_eq!(automatic.runner, Runner::new("hakux", "hakux"));
        for config in ["xbox.emulator=xemu", r#"xbox["Top Spin.iso"].emulator=xemu"#] {
            let chosen = resolve(&ctx, &Cfg::parse(config), Some("Top Spin.iso"));
            assert_eq!(chosen.runner, Runner::new("xemu", "xemu-sa"));
        }
    }

    #[test]
    fn an_h700_leaves_the_heavy_systems_to_rocknix() {
        let bios = Path::new("/nonexistent/bios");
        for system in H700_STAYS_ON_ROCKNIX {
            assert!(find(system).is_some_and(|s| s.verified), "{system} is routed elsewhere, so the list matters");
            assert!(route_on(system, bios, false).is_some(), "{system} on another device");
            assert_eq!(route_on(system, bios, true), None, "{system} on an H700");
        }
        for light in ["gb", "gba", "snes", "nes", "megadrive"] {
            assert_eq!(route_on(light, bios, true), route_on(light, bios, false), "{light}");
        }
    }

    /// N64 and Dreamcast on an H700 handheld: ROCKNIX has standalone emulators for them, our own cards only pocket-core.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn routes_per_host() {
        crate::paperplane::check_hosts(|h| {
            let card = matches!(h, "paperplane" | "baseos" | "brick-card");
            let bios = Path::new("/nonexistent/bios");
            assert_eq!(route("n64", bios), card.then_some("mupen64plus_next"));
            assert_eq!(route("dreamcast", bios), card.then_some("flycast"));
            assert_eq!(route("snes", bios), route_on("snes", bios, false), "a light system is the same everywhere");
        });
    }

    #[test]
    fn baseos_routes_h700_heavy_systems_through_pocket_core() {
        let bios = Path::new("/nonexistent/bios");
        let plus = crate::device::from_override("rg35xx-plus").model;
        let rg40v = crate::device::from_override("rg40xx-v").model;
        for model in [plus, rg40v] {
            assert_eq!(route_for_host("n64", bios, model, false), None, "ROCKNIX H700 keeps N64 standalone");
            assert_eq!(route_for_host("dreamcast", bios, model, false), None, "ROCKNIX H700 keeps Dreamcast standalone");
            assert_eq!(route_for_host("n64", bios, model, true), Some("mupen64plus_next"), "BaseOS routes N64 to pocket-core");
            assert_eq!(route_for_host("dreamcast", bios, model, true), Some("flycast"), "BaseOS routes Dreamcast to pocket-core");
            assert_eq!(route_for_host("psp", bios, model, true), Some("ppsspp"), "BaseOS routes PSP to pocket-core");
            assert_eq!(route_for_host("nds", bios, model, true), Some("dsperate"), "BaseOS keeps DSperate for NDS on H700");
        }
    }

    /// Standalone PPSSPP keeps one memory stick, `<roms>/psp`; pocket-core gave a game in a subfolder or on a read-only ArkOS
    /// card that folder's own, so its in-game saves were not found or not written. Saves pocket-core
    /// already made in a game's folder stay found; the empty `SAVEDATA` PPSSPP makes at every start doesn't count.
    #[test]
    fn every_psp_game_shares_standalone_ppsspps_memory_stick() {
        let d = crate::testutil::TestDir::new("psp-memstick");
        let (roms, card) = (d.join("storage/roms"), d.join("storage/games-external/psp"));
        let (bios, psp) = (roms.join("bios"), roms.join("psp"));
        for dir in [psp.join("Lumines"), psp.join("Disgaea/More"), card.clone()] { std::fs::create_dir_all(dir).unwrap(); }
        assert_eq!(psp_memory_stick(&psp.join("Lumines/Lumines (USA).iso"), &bios), Some(psp.clone()), "a subfolder");
        assert_eq!(psp_memory_stick(&psp.join("Disgaea/More/Disgaea.cso"), &bios), Some(psp.clone()), "deeper too");
        assert_eq!(psp_memory_stick(&card.join("Patapon.iso"), &bios), Some(psp.clone()), "the ArkOS card in TF2 (read only)");
        assert_eq!(psp_memory_stick(&psp.join("Top.iso"), &bios), None, "directly in the PSP folder: as before");
        std::fs::create_dir_all(psp.join("Lumines/PSP/SAVEDATA")).unwrap();
        assert_eq!(psp_memory_stick(&psp.join("Lumines/Lumines (USA).iso"), &bios), Some(psp.clone()), "PPSSPP's empty folder");
        std::fs::create_dir_all(psp.join("Lumines/PSP/SAVEDATA/ULUS10013DATA")).unwrap();
        assert_eq!(psp_memory_stick(&psp.join("Lumines/Lumines (USA).iso"), &bios), None, "pocket-core's old saves there stay found");
        // Saves beside a game on a folder that can't be written (the read-only ArkOS card): the shared stick, where saving works.
        let ro = psp.join("Lumines/PSP/SAVEDATA");
        std::fs::set_permissions(&ro, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        if !crate::game_files::folder_writable(&ro) {
            assert_eq!(psp_memory_stick(&psp.join("Lumines/Lumines (USA).iso"), &bios), Some(psp.clone()), "read only: the shared stick");
        }
        std::fs::set_permissions(&ro, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(psp_memory_stick(&psp.join("Top.iso"), &d.join("nowhere/bios")), None, "no PSP folder: the game's own");
    }

    /// 0.8.1 (30.11.2026): PSP built in on the H700 and RK3566 handhelds too (pause menu, slots, Continue), as on
    /// every bigger handheld. The RK3326 (R36S, Cortex-A35, not measured built in yet) starts standalone PPSSPP by
    /// default; pocket-core stays offered there (routed), only the default differs.
    #[test]
    fn psp_plays_built_in_on_h700_and_rk3566_and_standalone_first_on_the_r36s() {
        use crate::device::Model;
        use crate::device_model::{H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};
        let bios = Path::new("/nonexistent/bios");
        assert!(!H700_STAYS_ON_ROCKNIX.contains(&"psp"));
        assert_eq!(route_on("psp", bios, true), Some("ppsspp"), "H700, RK3566, RK3326, RG DS Plus: pocket-core is there");
        assert_eq!(route_on("psp", bios, false), Some("ppsspp"), "every other handheld, as before");
        let small: Vec<Model> = H700_BOARDS.iter().map(|b| Model::H700(b)).chain(RK3566_BOARDS.iter().map(|b| Model::Rk3566(b))).collect();
        for m in small.iter().copied().chain([Model::RgDsPlus, Model::MiniV2]) {
            assert!(!rocknix_first_on("psp", Some(m)), "{m:?}: built in by default");
        }
        assert!(!rocknix_first_on("psp", None), "unknown device");
        for b in RK3326_BOARDS {
            assert!(rocknix_first_on("psp", Some(Model::Rk3326(b))), "RK3326 {}: standalone PPSSPP by default", b.key);
            for other in ["gba", "snes", "psx", "nds", "n64", "dreamcast"] {
                assert!(!rocknix_first_on(other, Some(Model::Rk3326(b))), "{other}: PSP only");
            }
        }
    }

    /// RG DS Plus: a DS game goes to ROCKNIX's DraStic and stays on both screens, as from ROCKNIX's
    /// own menu; one-screen handhelds start DS games exactly as before (pocket-core's DSperate on the small chips).
    #[test]
    fn ds_games_on_two_screens_go_to_rocknix_and_stay_on_both() {
        use crate::device::Model;
        let bios = Path::new("/nonexistent/bios");
        let rgds = Model::RgDsPlus;
        assert!(rgds.two_screens());
        // The route: not pocket-core, so runemu.sh starts es_systems.cfg's default for nds, DraStic.
        assert_eq!(route_for("nds", bios, Some(rgds)), None);
        assert!(two_screens_rocknix_first("nds", Some(rgds)) && !two_screens_rocknix_first("gba", Some(rgds)));
        assert_eq!(route_for("gba", bios, Some(rgds)), route_on("gba", bios, true), "every other system as on the small chips");
        assert!(spans_both_screens(rgds.two_screens(), "nds", "drastic", "drastic-sa"));
        for core in ["melondsds", "melonds", "desmume"] {
            assert!(spans_both_screens(true, "nds", "retroarch", core), "{core}: vertical-check stacks it over both");
        }
        // Emulators with a window per screen (ROCKNIX's rule moves the second one down) and other systems open as before.
        for (system, emulator, core) in [("nds", "melonds", "melonds-sa"), ("nds", "dsperate", "dsperate-sa"), ("nds", "retroarch", "skyemu"), ("gba", "retroarch", "mgba"), ("3ds", "azahar", "azahar")] {
            assert!(!spans_both_screens(true, system, emulator, core), "{system} {emulator}");
        }
        // One screen: unchanged.
        for m in [Model::MiniV2, Model::Odin2Mini, Model::H700(&crate::device::H700_BOARDS[0])] {
            assert!(!m.two_screens(), "{m:?}");
            assert!(!spans_both_screens(m.two_screens(), "nds", "drastic", "drastic-sa"), "{m:?}");
            // The core Runs on starts without a choice: DSperate on the Mini V2, the 8 Gen 2 and the H700 (`ds::default_for_model`).
            assert_eq!(route_for("nds", bios, Some(m)), Some(crate::ds::default_for_model(Some(m))), "{m:?}");
            assert_eq!(route_for("nds", bios, Some(m)), Some("dsperate"), "{m:?}");
            assert!(!two_screens_rocknix_first("nds", Some(m)), "{m:?}");
        }
    }

    #[test]
    fn the_bios_folder_moves_only_with_pocketui_bios() {
        assert_eq!(bios_dir_from(None), Path::new("/storage/roms/bios"), "the handhelds keep their folder");
        assert_eq!(bios_dir_from(Some("  ")), Path::new("/storage/roms/bios"), "an empty value moves nothing");
        assert_eq!(bios_dir_from(Some("/data/pocket-ui/bios")), Path::new("/data/pocket-ui/bios"), "an overridden BIOS folder");
        assert_eq!(crate::hostsys::bios_dir(), Path::new(BIOS_DIR), "no variable in the test process");
    }

    #[test]
    fn routed_cores_are_the_handhelds_and_the_verified_systems_once_each() {
        let cores = routed_cores();
        // The GB/GBC hack folders (feat/more-systems) play on the same core.
        assert_eq!(cores.iter().find(|(c, _)| *c == "gambatte").unwrap().1, ["gb", "gbc", "gbh", "gbch"]);
        let gpgx = &cores.iter().find(|(c, _)| *c == "genesis_plus_gx").unwrap().1;
        assert!(
            gpgx.contains(&"megadrive") && gpgx.contains(&"segacd") && gpgx.contains(&"megacd") && gpgx.contains(&"megacdjp"),
            "Mega Drive and Sega CD route to genesis_plus_gx: {gpgx:?}"
        );
        assert!(!cores.iter().any(|(c, _)| *c == "picodrive"), "32X is not verified");
        let mut names: Vec<&str> = cores.iter().map(|(c, _)| *c).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), cores.len(), "each core once");
    }

    #[test]
    fn names_are_unique_across_systems() {
        let mut seen = std::collections::HashSet::new();
        for s in SYSTEMS {
            for n in s.names {
                assert!(seen.insert(*n), "{n} listed twice");
            }
        }
    }

    #[test]
    fn missing_bios_names_the_files() {
        let dir = TestDir::new("bios");
        let cd = find("segacd").unwrap();
        let msg = cd.missing_bios(&dir).unwrap();
        assert_eq!(msg, "Sega CD needs a BIOS file in roms/bios: bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin");
        std::fs::write(dir.join("bios_CD_E.bin"), b"x").unwrap();
        assert!(cd.missing_bios(&dir).is_none(), "any one region's BIOS is enough");
        assert!(find("megadrive").unwrap().missing_bios(&dir).is_none());
    }

    /// 0.8.3, Android: the BIOS is in the `bios` folder of each games folder (internal storage's ROMs, each card's, a folder
    /// taken on the first start), in any case; before, every check looked in `/storage/roms/bios` and said "missing".
    #[test]
    fn bios_counts_in_the_bios_folder_of_any_games_folder_in_any_case() {
        let dir = TestDir::new("bios-roots");
        let (internal, card, kept) = (dir.join("emulated/ROMs"), dir.join("1234-ABCD/roms"), dir.join("kept/Games"));
        std::fs::create_dir_all(internal.join("BIOS")).unwrap();
        std::fs::create_dir_all(card.join("Bios/dc")).unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        let roots = [internal.clone(), card.clone(), kept.clone()];
        let dirs = bios_dirs_in(&roots);
        assert_eq!(dirs, [internal.join("BIOS"), card.join("Bios")], "each root's bios folder, whatever its case, in order");
        // A file on the card counts, though internal storage has a BIOS folder too.
        let saturn = find("saturn").unwrap();
        assert!(saturn.missing_bios_in(&dirs).is_some());
        std::fs::write(card.join("Bios/sega_101.bin"), b"x").unwrap();
        assert!(saturn.missing_bios_in(&dirs).is_none(), "the card's Bios folder counts");
        // Several requirements may lie in different folders: NAOMI in the card's dc/, the Disk System's on internal storage.
        std::fs::write(card.join("Bios/dc/naomi.zip"), b"x").unwrap();
        std::fs::write(internal.join("BIOS/disksys.rom"), b"x").unwrap();
        assert!(find("naomi").unwrap().missing_bios_in(&dirs).is_none());
        assert!(find("fds").unwrap().missing_bios_in(&dirs).is_none());
        // The Console page and Add games read the same folders.
        assert_eq!(crate::consoles::bios_status("saturn", &dirs).as_deref(), Some("sega_101.bin found"));
        // No BIOS folder anywhere yet: the first games folder's, so a message names where it goes.
        assert_eq!(bios_dirs_in(&[kept.clone()]), [kept.join("bios")]);
        assert_eq!(bios_dirs_in(&[]), [super::bios_dir()]);
        // Without Android's games folders (`set_games_roots`): the one folder of the handhelds, as before.
        assert_eq!(bios_dirs(), [super::bios_dir()]);
    }

    /// 20.11.2026: Neo Geo was NO_BIOS, so a start without neogeo.zip said "damaged, or needs a BIOS" and named no file.
    /// FBNeo also finds it beside the games: there it must not count as missing (a false alarm would block good games).
    #[test]
    fn neogeo_names_its_bios_and_finds_it_in_the_bios_or_the_games_folder() {
        let dir = TestDir::new("bios-neogeo");
        let bios = dir.join("bios");
        let games = dir.join("neogeo");
        let sub = games.join("Shooters");
        std::fs::create_dir_all(&bios).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let neogeo = find("neogeo").unwrap();
        let game = sub.join("mslug.zip");
        assert_eq!(
            neogeo.missing_bios_for(&bios, &game).as_deref(),
            Some("Neo Geo needs a BIOS file in roms/bios: neogeo.zip or fbneo/neogeo.zip")
        );
        let missing = neogeo.missing_bios_for(&bios, &game);
        assert!(
            crate::fallback::not_started_notice_on("neogeo", "Metal Slug", missing.as_deref()).contains("neogeo.zip"),
            "the notice names the file"
        );
        std::fs::write(sub.join("neogeo.zip"), b"x").unwrap();
        assert!(neogeo.missing_bios_for(&bios, &game).is_none(), "beside the game");
        assert!(neogeo.missing_bios(&bios).is_some(), "the system as a whole: not in roms/neogeo or roms/bios");
        std::fs::remove_file(sub.join("neogeo.zip")).unwrap();
        std::fs::write(games.join("neogeo.zip"), b"x").unwrap();
        assert!(neogeo.missing_bios_for(&bios, &game).is_none(), "in roms/neogeo");
        assert!(neogeo.missing_bios(&bios).is_none());
        std::fs::remove_file(games.join("neogeo.zip")).unwrap();
        std::fs::write(bios.join("neogeo.zip"), b"x").unwrap();
        assert!(neogeo.missing_bios_for(&bios, &game).is_none(), "in roms/bios");
        // The other arcade folders hold no Neo Geo set of their own: no check there.
        assert!(find("cps2").unwrap().bios.is_empty());
        assert_eq!(find("cps2").unwrap().core, "fbneo");
    }

    #[test]
    fn only_verified_systems_are_routed() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        assert_eq!(host_core("nonexistent"), None);
        for s in SYSTEMS {
            for n in s.names {
                assert_eq!(host_core(n).is_some(), s.verified, "{n}");
            }
        }
        assert_eq!(host_core("megadrive"), Some("genesis_plus_gx"));
        assert_eq!(host_core("segacd"), Some("genesis_plus_gx"));
        assert_eq!(host_core("megacd"), Some("genesis_plus_gx"));
        assert_eq!(host_core("megacdjp"), Some("genesis_plus_gx"));
        assert_eq!(host_core("sega32x"), None, "not verified on Linux host: stays on RetroArch");
        assert_eq!(host_core("nds"), Some("melondsds"));
        // The route a DS game takes without a choice: the core Runs on shows (`ds::default_for_model`).
        {
            use crate::device::{Model, H700_BOARDS};
            let bios = Path::new("/nonexistent/bios");
            assert_eq!(route_for("nds", bios, Some(Model::MiniV2)), Some("dsperate"), "Snapdragon 865: DSperate at 2x");
            assert_eq!(route_for("nds", bios, Some(Model::H700(&H700_BOARDS[0]))), Some("dsperate"));
            assert_eq!(route_for("nds", bios, Some(Model::Rg556)), Some("melondsds"), "T820: not measured");
            assert_eq!(route_for("nds", bios, Some(Model::RgDsPlus)), None, "two screens: ROCKNIX's DraStic first");
        }
        assert_eq!(find("nds").unwrap().save_ext, "sav", "shared with standalone melonDS");
        assert_eq!(find("psp").unwrap().save_ext, "srm");
    }

    fn bios_dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("bios-{name}"))
    }

    #[test]
    fn saturn_is_hosted_by_yabasanshiro() {
        let s = find("saturn").unwrap();
        assert_eq!(s.core, "yabasanshiro", "GLES/GL renderer and an ARM64 dynarec; beetle_saturn is software only, kronos wants GL 4.3");
        assert!(s.verified);
        assert!(!s.analog, "the Saturn pad is digital: the left stick works the D-pad");
        assert_eq!(s.save_ext, "srm");
        assert!(s.default_without_bios, "standalone YabaSanshiro boots without a BIOS (HLE)");
        // Android's player has no YabaSanshiro: its Saturn core needs the BIOS, so a missing one is missing there.
        assert!(s.plays_without_bios(false) && !s.plays_without_bios(true));
    }

    #[test]
    fn saturn_bios_check_names_the_files() {
        let dir = bios_dir("saturn");
        let s = find("saturn").unwrap();
        assert_eq!(
            s.missing_bios(&dir).unwrap(),
            "Saturn needs a BIOS file in roms/bios: saturn_bios.bin, sega_101.bin or mpr-17933.bin"
        );
        // yabasanshiro looks for these three, in this order, in roms/bios itself.
        for f in ["saturn_bios.bin", "sega_101.bin", "mpr-17933.bin"] {
            std::fs::write(dir.join(f), b"x").unwrap();
            assert!(s.missing_bios(&dir).is_none(), "{f} is enough");
            std::fs::remove_file(dir.join(f)).unwrap();
        }
        // Kronos keeps its copy in a subfolder; yabasanshiro doesn't look there.
        std::fs::create_dir_all(dir.join("kronos")).unwrap();
        std::fs::write(dir.join("kronos/saturn_bios.bin"), b"x").unwrap();
        assert!(s.missing_bios(&dir).is_some());
    }

    #[test]
    fn saturn_without_bios_stays_on_its_default_emulator() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        let dir = bios_dir("route");
        assert_eq!(route("saturn", &dir), None, "no BIOS: standalone YabaSanshiro (HLE) plays it, no error card");
        std::fs::write(dir.join("sega_101.bin"), b"x").unwrap();
        assert_eq!(route("saturn", &dir), Some("yabasanshiro"));
        // Systems whose default emulator needs the BIOS as well are routed as before (pocket-core shows the message).
        assert_eq!(route("megadrive", &dir), Some("genesis_plus_gx"));
        assert_eq!(route("segacd", &dir), Some("genesis_plus_gx"));
        assert_eq!(route("megacd", &dir), Some("genesis_plus_gx"));
        assert_eq!(route("megacdjp", &dir), Some("genesis_plus_gx"));
        assert_eq!(route("sega32x", &dir), None, "not verified");
    }

    #[test]
    fn saturn_pad_has_every_button_once() {
        let pad = find("saturn").unwrap().buttons;
        let names: Vec<&str> = pad.iter().map(|(_, n)| *n).collect();
        assert_eq!(names, ["A", "B", "C", "X", "Y", "Z", "L", "R", "Start"]);
        // yabasanshiro's own layout (RetroArch's): bottom row A B C on B, A, L1; top row X Y Z on Y, X, R1;
        // the shoulder buttons on L2 / R2.
        let id = |n: &str| pad.iter().find(|(_, name)| *name == n).unwrap().0;
        assert_eq!([id("A"), id("B"), id("C")], [0, 8, 10]);
        assert_eq!([id("X"), id("Y"), id("Z")], [1, 9, 11]);
        assert_eq!([id("L"), id("R"), id("Start")], [12, 13, 3]);
        let mut ids: Vec<u8> = pad.iter().map(|(i, _)| *i).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), pad.len(), "two Saturn buttons on one Mini V2 button");
        assert!(find("megadrive").unwrap().buttons.is_empty(), "other systems: the core's names");
    }

    /// A scratch `/storage/roms` with an empty bios folder; `route` and `default_emulator` look next to it.
    fn roms_dir(name: &str) -> (crate::testutil::TestDir, std::path::PathBuf) {
        let roms = TestDir::new(&format!("roms-{name}"));
        std::fs::create_dir_all(roms.join("bios")).unwrap();
        let bios = roms.join("bios");
        (roms, bios)
    }

    #[test]
    fn dos_scummvm_pico8_and_tic80_are_hosted() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        // ROCKNIX's system names (es_systems.cfg) and its libretro cores for them.
        assert_eq!(host_core("pc"), Some("dosbox_pure"));
        assert_eq!(host_core("scummvm"), Some("scummvm"));
        assert_eq!(host_core("tic-80"), Some("tic80"));
        assert_eq!(
            find("pico-8").unwrap().core,
            "fake08",
            "the PICO-8 reimplementation; the official binary is not a core"
        );
        for s in ["pc", "scummvm", "pico-8", "tic-80"] {
            let h = find(s).unwrap();
            assert!(h.bios.is_empty() && h.verified, "{s}");
            assert_eq!(h.save_ext, "srm", "{s}");
        }
    }

    #[test]
    fn pico8_stays_with_the_official_binary_when_it_is_there() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        let (roms, bios) = roms_dir("pico8");
        // No official PICO-8: fake08 on pocket-core, and ROCKNIX's default (start_pico8.sh) is no use as the
        // fallback either, so RetroArch's fake08 stands in for it.
        assert_eq!(route("pico-8", &bios), Some("fake08"));
        assert_eq!(default_emulator("pico-8", &bios), Some(("retroarch", "fake08")));
        // start_pico8.sh runs roms/pico-8/aarch64/pico8_64 when that folder exists, else roms/pico-8/pico8_64.
        std::fs::create_dir_all(roms.join("pico-8")).unwrap();
        std::fs::write(roms.join("pico-8/pico8_64"), b"x").unwrap();
        assert_eq!(route("pico-8", &bios), None, "the user's own PICO-8: ROCKNIX's start_pico8.sh, as before");
        assert_eq!(default_emulator("pico-8", &bios), None, "es_systems' default (pico-8 / pico8) applies");
        // 25.11.2026: an empty aarch64 folder hid the program one level up, and carts quietly went to FAKE-08. It counts
        // as installed now, and the start takes the empty folder away so start_pico8.sh finds the program (`pico8_tidy`).
        std::fs::create_dir_all(roms.join("pico-8/aarch64")).unwrap();
        assert_eq!(route("pico-8", &bios), None, "an empty aarch64 folder doesn't hide pico8_64 one level up");
        assert_eq!(default_emulator("pico-8", &bios), None);
        pico8_tidy(&roms);
        assert!(!roms.join("pico-8/aarch64").exists(), "the empty folder is gone before start_pico8.sh runs");
        assert!(roms.join("pico-8/pico8_64").is_file(), "the program stays where it is");
        // A folder with other files but no program: start_pico8.sh would fail there, so FAKE-08, and nothing is removed.
        std::fs::create_dir_all(roms.join("pico-8/aarch64")).unwrap();
        std::fs::write(roms.join("pico-8/aarch64/pico8.dat"), b"x").unwrap();
        assert_eq!(route("pico-8", &bios), Some("fake08"), "an aarch64 folder with files but without the binary: start_pico8.sh would fail");
        pico8_tidy(&roms);
        assert!(roms.join("pico-8/aarch64/pico8.dat").is_file(), "a folder with files in it is never touched");
        std::fs::write(roms.join("pico-8/aarch64/pico8_64"), b"x").unwrap();
        assert_eq!(route("pico-8", &bios), None);
        // Other systems have no stand-in.
        assert_eq!(default_emulator("pc", &bios), None);
        assert_eq!(default_emulator("saturn", &bios), None);
    }

    #[test]
    fn scummvm_shows_200_line_games_at_4_3_like_a_monitor() {
        // The core reports the game's pixels (320x200 = 1.6); the monitors those games were made for stretched
        // them to 4:3 (non-square pixels), and so does DOSBox Pure's aspect correction.
        assert_eq!(display_aspect("scummvm", 320, 200, 1.6), 4.0 / 3.0);
        assert_eq!(display_aspect("scummvm", 640, 400, 1.6), 4.0 / 3.0);
        // Already 4:3, higher resolution, or the launcher at 16:9: as reported.
        assert_eq!(display_aspect("scummvm", 640, 480, 4.0 / 3.0), 4.0 / 3.0);
        assert_eq!(display_aspect("scummvm", 800, 600, 1.3333334), 1.3333334);
        assert_eq!(display_aspect("scummvm", 1280, 720, 16.0 / 9.0), 16.0 / 9.0);
        // Other systems keep what their core says, even at 320x200.
        assert_eq!(display_aspect("pc", 320, 200, 1.6), 1.6);
        assert_eq!(display_aspect("gba", 320, 200, 1.6), 1.6);
    }

    #[test]
    fn scummvm_gets_the_game_folder_from_rocknix_files() {
        let (roms, _) = roms_dir("svm");
        let games = roms.join("games");
        std::fs::create_dir_all(&games).unwrap();
        // What ROCKNIX's "Scan ScummVM Games" writes (start_scummvm.sh create): standalone ScummVM's arguments.
        let rocknix = games.join("Flight of the Amazon Queen (queen).scummvm");
        std::fs::write(&rocknix, "--path=\"/storage/roms/scummvm/FOTAQ\" queen\n").unwrap();
        assert_eq!(content_path("scummvm", &rocknix), Path::new("/storage/roms/scummvm/FOTAQ"));
        // The libretro core's own hook file (just a game id) and a game folder go to the core as they are.
        let hook = games.join("sky.scummvm");
        std::fs::write(&hook, "sky\n").unwrap();
        assert_eq!(content_path("scummvm", &hook), hook);
        assert_eq!(
            content_path("scummvm", Path::new("/storage/roms/scummvm/BASS")),
            Path::new("/storage/roms/scummvm/BASS")
        );
        assert_eq!(content_path("pc", &rocknix), rocknix, "only ScummVM");
    }

    #[test]
    fn hosted_files_and_shelf_entries() {
        // ScummVM's folder also holds ROCKNIX scripts (.sh): those stay with runemu.sh.
        assert!(hosts_file("scummvm", Path::new("/storage/.config/scummvm/games/Game (id).scummvm")));
        assert!(hosts_file("scummvm", Path::new("/storage/roms/scummvm/BASS")));
        assert!(!hosts_file("scummvm", Path::new("/storage/.config/scummvm/games/Scan.sh")));
        assert!(hosts_file("pc", Path::new("/storage/roms/pc/Game.zip")));
        assert!(hosts_file("megadrive", Path::new("/storage/roms/megadrive/Game.md")));
        // DOSBox Pure's main format is a zip, which ROCKNIX's list leaves out; its own saves are zips too.
        assert_eq!(shelf_extensions("pc"), ["zip"]);
        assert!(shelf_extensions("megadrive").is_empty());
        assert!(not_a_game("pc", Path::new("/storage/roms/pc/Game.pure.zip")));
        assert!(!not_a_game("pc", Path::new("/storage/roms/pc/Game.zip")));
    }

    #[test]
    fn pico8_splore_triggers_follow_official_binary() {
        let (roms, _) = roms_dir("pico8-splore");
        let pico = roms.join("pico-8");
        let carts = pico.join("carts");
        std::fs::create_dir_all(&carts).unwrap();
        let splore_png = pico.join("Splore.png");
        let splore_p8 = pico.join("Splore.p8");
        let zzzsplore = pico.join("zzzsplore.p8");
        let nested = carts.join("zzzsplore.p8");
        let real_named = pico.join("SploreGame.p8");
        for f in [&splore_png, &splore_p8, &zzzsplore, &nested] {
            std::fs::write(f, b"").unwrap();
        }
        std::fs::write(&real_named, b"cart").unwrap();
        for f in [&splore_png, &splore_p8, &zzzsplore, &nested] {
            assert!(is_splore(f), "{f:?}");
            assert!(not_a_game("pico-8", f), "hidden without pico8_64: {f:?}");
            assert!(!is_installed_splore(f), "not ready without pico8_64: {f:?}");
        }
        assert!(!is_splore(&real_named) && !not_a_game("pico-8", &real_named), "non-empty cart stays a game");
        std::fs::create_dir_all(pico.join("aarch64")).unwrap();
        std::fs::write(pico.join("aarch64/pico8_64"), b"x").unwrap();
        for f in [&splore_png, &splore_p8, &zzzsplore, &nested] {
            assert!(!not_a_game("pico-8", f), "shown with pico8_64: {f:?}");
            assert!(is_installed_splore(f), "ready with pico8_64: {f:?}");
        }
    }

    /// R36S test.7 (23.11.2026): PortMaster's own launcher stood on the Ports shelf as a game ("PortMaster", "Not played
    /// yet"); A opened PortMaster's menu, which needs a network. pocket-ui runs PortMaster itself, on every handheld.
    #[test]
    fn portmasters_own_launcher_is_not_a_game_on_the_ports_shelf() {
        for launcher in ["/storage/roms/ports/PortMaster/PortMaster.sh", "/storage/roms/ports/PortMaster.sh", "/roms/ports/portmaster/portmaster.sh",
            "/storage/games-external/ports/PortMaster.sh"] {
            assert!(not_a_game("ports", Path::new(launcher)), "{launcher}");
        }
        for game in ["/storage/roms/ports/Celeste Classic.sh", "/storage/roms/ports/sprout/SPROUT.sh", "/storage/roms/ports/PortMasterQuest.sh"] {
            assert!(!not_a_game("ports", Path::new(game)), "{game}");
        }
        assert!(!not_a_game("snes", Path::new("/storage/roms/snes/PortMaster.sh")), "only in Ports");
    }

    #[test]
    fn r36s_fix_b_scummvm_scan_shortcut_is_not_a_game() {
        for path in ["Scan_for_new_games.scummvm", "scan_for_new_games.SCUMMVM"] {
            let path = Path::new(path);
            assert!(not_a_game("scummvm", path));
            assert!(!not_a_game("pc", path));
        }
        assert!(!not_a_game("scummvm", Path::new("Beneath a Steel Sky.scummvm")));
    }

    /// dArkOS starts pocket-ui as a port: its launcher in Ports is not a game of the shelf (`not_a_game`, every reader).
    #[test]
    fn our_own_dark_os_port_is_no_game() {
        assert!(is_own_port(Path::new("/storage/roms/ports/pocket-ui.sh")));
        assert!(is_own_port(Path::new("/storage/roms/ports/Pocket-UI.SH")));
        assert!(is_own_port(Path::new("/storage/roms/ports/pocket-ui/start.sh")));
        assert!(!is_own_port(Path::new("/storage/roms/ports/Cave Story.sh")));
        assert!(!is_own_port(Path::new("/storage/roms/ports/pocket-uix/run.sh")));
    }

    #[test]
    fn game_folders_are_games() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        let (roms, _) = roms_dir("folders");
        let pc = roms.join("pc");
        for d in ["Keen", ".hidden", "Doom"] {
            std::fs::create_dir_all(pc.join(d)).unwrap();
        }
        std::fs::write(pc.join("Game.zip"), b"x").unwrap();
        assert_eq!(
            folder_games("pc", &pc, &roms, &[]),
            [pc.join("Doom"), pc.join("Keen")],
            "sorted, hidden ones left out"
        );
        // ScummVM: the folders under roms/scummvm, except those a .scummvm file of the shelf already starts.
        let svm = roms.join("scummvm");
        std::fs::create_dir_all(svm.join("FOTAQ")).unwrap();
        std::fs::create_dir_all(svm.join("BASS")).unwrap();
        let listed = roms.join("Flight of the Amazon Queen (queen).scummvm");
        std::fs::write(&listed, format!("--path=\"{}\" queen\n", svm.join("FOTAQ").display())).unwrap();
        let shelf = Path::new("/storage/.config/scummvm/games");
        assert_eq!(folder_games("scummvm", shelf, &roms, &[listed]), [svm.join("BASS")]);
        assert!(folder_games("tic-80", &pc, &roms, &[]).is_empty(), "other systems: files only");
    }

    #[test]
    fn scummvm_finds_rocknix_engine_data_and_standalone_saves() {
        let exists = |p: &Path| p.starts_with("/usr/share/scummvm") || p == Path::new(SCUMMVM_SAVES);
        // No scummvm.ini in roms/bios yet: the core gets one that points it at ROCKNIX's engine data (sky.cpt, the
        // virtual keyboard, themes), and at standalone ScummVM's saves.
        assert_eq!(
            scummvm_ini("", exists).unwrap(),
            "[scummvm]\nextrapath=/usr/share/scummvm\nthemepath=/usr/share/scummvm\nsavepath=/storage/.local/share/scummvm/saves\n"
        );
        // The copy ROCKNIX's scan makes of standalone's ini: the keys go into [scummvm], the games stay as they are.
        let rocknix = "[scummvm]\nmusic_volume=192\n\n[queen]\npath=/storage/roms/scummvm/FOTAQ\n";
        let out = scummvm_ini(rocknix, exists).unwrap();
        assert!(
            out.starts_with(
                "[scummvm]\nextrapath=/usr/share/scummvm\nthemepath=/usr/share/scummvm\nsavepath=/storage/.local/share/scummvm/saves\nmusic_volume=192\n"
            ),
            "{out}"
        );
        assert!(out.ends_with("[queen]\npath=/storage/roms/scummvm/FOTAQ\n"), "{out}");
        assert_eq!(scummvm_ini(&out, exists), None, "nothing to change the second time");
        // A path the user set that exists stays; one that doesn't is replaced.
        let own = "[scummvm]\nsavepath=/storage/mysaves\nextrapath=/gone\n";
        let out = scummvm_ini(own, |p| exists(p) || p == Path::new("/storage/mysaves")).unwrap();
        assert!(
            out.contains("savepath=/storage/mysaves\n") && !out.contains("/gone") && out.contains("extrapath=/usr/share/scummvm\n"),
            "{out}"
        );
    }

    /// 20.11.2026, dArkOS: bios/ is read only (deploy/darkos/start.sh), so writing bios/scummvm.ini failed (EROFS) and the
    /// core ran with no engine data, no themes and no save folder; and that ini is dArkOS's RetroArch's, not ours to change.
    #[test]
    fn scummvm_on_darkos_writes_its_own_ini_not_the_bios_folder() {
        let dir = TestDir::new("scummvm-darkos");
        let bios = dir.join("bios");
        let own = dir.join("storage/.config/scummvm");
        let extra = dir.join("opt/scummvm/extra");
        let themes = dir.join("opt/scummvm/themes");
        for d in [&bios, &extra, &themes] {
            std::fs::create_dir_all(d).unwrap();
        }
        let theirs = "[scummvm]\ngui_theme=scummmodern\nextrapath=/opt/scummvm/gone\n";
        std::fs::write(bios.join("scummvm.ini"), theirs).unwrap();
        let place = scummvm_place(
            &bios,
            Some(own.to_str().unwrap()),
            Some(extra.to_str().unwrap()),
            Some(themes.to_str().unwrap()),
        );
        let place = ScummvmPlace { saves: dir.join("saves").display().to_string(), ..place };
        prepare_scummvm_at(&place);
        assert_eq!(place.system, own, "the core's system directory is pocket-ui's own folder");
        assert_eq!(std::fs::read_to_string(bios.join("scummvm.ini")).unwrap(), theirs, "dArkOS's ini stays as it was");
        let ours = std::fs::read_to_string(own.join("scummvm.ini")).unwrap();
        assert!(ours.contains(&format!("extrapath={}\n", extra.display())), "{ours}");
        assert!(ours.contains(&format!("themepath={}\n", themes.display())), "{ours}");
        assert!(ours.contains("gui_theme=scummmodern\n"), "starts from the player's ini: {ours}");
        assert!(dir.join("saves").is_dir(), "the save folder is there");
        // No ini anywhere (no seed on the card either), or an empty one of ours: a fresh one with the paths.
        let fresh = dir.join("fresh");
        let none = ScummvmPlace { system: fresh.clone(), seed: Some(dir.join("gone/scummvm.ini")), ..scummvm_place(&bios, None, Some(extra.to_str().unwrap()), Some(themes.to_str().unwrap())) };
        let none = ScummvmPlace { saves: dir.join("saves").display().to_string(), ..none };
        prepare_scummvm_at(&none);
        let made = std::fs::read_to_string(fresh.join("scummvm.ini")).unwrap();
        assert!(made.starts_with("[scummvm]\n") && made.contains(&format!("extrapath={}\n", extra.display())), "{made}");
        std::fs::write(fresh.join("scummvm.ini"), "").unwrap();
        prepare_scummvm_at(&none);
        assert_eq!(std::fs::read_to_string(fresh.join("scummvm.ini")).unwrap(), made, "an empty ini is filled the same way");
        // Unset: ROCKNIX, the BIOS folder as before.
        assert_eq!(scummvm_place(&bios, None, Some(" "), None), ScummvmPlace::rocknix(&bios));
    }

    #[test]
    fn more_systems_of_2026_10_23() {
        std::env::remove_var("POCKET_UI_HOST_ALL");
        // ROCKNIX's default core for each (es_systems.cfg 20261001), so saves and states stay where they were.
        for (system, core) in [
            ("famicom", "nestopia"),
            ("nesh", "nestopia"),
            ("fds", "nestopia"),
            ("sfc", "snes9x"),
            ("snesh", "snes9x"),
            ("gbh", "gambatte"),
            ("gbch", "gambatte"),
            ("gbah", "mgba"),
            ("gbav", "mgba"),
            ("supergrafx", "beetle_supergrafx"),
            ("virtualboy", "beetle_vb"),
        ] {
            assert_eq!(host_core(system), Some(core), "{system}");
            assert!(crate::run_ahead::available_for(system), "{system}: a light 2D core");
        }
        // NAOMI and Atomiswave are wired but stay on standalone Flycast: no BIOS to boot a game with here.
        assert_eq!(find("naomi").unwrap().core, "flycast");
        assert_eq!(host_core("naomi"), None);
        assert_eq!(host_core("atomiswave"), None);
        assert!(find("naomi").unwrap().analog && find("atomiswave").unwrap().analog, "racing games: the sticks go to the core");
    }

    #[test]
    fn disk_system_and_arcade_boards_name_their_bios() {
        let dir = bios_dir("more");
        let fds = find("fds").unwrap();
        assert_eq!(fds.missing_bios(&dir).unwrap(), "Famicom Disk System needs a BIOS file in roms/bios: disksys.rom");
        assert!(find("famicom").unwrap().missing_bios(&dir).is_none(), "cartridges need none");
        // Flycast looks for MAME's sets in bios/dc, where ROCKNIX's standalone Flycast keeps them too.
        assert_eq!(
            find("naomi").unwrap().missing_bios(&dir).unwrap(),
            "NAOMI needs a BIOS file in roms/bios: dc/naomi.zip or dc/naomi2.zip"
        );
        assert_eq!(find("atomiswave").unwrap().missing_bios(&dir).unwrap(), "Atomiswave needs a BIOS file in roms/bios: dc/awbios.zip");
        std::fs::write(dir.join("disksys.rom"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("dc")).unwrap();
        std::fs::write(dir.join("dc/naomi2.zip"), b"x").unwrap();
        std::fs::write(dir.join("awbios.zip"), b"x").unwrap();
        assert!(fds.missing_bios(&dir).is_none());
        assert!(find("naomi").unwrap().missing_bios(&dir).is_none(), "a NAOMI 2 set is enough to start");
        assert!(find("atomiswave").unwrap().missing_bios(&dir).is_some(), "not in bios/dc");
        // The default emulators need them as well: a missing BIOS is a message, not a reason to switch.
        assert!(!fds.default_without_bios && !find("naomi").unwrap().default_without_bios);
    }

    #[test]
    fn supergrafx_takes_hucards_and_leaves_cds_to_retroarch() {
        for f in ["Game.pce", "Game.SGX", "Game.zip"] {
            assert!(hosts_file("supergrafx", Path::new(f)), "{f}");
        }
        for f in ["Game.cue", "Game.ccd", "Game.chd"] {
            assert!(!hosts_file("supergrafx", Path::new(f)), "{f}: needs a System Card");
        }
    }

    #[test]
    fn virtual_boy_has_the_right_d_pad_on_the_right_stick() {
        let vb = find("virtualboy").unwrap();
        assert_eq!(vb.options, [("vb_right_analog_to_digital", "enabled")]);
        assert!(!vb.analog, "the left stick works the left D-pad");
        assert!(vb.buttons.is_empty(), "beetle_vb names its buttons itself (Left / Right D-Pad ...)");
    }

    #[test]
    fn pointer_and_keyboard_options() {
        let opt = |s: &str, k: &str| find(s).unwrap().options.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        // A tap is a click where the finger is (ScummVM's pointer, DOSBox Pure's touchpad mode, TIC-80's touch screen).
        assert_eq!(opt("scummvm", "scummvm_pointer_device"), Some("pointer"));
        assert_eq!(opt("pc", "dosbox_pure_mouse_input"), Some("pad"));
        assert_eq!(opt("tic-80", "tic80_pointer_device"), Some("touchscreen"));
        // ScummVM on the pad: A (right) clicks, B (bottom) right-clicks, the core's own mapper does the rest.
        assert_eq!(opt("scummvm", "scummvm_mapper_a"), Some("RETROKE_LEFT_BUTTON"));
        assert_eq!(opt("scummvm", "scummvm_mapper_b"), Some("RETROKE_RIGHT_BUTTON"));
        // DOSBox Pure: L3 opens its on-screen keyboard (its menu is one tab away).
        assert_eq!(opt("pc", "dosbox_pure_on_screen_keyboard"), Some("keyboard"));
        assert!(
            find("scummvm").unwrap().no_states.is_some(),
            "the core has no save states: the menu says where saving is"
        );
        assert!(
            find("tic-80").unwrap().no_states.is_some(),
            "its states keep only the persistent memory, not the game"
        );
        // ROCKNIX's fake08 writes states without the cart's Lua state (its size field is 0): a load restores the
        // PICO-8 memory and nothing of the game.
        assert!(find("pico-8").unwrap().no_states.is_some());
        assert!(find("pc").unwrap().no_states.is_none());
        assert!(find("pc").unwrap().states_vary, "DOSBox Pure's states grow while the game runs");
        assert!(!find("pico-8").unwrap().states_vary && !find("megadrive").unwrap().states_vary);
        assert!(core_states_vary("mgba"), "mGBA's states grow with the game's save data (GBA resume)");
        assert!(core_states_vary("nestopia"), "Nestopia's states differ by 9 bytes from moment to moment (NES resume)");
        assert!(!core_states_vary("gambatte") && !core_states_vary("snes9x"));
        assert!(core_pads_short_states("flycast") && core_pads_short_states("ppsspp") && !core_pads_short_states("melondsds"));
    }

    #[test]
    fn ppsspp_assets_come_from_rocknix_unless_the_launcher_names_another_copy() {
        assert_eq!(ppsspp_assets_from(None), Path::new(PPSSPP_ASSETS_SRC));
        assert_eq!(ppsspp_assets_from(Some(" ")), Path::new(PPSSPP_ASSETS_SRC));
        assert_eq!(ppsspp_assets_from(Some("/opt/ppsspp/assets")), Path::new("/opt/ppsspp/assets"));
    }

    /// ROCKNIX's /usr/config/ppsspp/assets as the libretro core wants it in the system folder.
    fn ppsspp_source(root: &Path) -> std::path::PathBuf {
        let src = root.join("assets");
        std::fs::create_dir_all(src.join("vfpu")).unwrap();
        std::fs::create_dir_all(src.join("flash0/font")).unwrap();
        for (f, body) in [("ppge_atlas.zim", "atlas"), ("compat.ini", "new compat"), ("vfpu/vfpu_sin_lut8192.dat", "sin"), ("flash0/font/ltn0.pgf", "font")] {
            std::fs::write(src.join(f), body).unwrap();
        }
        src
    }

    /// Nothing says any more that a short file is a copy of ours that broke off: it may as well be the player's.
    #[test]
    fn a_shortened_file_is_kept_and_a_deleted_one_comes_back() {
        let d = TestDir::new("ppsspp-short");
        let (src, bios) = (ppsspp_source(&d), d.join("bios"));
        assert_eq!(prepare_ppsspp(&src, &bios), 4);
        let atlas = bios.join("PPSSPP/ppge_atlas.zim");
        std::fs::write(&atlas, "a").unwrap();
        std::fs::remove_file(bios.join("PPSSPP/vfpu/vfpu_sin_lut8192.dat")).unwrap();
        assert_eq!(prepare_ppsspp(&src, &bios), 1);
        assert_eq!(std::fs::read_to_string(&atlas).unwrap(), "a");
        assert_eq!(prepare_ppsspp(&src, &bios), 0);
    }

    #[test]
    fn a_core_from_a_folder_of_the_players_only_gets_missing_files() {
        const CHILD: &str = "POCKETUI_TEST_PSP_CORE";
        if let Ok(core) = std::env::var(CHILD) {
            let found = crate::store::core_path("ppsspp");
            assert_eq!(found, Path::new(&core));
            assert_eq!(ppsspp_set(&found, Path::new("/launcher")).1, psp_system::Mode::Fill);
            assert_eq!(ppsspp_set(Path::new("/usr/lib/libretro/ppsspp_libretro.so"), Path::new("/launcher")).1, psp_system::Mode::Update);
            return;
        }
        let d = TestDir::new("ppsspp-own-core");
        let core = d.join("my cores/ppsspp_libretro.so");
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(&core, "core").unwrap();
        for tail in ["", "/"] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["hostsys::tests::a_core_from_a_folder_of_the_players_only_gets_missing_files", "--exact"])
                .env(CHILD, &core)
                .env("POCKETUI_CORES", format!("/nonexistent:{}{tail}", core.parent().unwrap().display()))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn the_psp_files_follow_the_core() {
        use psp_system::Mode;
        let d = TestDir::new("ppsspp-core");
        let src = d.join("launcher");
        let image = Path::new("/usr/lib/libretro/ppsspp_libretro.so");
        assert_eq!(ppsspp_set(image, &src), (src.clone(), Mode::Update));
        let installed = Path::new(crate::store::CORES_DIR).join("ppsspp_libretro.so");
        assert_eq!(ppsspp_set(&installed, &src), (src.clone(), Mode::Fill), "the player's core replaces nothing");
        let beside = d.join("cores/ppsspp/system/PPSSPP");
        std::fs::create_dir_all(&beside).unwrap();
        assert_eq!(ppsspp_set(&d.join("cores/ppsspp/ppsspp_libretro.so"), &src), (beside, Mode::Update));
    }

    #[test]
    fn a_fresh_card_gets_psps_atlas_tables_and_fonts_where_the_core_looks() {
        let d = TestDir::new("ppsspp-seed");
        let (src, bios) = (ppsspp_source(&d), d.join("bios"));
        assert_eq!(prepare_ppsspp(&src, &bios), 4);
        // Contents of assets/ directly in PPSSPP/, not PPSSPP/assets/.
        for f in ["ppge_atlas.zim", "compat.ini", "vfpu/vfpu_sin_lut8192.dat", "flash0/font/ltn0.pgf"] {
            assert!(bios.join("PPSSPP").join(f).is_file(), "{f}");
        }
        assert_eq!(std::fs::read_to_string(bios.join("PPSSPP/vfpu/vfpu_sin_lut8192.dat")).unwrap(), "sin");
        assert!(!bios.join("PPSSPP/assets").exists());
        let left: Vec<_> = walk(&bios).into_iter().filter(|p| p.ends_with(".tmp")).collect();
        assert!(left.is_empty(), "no temporary files left: {left:?}");
    }

    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path().to_string_lossy().into_owned());
            }
        }
        out
    }

    #[test]
    fn a_players_own_psp_file_is_kept_and_a_partial_folder_is_filled_in() {
        let d = TestDir::new("ppsspp-keep");
        let (src, bios) = (ppsspp_source(&d), d.join("bios"));
        std::fs::create_dir_all(bios.join("PPSSPP/flash0/font")).unwrap();
        std::fs::write(bios.join("PPSSPP/flash0/font/ltn0.pgf"), "my font").unwrap();
        std::fs::write(bios.join("PPSSPP/compat.ini"), "older compat").unwrap();
        assert_eq!(prepare_ppsspp(&src, &bios), 2, "atlas and vfpu table were missing");
        assert_eq!(std::fs::read_to_string(bios.join("PPSSPP/flash0/font/ltn0.pgf")).unwrap(), "my font");
        assert_eq!(std::fs::read_to_string(bios.join("PPSSPP/compat.ini")).unwrap(), "older compat");
        assert_eq!(std::fs::read_to_string(bios.join("PPSSPP/ppge_atlas.zim")).unwrap(), "atlas");
    }

    #[test]
    fn a_linked_font_in_the_source_arrives_as_a_file() {
        let d = TestDir::new("ppsspp-link");
        let (src, bios) = (ppsspp_source(&d), d.join("bios"));
        std::os::unix::fs::symlink("ltn0.pgf", src.join("flash0/font/ltn1.pgf")).unwrap();
        assert_eq!(prepare_ppsspp(&src, &bios), 5);
        let copy = bios.join("PPSSPP/flash0/font/ltn1.pgf");
        assert!(!std::fs::symlink_metadata(&copy).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "font");
    }

    #[test]
    fn a_system_without_rocknixs_ppsspp_assets_is_left_alone() {
        let d = TestDir::new("ppsspp-nosrc");
        let bios = d.join("bios");
        assert_eq!(prepare_ppsspp(&d.join("no-such-assets"), &bios), 0);
        assert!(!bios.exists(), "nothing created");
    }

    #[test]
    fn the_second_start_copies_nothing() {
        let d = TestDir::new("ppsspp-twice");
        let (src, bios) = (ppsspp_source(&d), d.join("bios"));
        assert_eq!(prepare_ppsspp(&src, &bios), 4);
        let before = walk(&bios).len();
        assert_eq!(prepare_ppsspp(&src, &bios), 0);
        assert_eq!(walk(&bios).len(), before);
    }
}
