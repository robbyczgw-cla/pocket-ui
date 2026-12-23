//! A failed start may try the system emulator once. No automatic choice survives the retry or a UI restart;
//! an earlier version's unverified fallback list is retired so it cannot hide Continue moments.

use std::collections::BTreeSet;
use std::path::Path;

#[derive(Default)]
pub struct Fallback {
    games: BTreeSet<String>,
}

impl Fallback {
    pub fn load(data_dir: &Path) -> Fallback {
        let file = data_dir.join("fallback.json");
        // Old entries only prove an error in the first 30 s, possibly AFTER the game had shown frames.
        // Retire the primary and its recovery copy on the existing card writer, without fsync on the UI thread.
        if crate::fsutil::read_json_or_backup::<Vec<serde_json::Value>>(&file).is_some_and(|v| !v.is_empty()) {
            crate::fsutil::write_json_soon(&file, &Vec::<String>::new());
        }
        Fallback::default()
    }

    pub fn contains(&self, rom: &Path) -> bool {
        self.games.contains(rom.to_string_lossy().as_ref())
    }

    pub fn remove(&mut self, rom: &Path) {
        self.games.remove(rom.to_string_lossy().as_ref());
    }

    /// Only while resolving and launching the immediate retry. Never written to disk.
    pub fn add(&mut self, rom: &Path) {
        self.games.insert(rom.to_string_lossy().into_owned());
    }
}

/// Positive launch evidence from the per-process pipe. Missing/broken instrumentation is unknown, not a failure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartOutcome {
    #[default]
    Unknown,
    /// The launch was refused or cancelled before play. Never retry a rejected handoff.
    Rejected,
    NoFrame,
    Shown,
    /// BaseOS native PICO-8 failed runtime binary or checksum validation (pre-spawn or wrapper exit 78).
    /// Normal carts retry once as a full hosted `pocket-core` (`fake08`) session; Splore stays native.
    NativeBinaryInvalid,
}

/// Includes Auto, crash-recovery copies, manual slots, undo and Earlier: automatic fallback must not hide any of them.
/// Called on the process waiter after a failed launch, never during drawing or a normal game start.
pub fn has_moments(base: &Path) -> bool {
    let set = crate::states::StateSet::pocket_core(base);
    set.auto.iter().chain(&set.slots).chain(std::iter::once(&set.undo))
        .any(|p| crate::state_file::resolve(p).is_file())
        || !crate::frozen_phone::kept(base).is_empty()
        || crate::timeline::Name::all().any(|n| crate::state_file::resolve(&crate::timeline::path(base, n)).is_file())
}

/// Whether a pocket-core run that just ended should be retried with RetroArch: it failed before any game frame,
/// nobody asked it to quit, and the reason isn't something RetroArch would miss as well (a BIOS) or do worse
/// with (a zip with several games, a damaged one: `archive::is_refusal`; a patch next to the game that doesn't apply,
/// where RetroArch would start the original: `softpatch::is_refusal`; the player is told what to do instead).
pub fn should_retry(exit_ok: bool, start: StartOutcome, quit_requested: bool, reason: Option<&str>) -> bool {
    let missing_bios = reason.is_some_and(|r| r.to_lowercase().contains("bios"));
    let refused = reason.is_some_and(|r| crate::archive::is_refusal(r) || crate::softpatch::is_refusal(r));
    // No GPU driver: the system's emulator needs the GPU just the same, fails at once, and its "damaged file" notice would
    // hide why (the RG556, 27.11.2026).
    let no_gpu = reason.is_some_and(needs_gpu_in);
    !exit_ok && start == StartOutcome::NoFrame && !quit_requested && !missing_bios && !refused && !no_gpu
}

/// Like [`should_retry`], refusing RetroArch fallback whenever soft patches exist for the game: RetroArch ignores
/// `patches/<Game>/`, ignores the player's Original choice, and writes to `Game.srm`, breaking per-patch save isolation.
pub fn should_retry_with_patches(exit_ok: bool, start: StartOutcome, quit_requested: bool, reason: Option<&str>, has_patches: bool) -> bool {
    !has_patches && should_retry(exit_ok, start, quit_requested, reason)
}

/// Shown when a soft-patched game fails to start on pocket-core and must not fall back to RetroArch.
pub fn patched_not_started_notice(name: &str) -> String {
    format!("{name} didn't start on pocket-core. Games with soft patches stay on pocket-core so your patch saves stay separate. Check the patch or switch to Original on the game card.")
}

/// pocket-core's reason when a game's core draws with the GPU and the device has no GPU driver (`soft_screen::no_gpu_driver`,
/// the RG556 while its kernel has no render node). pocket-core says it after "The graphics couldn't start: ".
pub const NO_GPU: &str = "this game needs the GPU, and this device has no GPU driver yet";

/// The exact diagnostic pocket-core writes to `ERROR_FILE` when [`NO_GPU`] stops a 3D core.
pub const NO_GPU_DIAGNOSTIC: &str = "The graphics couldn't start: this game needs the GPU, and this device has no GPU driver yet";

/// Whether a notice is pocket-core's exact [`NO_GPU_DIAGNOSTIC`] (not a ROM path or another error that happens to contain it).
pub fn needs_gpu_in(reason: &str) -> bool {
    reason.trim() == NO_GPU_DIAGNOSTIC
}

/// What pocket-ui says when a game couldn't start because pocket-core reported [`NO_GPU_DIAGNOSTIC`].
/// Not "the file may be damaged": the game is fine (27.11.2026, RG556: a 3D game and RetroArch's failed screen were told as a corrupt ROM).
pub fn no_gpu_notice(name: &str) -> String {
    format!("{name} didn't start. This device has no graphics driver for it yet. The game itself is fine.")
}

/// Whether a failed pocket-core start may retry with `next`, the route's next choice: only a real other emulator. pocket-core
/// again would fail again for ever; an empty name (the TrimUI Brick has no RetroArch) started nothing, exited at once, and
/// its "damaged file" notice hid why the game didn't start (a PSP game on the Brick, 20.11.2026).
pub fn retry_with(next: &str) -> bool {
    !next.is_empty() && next != "pocket-core"
}

/// A run that ends with an error this soon never got the game on the screen: a damaged file, a missing BIOS.
pub const NEVER_STARTED_SECS: u64 = 5;

/// Whether a run that just ended never started the game: it failed within `NEVER_STARTED_SECS` and nobody asked it
/// to quit. Such a run is no play session (it is not "last played", not in the switcher, not a game to continue).
pub fn never_started(exit_ok: bool, secs: u64, quit_requested: bool) -> bool {
    !exit_ok && secs < NEVER_STARTED_SECS && !quit_requested
}

/// Whether a PortMaster port run that just ended never started: its launch script usually exits 0 even when the game
/// died at once (a library missing), so the exit code says nothing; a port gone within `NEVER_STARTED_SECS` without Quit is no session.
pub fn port_never_started(secs: u64, quit_requested: bool) -> bool {
    secs < NEVER_STARTED_SECS && !quit_requested
}

/// What pocket-ui says when a port ended at once: files or libraries missing is the usual reason, not a damaged file or a BIOS.
pub fn port_not_started_notice(name: &str) -> String {
    format!("{name} didn't start. It may need files or libraries that aren't installed: reinstall it in Ports, or check log.txt in its folder.")
}

/// What pocket-ui says when a game that pocket-core doesn't host (RetroArch, a standalone emulator, the next choice
/// after pocket-core failed) never started: no one else tells the player, the screen just goes back to the shelf.
/// `missing_bios`: what `hostsys::HostSystem::missing_bios` says for the game's system. Then the files are known and
/// named, as Add games names them, instead of a guess between a damaged file and a BIOS.
pub fn not_started_notice(name: &str, missing_bios: Option<&str>) -> String {
    not_started_notice_on("", name, missing_bios)
}

/// Systems whose games never need a BIOS file: for them "damaged file" is the whole hint (new-user test 2026-10-30: a
/// Game Boy game was told to look for a BIOS file).
const NO_BIOS: &[&str] = &[
    "gb", "gbc", "gba", "nes", "famicom", "snes", "sfc", "megadrive", "genesis", "mastersystem", "gamegear", "sg-1000", "sg1000", "pcengine", "tg16", "atarilynx",
    "atari2600", "ngp", "ngpc", "wonderswan", "wonderswancolor", "virtualboy", "n64", "nds",
];

/// [`not_started_notice`] knowing the game's system: a system that needs no BIOS doesn't mention one.
pub fn not_started_notice_on(system: &str, name: &str, missing_bios: Option<&str>) -> String {
    match missing_bios {
        Some(bios) => format!("{name} didn't start. {bios}. BIOS files come from your own console."),
        None if NO_BIOS.contains(&system) => format!("{name} didn't start. The file may be damaged: copy the game to the card again."),
        // No path on a notice card (docs/DESIGN.md "Messages"): A leads to Game check, which names the files.
        None => format!("{name} didn't start. The file may be damaged, or the system needs a BIOS file."),
    }
}

/// A pocket-core run that failed at once where no other emulator is listed for the system: the likeliest reason, and what to do.
pub fn core_missing_notice(name: &str) -> String {
    format!("{name} didn't start. The system's core may not be installed: add it in RetroArch (Flatpak) > Online Updater > Core Downloader.")
}

/// A pocket-core start that failed with no reason of pocket-core's own: a missing core says so ("cannot open shared object
/// file", `missing_core_in`), a missing BIOS or a refused file too, so what is left is the emulator crashing while it loaded
/// the game (a SIGSEGV writes no error file). 20.11.2026: the OS images said "the system's core may not be installed" here.
pub fn core_crashed_notice(name: &str) -> String {
    format!("{name} didn't start. Its emulator crashed while loading the game. Try again; if it crashes again, copy the game to the card again.")
}

/// What pocket-ui says when a failed pocket-core start has no other emulator to retry with (`retry_with` is false for
/// `next`) and nothing explained it: on a system with none at all (`next` empty, the Brick) a damaged file or a BIOS,
/// else (pocket-core again, the OS images) the emulator crashed.
pub fn no_retry_notice(system: &str, name: &str, next: &str) -> String {
    if next.is_empty() {
        not_started_notice_on(system, name, None)
    } else {
        core_crashed_notice(name)
    }
}

/// shared object file") name it. Returns the core's name from such a line.
pub fn missing_core_in(reason: &str) -> Option<String> {
    let rest = reason.strip_prefix("load ")?;
    let file = rest.split(": ").next()?.rsplit('/').next()?;
    reason.contains("cannot open shared object file").then(|| file.strip_suffix("_libretro.so").unwrap_or(file).to_string())
}


/// Said instead of "the file may be damaged" (2026-11-02: a GBA game was called broken when only the emulator was missing).
pub fn core_missing_here(name: &str, core: &str) -> String {
    format!("{name} didn't start. Its emulator, the {core} core, isn't on this device. The game itself is fine.")
}


/// What pocket-ui tells the player when a game goes to the system's default emulator (`emulator`, as in
/// es_systems.cfg) for this launch.
pub fn notice(emulator: &str) -> String {
    let name = match emulator {
        "retroarch" => "RetroArch",
        "yabasanshiro" => "YabaSanshiro",
        "scummvm-sa" => "ScummVM",
        "pico-8" => "PICO-8",
        _ => "the system's emulator",
    };
    format!("This game didn't start on pocket-core, so it runs with {name} for this launch. Next time pocket-core will try again.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// 20.11.2026, Brick: PPSSPP crashed, the retry went to "" ("emulator , core "), which exited at once with a
    /// "damaged file" notice. Only a real other emulator is a retry.
    /// 20.11.2026, OS images: a core that crashed at the start (no error file) was told as "the system's core may not be
    /// installed: add it in RetroArch"; a missing core says so itself (`missing_core_in`), so this is a crash.
    #[test]
    fn a_crash_at_the_start_is_told_as_a_crash_not_a_missing_core() {
        let said = no_retry_notice("gba", "Metroid", "pocket-core");
        assert!(said.starts_with("Metroid didn't start.") && said.contains("crashed"), "{said}");
        assert!(!said.contains("may not be installed") && !said.contains("RetroArch"), "{said}");
        assert_eq!(said, core_crashed_notice("Metroid"));
        assert_eq!(no_retry_notice("gb", "Tetris", ""), not_started_notice_on("gb", "Tetris", None), "the Brick: no other emulator at all");
    }

    /// 27.11.2026, RG556 without a GPU driver: pocket-core refused a 3D game, the retry went to RetroArch, which couldn't
    /// open its screen either, and the shelf said the ROM may be corrupt. No retry, and the reason is the graphics.
    #[test]
    fn a_game_that_needs_the_gpu_on_a_device_without_its_driver_is_not_called_damaged() {
        let reason = format!("The graphics couldn't start: {NO_GPU}");
        assert_eq!(reason, NO_GPU_DIAGNOSTIC);
        assert!(needs_gpu_in(&reason));
        assert!(!should_retry(false, StartOutcome::NoFrame, false, Some(&reason)), "RetroArch needs the GPU just the same");
        let in_path = format!("cannot open /roms/n64/{NO_GPU}.z64");
        assert!(!needs_gpu_in(&in_path), "the phrase inside a ROM path is not pocket-core's graphics diagnostic");
        assert!(should_retry(false, StartOutcome::NoFrame, false, Some(&in_path)));
        let soft_override = "The graphics couldn't start: software rendering (POCKET_CORE_SOFTWARE) cannot run a 3D core";
        assert!(!needs_gpu_in(soft_override), "forced software mode is distinct from a missing driver");
        assert!(should_retry(false, StartOutcome::NoFrame, false, Some(soft_override)), "a viable retry stays allowed");
        assert!(should_retry(false, StartOutcome::NoFrame, false, Some("The graphics couldn't start: no EGL configuration.")), "other graphics trouble may still retry");
        let said = no_gpu_notice("Mario Kart 64");
        assert!(said.starts_with("Mario Kart 64 didn't start.") && said.contains("graphics driver") && !said.contains("damaged"), "{said}");
    }

    #[test]
    fn no_retry_without_another_emulator() {
        assert!(!retry_with(""), "an empty next choice starts nothing");
        assert!(!retry_with("pocket-core"), "pocket-core again fails again");
        assert!(retry_with("retroarch"));
    }

    #[test]
    fn a_system_without_a_bios_never_sends_the_player_looking_for_one() {
        let gb = not_started_notice_on("gb", "Tetris", None);
        assert!(!gb.contains("BIOS") && gb.contains("damaged"), "{gb}");
        assert!(not_started_notice_on("psx", "Crash", None).contains("BIOS"), "a system that may need one keeps the hint");
        assert!(not_started_notice_on("gb", "X", Some("Sega CD needs a BIOS file in roms/bios: a")).contains("needs a BIOS"));
    }

    #[test]
    fn clock_regression_crash_at_seven_seconds_is_not_a_failed_start() {
        // The device already displayed the game after 0.4 s, then pocket-core was killed at 7 s.
        assert!(!should_retry(false, StartOutcome::Shown, false, None), "a played game must keep its Continue route");
    }

    #[test]
    fn retries_only_confirmed_unrequested_start_failures() {
        assert!(should_retry(false, StartOutcome::NoFrame, false, None), "crash right at the start");
        assert!(should_retry(false, StartOutcome::NoFrame, false, Some("The core couldn't load this game.")));
        assert!(!should_retry(true, StartOutcome::NoFrame, false, None), "a clean exit");
        assert!(!should_retry(false, StartOutcome::Unknown, false, None), "missing evidence is never a start failure");
        assert!(!should_retry(false, StartOutcome::NoFrame, true, None), "killed because the player chose Quit");
        assert!(!should_retry(false, StartOutcome::NoFrame, false, Some("Sega CD needs a BIOS file in roms/bios")), "RetroArch needs it too");
        assert!(!should_retry_with_patches(false, StartOutcome::NoFrame, false, None, true), "soft-patched games must not fall back to RetroArch");
        assert!(should_retry_with_patches(false, StartOutcome::NoFrame, false, None, false));
        assert!(patched_not_started_notice("Chrono").contains("patch saves stay separate"));
        let zip = crate::archive::extract_rom(Path::new("/nonexistent.zip"), &[]).unwrap_err();
        assert!(should_retry(false, StartOutcome::NoFrame, false, Some(&zip)), "a zip pocket-core can't read at all may open in RetroArch");
        for refused in [
            "Game.zip holds 2 game files. Unpack it on a computer and keep only the one you want.",
            "Game.zip is damaged: the game inside doesn't match its checksum. Copy the file to the SD card again.",
        ] {
            assert!(!should_retry(false, StartOutcome::NoFrame, false, Some(refused)), "the zip's own problem is told, not passed on");
        }
    }


    #[test]
    fn a_missing_core_is_the_emulator_not_the_game() {
        let raw = "load /usr/lib/libretro/mgba_libretro.so: /usr/lib/libretro/mgba_libretro.so: cannot open shared object file: No such file or directory";
        assert_eq!(missing_core_in(raw).as_deref(), Some("mgba"));
        let said = core_missing_here("Test Game", "mgba");
        assert!(said.contains("emulator") && said.contains("mgba") && said.contains("game itself is fine") && !said.contains("damaged"), "{said}");
    }

    #[test]
    fn a_missing_core_is_told_in_words() {
        assert_eq!(
            core_missing_notice("Test Cartridge"),
            "Test Cartridge didn't start. The system's core may not be installed: add it in RetroArch (Flatpak) > Online Updater > Core Downloader."
        );
    }

    #[test]
    fn a_run_that_fails_at_once_never_started() {
        assert!(never_started(false, 0, false), "a damaged file: the emulator gives up at once");
        assert!(!never_started(true, 0, false), "a clean exit is a short play session, not a failure");
        assert!(!never_started(false, NEVER_STARTED_SECS, false), "a crash after a while was played");
        assert!(!never_started(false, 1, true), "Quit in the menu is not a failed start");
        assert_eq!(
            not_started_notice("Final Quest", None),
            "Final Quest didn't start. The file may be damaged, or the system needs a BIOS file."
        );
        // No path in a notice card (docs/DESIGN.md "Messages"); its A leads to Game check, and the
        // path named Add games beside it.
        assert!(!not_started_notice_on("psx", "Final Quest", None).contains('›'));
    }

    #[test]
    fn a_port_that_ends_at_once_never_started_whatever_its_exit_code() {
        assert!(port_never_started(1, false), "SDL Bomber without libmodplug: the script exits 0 after a second");
        assert!(!port_never_started(NEVER_STARTED_SECS, false), "played a while");
        assert!(!port_never_started(1, true), "Quit is not a failed start");
        assert_eq!(
            port_not_started_notice("SDL Bomber"),
            "SDL Bomber didn't start. It may need files or libraries that aren't installed: reinstall it in Ports, or check log.txt in its folder."
        );
    }

    /// A Sega CD game on a card without its BIOS (the first-day run, 2026-10-26): the start failed and the notice
    /// guessed "damaged, or a BIOS", while pocket-ui knew which files were missing. It names them now, in German too.
    #[test]
    fn a_missing_bios_is_named_not_guessed() {
        let dir = TestDir::new("fallback-bios");
        let missing = crate::hostsys::find("segacd").unwrap().missing_bios(&dir);
        let text = not_started_notice("Pocket CD Demo", missing.as_deref());
        assert_eq!(
            text,
            "Pocket CD Demo didn't start. Sega CD needs a BIOS file in roms/bios: bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin. BIOS files come from your own console."
        );
        let de = crate::i18n::german().translate(&text).expect("a German line");
        assert_eq!(
            de,
            "Pocket CD Demo wurde nicht gestartet. Sega CD braucht eine BIOS-Datei in roms/bios: bios_CD_U.bin, bios_CD_E.bin oder bios_CD_J.bin. BIOS-Dateien stammen von deiner eigenen Konsole."
        );
        // Add games names the same files: in German with "oder" there as well.
        assert_eq!(
            crate::i18n::german().translate(missing.as_deref().unwrap()).as_deref(),
            Some("Sega CD braucht eine BIOS-Datei in roms/bios: bios_CD_U.bin, bios_CD_E.bin oder bios_CD_J.bin")
        );
        // A system that needs none (or has it) keeps the general line.
        assert!(crate::hostsys::find("megadrive").unwrap().missing_bios(&dir).is_none());
    }

    #[test]
    fn notice_names_the_emulator_taking_over() {
        assert_eq!(notice("retroarch"), "This game didn't start on pocket-core, so it runs with RetroArch for this launch. Next time pocket-core will try again.");
        assert_eq!(notice("yabasanshiro"), "This game didn't start on pocket-core, so it runs with YabaSanshiro for this launch. Next time pocket-core will try again.");
        assert_eq!(notice("scummvm-sa"), "This game didn't start on pocket-core, so it runs with ScummVM for this launch. Next time pocket-core will try again.");
        assert_eq!(notice(""),"This game didn't start on pocket-core, so it runs with the system's emulator for this launch. Next time pocket-core will try again.");
    }

    #[test]
    fn fallback_is_only_for_the_immediate_retry_and_old_entries_are_retired() {
        let dir = TestDir::new("fallback-session");
        let rom = dir.join("Game.gba");
        let mut f = Fallback::load(&dir);
        f.add(&rom);
        assert!(f.contains(&rom));
        assert!(!Fallback::load(&dir).contains(&rom), "a restart returns to pocket-core");
        f.remove(&rom);
        assert!(!f.contains(&rom), "next launch tries pocket-core again");
        for old in [serde_json::json!([rom.to_string_lossy()]),
            serde_json::json!([{"path":rom.to_string_lossy(), "size":0, "mtime_ms":0}])] {
            crate::fsutil::write_json(&dir.join("fallback.json"), &old).unwrap();
            assert!(!Fallback::load(&dir).contains(&rom), "old 30-second guesses cannot hide progress");
            crate::fsutil::settle();
            assert_eq!(std::fs::read_to_string(dir.join("fallback.json")).unwrap().trim(), "[]");
        }
    }

    #[test]
    fn every_kind_of_pocket_moment_prevents_an_automatic_route_change() {
        let dir = TestDir::new("fallback-moments");
        let base = dir.join("Game");
        assert!(!has_moments(&base));
        let set = crate::states::StateSet::pocket_core(&base);
        let auto = crate::slots::auto_path(&base);
        let kept = [auto.clone(), crate::state_file::legacy_path(&auto).unwrap()]
            .map(|p| Path::new(&format!("{}.kept0", p.display())).to_path_buf());
        let paths = set.auto.into_iter().chain(set.slots).chain([set.undo]).chain(kept)
            .chain(crate::timeline::Name::all().map(|n| crate::timeline::path(&base, n)));
        for path in paths {
            std::fs::write(&path, b"moment").unwrap();
            assert!(has_moments(&base), "{} must remain reachable", path.display());
            assert_eq!(std::fs::read(&path).unwrap(), b"moment");
            std::fs::remove_file(path).unwrap();
        }
    }
}
