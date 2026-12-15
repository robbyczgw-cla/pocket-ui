//! Android's player and Options → Picture → Resolution, Earlier states and Restore defaults: its picture file
//! (`android/player/src/picture.rs`) keeps the choices, and the core gets the Resolution at the start by the rule pocket-core
//! follows on Linux (`render_scale::for_start`, `StartOption::place`).

#[path = "../android/player/src/picture.rs"]
#[allow(dead_code)]
mod picture;

use crate::render_scale::{range, range_for_core, Class};
use crate::testutil::TestDir;
use std::path::Path;

const KEY: &str = "0123456789abcdef";

/// The Mini V2 (SM8250) for each 3D system: nothing chosen gives the handheld's default to the core, a choice in the
/// player's Picture page goes in at the next start over an old Emulator-page value, for this console or this game.
#[test]
fn the_chosen_resolution_is_the_core_s_option_at_the_next_start() {
    let dir = TestDir::new("android-resolution");
    for (system, core, key, original, doubled) in [
        ("n64", "libmupen64plus_next_libretro.so", "mupen64plus-EnableNativeResFactor", "1", "2"),
        ("psp", "libppsspp_libretro.so", "ppsspp_internal_resolution", "480x272", "960x544"),
        ("dreamcast", "libflycast_libretro.so", "flycast_internal_resolution", "640x480", "1280x960"),
        ("psx", "libpcsx_rearmed_libretro.so", "pcsx_rearmed_neon_enhancement_enable", "disabled", "enabled"),
        ("nds", "libdsperate_libretro.so", "dsperate_gpu3d_scale", "1", "2"),
    ] {
        let r = range(Class::Sm8250, system);
        let core = Path::new(core);
        let start = |s: &picture::Settings, saved: &[(&'static str, &'static str)]| {
            let o = s.start_resolution(r, core).expect("the row is there");
            let mut options = saved.to_vec();
            o.place(&mut options);
            options.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
        };
        let mut s = picture::Settings::load(&dir, system, std::path::Path::new(KEY), Default::default());
        let default = if r.unwrap().default == 2 { doubled } else { original };
        assert_eq!(start(&s, &[]).as_deref(), Some(default), "{system}: nothing chosen, the handheld's default");
        // An Emulator-page value from before the row stays until the row is changed (Linux's rule).
        assert_eq!(start(&s, &[(key, "old")]).as_deref(), Some("old"), "{system}");

        for (factor, want) in [(1, original), (2, doubled)] {
            s.set_resolution(factor).unwrap();
            // The next start reads the file again.
            let again = picture::Settings::load(&dir, system, std::path::Path::new(KEY), Default::default());
            assert_eq!(again.resolution, Some(factor), "{system}");
            assert_eq!(start(&again, &[]).as_deref(), Some(want), "{system} {factor}x");
            assert_eq!(start(&again, &[(key, "old")]).as_deref(), Some(want), "{system} {factor}x over an Emulator-page value");
        }
        // Not measured here (another chip): no row, nothing set.
        assert!(s.start_resolution(None, core).is_none(), "{system}");
    }
}

#[test]
fn retroid_duo_dsperate_supports_2x_3x_4x_and_melonds_stays_untouched() {
    let dir = TestDir::new("android-duo-dsperate-resolution");
    let duo = crate::render_scale::android_class("CQ7790S", "").expect("CQ7790S class");
    let ds_range = range(duo, "nds").expect("DS resolution row on Android high-end class");
    assert_eq!(ds_range, crate::render_scale::Range { default: 2, max: 4 });
    let dsperate = Path::new("libdsperate_libretro.so");
    let melonds = Path::new("libmelondsds_libretro.so");
    let mut s = picture::Settings::load(&dir, "nds", Path::new(KEY), Default::default());
    // Default is 2x for DSperate, untouched for melonDS DS.
    let default = s.start_resolution(Some(ds_range), dsperate).expect("DSperate default");
    assert_eq!((default.key, default.value.as_str(), default.first), ("dsperate_gpu3d_scale", "2", false));
    assert!(s.start_resolution(Some(ds_range), melonds).is_none(), "melonDS DS must never receive dsperate_gpu3d_scale");
    // Explicit 1x, 2x, 3x, 4x choices persist and override saved options.
    for factor in 1u8..=4 {
        s.set_resolution(factor).unwrap();
        let reloaded = picture::Settings::load(&dir, "nds", Path::new(KEY), Default::default());
        let opt = reloaded.start_resolution(Some(ds_range), dsperate).expect("DSperate chosen factor");
        assert_eq!((opt.key, opt.value, opt.first), ("dsperate_gpu3d_scale", factor.to_string(), true));
        assert!(reloaded.start_resolution(Some(ds_range), melonds).is_none());
    }
}

#[test]
fn swanstation_resolution_scales_up_to_4x_on_android_player() {
    let dir = TestDir::new("android-swanstation-resolution");
    let core = Path::new("libswanstation_libretro.so");
    let key = "swanstation_GPU_ResolutionScale";
    let r = range_for_core(Class::Sm8250, "psx", "swanstation");
    assert_eq!(r, Some(crate::render_scale::Range { default: 2, max: 4 }));
    let mut s = picture::Settings::load(&dir, "psx", Path::new(KEY), Default::default());
    let start = |settings: &picture::Settings, saved: &[(&'static str, &'static str)]| {
        let o = settings.start_resolution(r, core).expect("SwanStation has a Resolution row");
        let mut options = saved.to_vec();
        o.place(&mut options);
        options.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
    };
    assert_eq!(start(&s, &[]).as_deref(), Some("2"), "default 2x on Snapdragon handhelds");
    assert_eq!(start(&s, &[(key, "3")]).as_deref(), Some("3"), "saved Emulator-page choice stays until row changes");
    for factor in 1..=4u8 {
        s.set_resolution(factor).unwrap();
        let again = picture::Settings::load(&dir, "psx", Path::new(KEY), Default::default());
        assert_eq!(again.resolution, Some(factor));
        assert_eq!(start(&again, &[(key, "1")]).as_deref(), Some(factor.to_string().as_str()), "SwanStation {factor}x");
    }
    assert!(s.start_resolution(None, core).is_none());
}

#[test]
fn retroid_duo_azahar_and_dolphin_scale_from_1x_to_4x_with_2x_default() {
    let dir = TestDir::new("android-duo-azahar-dolphin-resolution");
    let duo = crate::render_scale::android_class("CQ7790S", "").expect("CQ7790S class");
    for (system, lib, key) in [
        ("3ds", "libazahar_libretro.so", "citra_resolution_factor"),
        ("gamecube", "libdolphin_libretro.so", "dolphin_efb_scale"),
        ("wii", "libdolphin_libretro.so", "dolphin_efb_scale"),
    ] {
        let r = range(duo, system).unwrap_or_else(|| panic!("{system}: missing Duo resolution range"));
        assert_eq!(r, crate::render_scale::Range { default: 2, max: 4 }, "{system}");
        let core = Path::new(lib);
        let mut s = picture::Settings::load(&dir, system, Path::new(KEY), Default::default());
        let def = s.start_resolution(Some(r), core).expect("default option");
        assert_eq!((def.key, def.value.as_str(), def.first), (key, "2", false), "{system} default");
        for factor in 1u8..=4 {
            s.set_resolution(factor).unwrap();
            let reloaded = picture::Settings::load(&dir, system, Path::new(KEY), Default::default());
            let opt = reloaded.start_resolution(Some(r), core).expect("chosen option");
            assert_eq!((opt.key, opt.value, opt.first), (key, factor.to_string(), true), "{system} {factor}x");
        }
    }
}

#[test]
fn dreamcast_resolution_configures_both_flycast_option_names() {
    let dir = TestDir::new("android-dreamcast-resolution");
    let core = Path::new("libflycast_libretro.so");
    let rom = Path::new(KEY);
    let load = || picture::Settings::load(&dir, "dreamcast", rom, Default::default());
    let r = range(Class::Sm8250, "dreamcast");
    let keys = ["flycast_internal_resolution", "reicast_internal_resolution"];
    let saved = [(keys[1], "640x480")];
    let start = |settings: &picture::Settings, previous: &[(&'static str, &'static str)]| {
        let resolution = settings.start_resolution(r, core).expect("Dreamcast has a Resolution row");
        let mut options = previous.to_vec();
        resolution.place(&mut options);
        options.sort_unstable_by_key(|(key, _)| *key);
        options.into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect::<Vec<_>>()
    };
    let chosen = |value: &str| keys.map(|key| (key.to_owned(), value.to_owned()));

    assert_eq!(start(&load(), &[]), chosen("1280x960"));
    assert_eq!(start(&load(), &saved), [(keys[0].into(), "1280x960".into()), (keys[1].into(), "640x480".into())]);
    for (factor, value) in [(1, "640x480"), (2, "1280x960")] {
        load().set_resolution(factor).unwrap();
        assert_eq!(start(&load(), &saved), chosen(value));
    }
    assert!(keys.iter().all(|key| crate::render_scale::CORE_KEYS.contains(key)));
}

/// Earlier states starts as Linux's does (Off for the big states) and a choice is kept; Restore defaults takes every
/// choice of the console and the game away.
#[test]
fn earlier_and_restore_defaults_keep_and_clear_the_choices() {
    let dir = TestDir::new("android-restore");
    let mut s = picture::Settings::load(&dir, "n64", std::path::Path::new(KEY), Default::default());
    assert!(!s.earlier_on("n64") && s.earlier_on("gba"));
    s.set_earlier(true).unwrap();
    s.set_resolution(1).unwrap();
    // Keep for starts on this game, as Linux's menu with nothing saved.
    s.set_earlier(true).unwrap();
    let saved = picture::Settings::load(&dir, "n64", std::path::Path::new(KEY), Default::default());
    assert!(saved.earlier_on("n64") && saved.for_game());
    assert_eq!(saved.resolution, Some(1));

    s.restore_defaults().unwrap();
    assert!(!s.earlier_on("n64") && s.for_game() && s.resolution.is_none());
    let fresh = picture::Settings::load(&dir, "n64", std::path::Path::new(KEY), Default::default());
    assert!(!fresh.earlier_on("n64") && fresh.resolution.is_none() && fresh.for_game() && !fresh.over_game);
    // Linux's defaults: Integer, no frame, Clean.
    assert_eq!((fresh.scaling, fresh.frame, fresh.variant("n64").1), (1, 0, crate::video::Effect::None));
    assert!(!dir.join("game-settings/n64.json").exists() && !dir.join(format!("game-settings/n64/{KEY}.json")).exists());
}

/// Options › Controls on Android keeps its choices where Linux keeps them (`ctl.*` in `game-settings`, as
/// `emu_menu::control_step`): for this game, or after Keep for → This console for every game of the console; Linux's own
/// `options::GameSettings` reads the very values (one file for both), and Restore defaults takes them away. Until 18.11.2026
/// the player kept them in a file of its own, per game only.
#[test]
fn the_button_choices_are_kept_in_linux_s_files_for_the_game_or_the_console() {
    use crate::controls::{ControlsChange, ControlsPage, Mapping, KEY_PREFIX};
    let dir = TestDir::new("android-controls-keep");
    let rom = Path::new("/sdcard/ROMs/snes/Super Metroid.sfc");
    let load = |rom: &Path| picture::Settings::load(&dir, "snes", rom, Default::default());
    // A one step on: it presses B, which swaps (`ControlsPage::step`), kept as the player's step_control keeps it.
    let mut s = load(rom);
    let mut page = ControlsPage { mapping: Mapping::from_values("snes", &s.values()), targets: crate::controls::targets_from(&[]), system: "snes".into(), browse: None };
    let ControlsChange::Set(entries) = page.step(page.stick_rows(), 1) else { panic!("a button row") };
    let set: Vec<(String, String)> = entries.iter().map(|(k, v, _)| (format!("{KEY_PREFIX}{k}"), v.clone())).collect();
    s.set_controls(&set, &[], false).unwrap();
    assert!(s.for_game(), "Keep for starts on this game, as Linux's");
    // The next start of this game has the choice; Linux's settings of the same game read it too.
    let again = load(rom);
    assert_eq!(Mapping::from_values("snes", &again.values()), page.mapping);
    let linux = crate::options::GameSettings::load(&dir, "snes", rom);
    assert_eq!(Mapping::from_values("snes", &linux.values), page.mapping, "one file for both");
    // Another game of the console: its own buttons, until Keep for says This console.
    let other = Path::new("/sdcard/ROMs/snes/Chrono Trigger.sfc");
    assert_eq!(Mapping::from_values("snes", &load(other).values()), Mapping::defaults("snes"));
    let mut s = load(rom);
    s.change(picture::ROWS - 1, 1).unwrap();
    assert!(!s.for_game());
    // This game's file still wins for itself (Linux's `GameSettings::load`); a game without one takes the console's.
    assert_eq!(Mapping::from_values("snes", &load(other).values()), page.mapping, "the console's choice reaches its other games");
    // Reset controls takes every ctl.* away; Restore defaults the files.
    let mut s = load(other);
    s.set_controls(&[], &[], true).unwrap();
    assert!(!s.values().keys().any(|k| k.starts_with(KEY_PREFIX)));
    let mut s = load(rom);
    s.restore_defaults().unwrap();
    assert_eq!(Mapping::from_values("snes", &load(rom).values()), Mapping::defaults("snes"));
}

#[test]
fn android_ds_actions_keep_game_and_system_assignments() {
    use crate::controls::{Mapping, KEY_PREFIX};
    let dir = TestDir::new("android-ds-actions");
    let rom = Path::new("/sdcard/ROMs/nds/Mario.nds");
    let load = |rom: &Path| picture::Settings::load(&dir, "nds", rom, Default::default());
    let mut game = load(rom);
    game.set_controls(&[("ctl.select".into(), "ds_stylus".into()), ("ctl.x".into(), "ds_layout".into())], &[], false).unwrap();
    let mapping = Mapping::from_values("nds", &load(rom).values());
    assert_eq!(mapping.target[2], Some(crate::ds_pad::STYLUS));
    assert_eq!(mapping.target[9], Some(crate::ds_pad::LAYOUT));
    game.change(picture::ROWS - 1, 1).unwrap();
    let other = Path::new("/sdcard/ROMs/nds/Kart.nds");
    assert_eq!(Mapping::from_values("nds", &load(other).values()), mapping);
    let mut other = load(other);
    other.set_controls(&[], &[], true).unwrap();
    assert!(!other.values().keys().any(|k| k.starts_with(KEY_PREFIX)));
    let mut original = load(rom);
    original.restore_defaults().unwrap();
    assert_eq!(Mapping::from_values("nds", &load(rom).values()), Mapping::defaults("nds"));
}

/// Android per-game core options (`opt.*` in `game-settings`) and `Keep for` parity with Linux:
/// tweaking one N64 game's emulator option stays in that game's own file and never overrides another game's profile,
/// toggling `Keep for` moves `opt.*` cleanly between game and console, and `Restore defaults` clears `opt.*` while
/// `OptionSet::reload(&[])` brings back the game's recommended profile.
#[test]
fn android_core_options_save_per_game_and_restore_to_recommended_profile() {
    use crate::core_options::{self, OptionDef, OptionLayers, OptionSet};

    let dir = TestDir::new("android-per-game-core-opts");
    let snap = Path::new("/sdcard/ROMs/n64/Pokemon Snap (USA).z64");
    let paper = Path::new("/sdcard/ROMs/n64/Paper Mario (USA).z64");

    let mut snap_pic = picture::Settings::load(&dir, "n64", snap, Default::default());
    assert!(snap_pic.for_game());
    assert!(snap_pic.core_options().is_empty());

    // Manual user override for Pokemon Snap only -> written to game-settings/n64/Pokemon Snap (USA).json.
    snap_pic.set_core_option("mupen64plus-EnableCopyColorToRDRAM", Some("Off")).unwrap();
    assert!(dir.join("game-settings/n64/Pokemon Snap (USA).json").exists());
    assert!(!dir.join("game-settings/n64.json").exists());

    // Reloading Pokemon Snap sees the user override; Paper Mario stays completely untouched!
    let snap_reloaded = picture::Settings::load(&dir, "n64", snap, Default::default());
    assert_eq!(snap_reloaded.core_option("mupen64plus-EnableCopyColorToRDRAM").as_deref(), Some("Off"));
    assert_eq!(snap_reloaded.core_options(), vec![("mupen64plus-EnableCopyColorToRDRAM".into(), "Off".into())]);
    // Linux GameSettings reads the exact same file.
    let linux_snap = crate::options::GameSettings::load(&dir, "n64", snap);
    assert_eq!(core_options::saved_from(&linux_snap.values), snap_reloaded.core_options());

    let paper_pic = picture::Settings::load(&dir, "n64", paper, Default::default());
    assert!(paper_pic.core_options().is_empty(), "Paper Mario must never inherit Pokemon Snap's per-game opt.* tweak");

    // Verify OptionSet on Paper Mario still gets Paper Mario's recommended profile while Pokemon Snap honors user Off.
    let make_def = |key: &str, vals: &[&str], def_v: &str| OptionDef {
        key: key.into(),
        label: key.into(),
        values: vals.iter().map(|v| (v.to_string(), v.to_string())).collect(),
        default: def_v.into(),
        visible: true,
        ..Default::default()
    };
    let defs = || {
        vec![
            make_def("mupen64plus-EnableCopyColorToRDRAM", &["Off", "Sync", "Async"], "Async"),
            make_def("mupen64plus-EnableCopyAuxToRDRAM", &["False", "True"], "False"),
            make_def("mupen64plus-ThreadedRenderer", &["False", "True"], "False"),
        ]
    };

    let snap_res = crate::game_profiles::resolve(
        "n64",
        "mupen64plus_next",
        &crate::game_profiles::RomIdentity::from_stem("Pokemon Snap (USA)"),
        crate::device_tier::DeviceTier::Mid,
        crate::game_profiles::Capabilities::default(),
    );
    let mut snap_opts = OptionSet::with_layers(
        core_options::android_curation("mupen64plus_next"),
        &OptionLayers {
            underlay: vec![],
            recommended: snap_res.tier_owned_pairs(),
            game_profile: snap_res.game_owned_pairs(),
            saved: snap_reloaded.core_options(),
        },
    );
    snap_opts.declare(vec![], defs());
    assert_eq!(snap_opts.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Off"), "Pokemon Snap uses saved user choice");

    let paper_res = crate::game_profiles::resolve(
        "n64",
        "mupen64plus_next",
        &crate::game_profiles::RomIdentity::from_stem("Paper Mario (USA)"),
        crate::device_tier::DeviceTier::Mid,
        crate::game_profiles::Capabilities::default(),
    );
    let mut paper_opts = OptionSet::with_layers(
        core_options::android_curation("mupen64plus_next"),
        &OptionLayers {
            underlay: vec![],
            recommended: paper_res.tier_owned_pairs(),
            game_profile: paper_res.game_owned_pairs(),
            saved: paper_pic.core_options(),
        },
    );
    paper_opts.declare(vec![], defs());
    assert_eq!(paper_opts.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Sync"), "Paper Mario keeps its profile intact");

    // Keep for -> Every N64 game moves opt.* to the console file so other games inherit it.
    let mut snap_toggle = picture::Settings::load(&dir, "n64", snap, Default::default());
    snap_toggle.change(picture::ROWS - 1, 1).unwrap();
    assert!(!snap_toggle.for_game());
    assert_eq!(
        picture::Settings::load(&dir, "n64", paper, Default::default()).core_option("mupen64plus-EnableCopyColorToRDRAM").as_deref(),
        Some("Off"),
    );

    // Restore defaults clears opt.* files and reload(&[]) returns Pokemon Snap to recommended "Sync"!
    snap_toggle.restore_defaults().unwrap();
    assert!(picture::Settings::load(&dir, "n64", snap, Default::default()).core_options().is_empty());
    assert!(snap_opts.reload(&[]));
    assert_eq!(snap_opts.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Sync"), "Restore defaults restores recommended profile");

    // Stepping an option back to recommended removes opt.<key> instead of pinning it.
    let mut snap_clear = picture::Settings::load(&dir, "n64", snap, Default::default());
    snap_clear.set_core_option("mupen64plus-EnableCopyColorToRDRAM", Some("Async")).unwrap();
    assert_eq!(snap_clear.core_option("mupen64plus-EnableCopyColorToRDRAM").as_deref(), Some("Async"));
    snap_clear.set_core_option("mupen64plus-EnableCopyColorToRDRAM", None).unwrap();
    assert_eq!(picture::Settings::load(&dir, "n64", snap, Default::default()).core_option("mupen64plus-EnableCopyColorToRDRAM"), None);
}

/// Lossless one-time atomic migration from legacy Android `core-options/<system>[-core].json` into
/// `game-settings/<system>.json` and existing per-game files, leaving a `.migrated` backup and never
/// overwriting existing explicit `opt.*` choices or losing data on corrupt files.
#[test]
fn file_source_rule_android_core_options_migration() {
    let dir = TestDir::new("android-core-opts-migrate");
    let settings_dir = dir.join("handheld");
    let legacy_dir = dir.join("core-options");
    std::fs::create_dir_all(&legacy_dir).unwrap();

    assert_eq!(picture::legacy_core_options_name("n64", Path::new("libmupen64plus_next_libretro.so")), "n64.json");
    assert_eq!(picture::legacy_core_options_name("psx", Path::new("libswanstation_libretro.so")), "psx-swanstation.json");
    assert_eq!(picture::legacy_core_options_name("gba", Path::new("libarmgba_libretro.so")), "gba-armgba.json");
    assert_eq!(picture::legacy_core_options_name("gba", Path::new("libgba_ds_libretro.so")), "gba-gba_ds.json");
    assert_eq!(picture::legacy_core_options_name("gbc", Path::new("libgambatte_libretro.so")), "gbc-gambatte.json");

    // Pre-existing per-game picture file (has scaling + one explicit opt.* that must NOT be overwritten).
    let zelda = Path::new("/sdcard/ROMs/n64/Zelda.z64");
    let mario = Path::new("/sdcard/ROMs/n64/Mario 64.z64");
    let mut zelda_pre = picture::Settings::load(&settings_dir, "n64", zelda, Default::default());
    zelda_pre.set_values(&[("scaling", "fullscreen".into())]).unwrap();
    zelda_pre.set_core_option("mupen64plus-CountPerOp", Some("2")).unwrap();

    // Legacy per-system file from before per-game storage.
    let legacy = legacy_dir.join("n64.json");
    let seed = br#"{"mupen64plus-CountPerOp":"1","mupen64plus-BilinearMode":"3point"}"#;
    std::fs::write(&legacy, seed).unwrap();

    assert!(picture::migrate_core_options(&settings_dir, "n64", &legacy), "first run migrates");
    assert!(legacy.exists(), "shared legacy file stays intact for other Android launch paths");
    assert!(picture::core_options_migration_marker(&settings_dir, "n64", &legacy).exists(), "per-settings_dir marker written");
    assert!(!picture::migrate_core_options(&settings_dir, "n64", &legacy), "second run in same settings_dir is a no-op");

    // Game without its own file inherits migrated options from console game-settings/n64.json.
    let mario_loaded = picture::Settings::load(&settings_dir, "n64", mario, Default::default());
    assert_eq!(mario_loaded.core_option("mupen64plus-CountPerOp").as_deref(), Some("1"));
    assert_eq!(mario_loaded.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));

    // Existing per-game file keeps its picture choice AND its existing explicit opt.*, while inheriting missing legacy keys!
    let zelda_loaded = picture::Settings::load(&settings_dir, "n64", zelda, Default::default());
    assert_eq!(zelda_loaded.value("scaling"), Some("fullscreen"));
    assert_eq!(zelda_loaded.core_option("mupen64plus-CountPerOp").as_deref(), Some("2"), "existing opt.* wins over legacy");
    assert_eq!(zelda_loaded.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"), "missing legacy key merged into existing per-game file");

    // Fault policy sweep: missing, empty, truncated, bit-flipped, and invalid UTF-8 legacy files never panic or corrupt.
    for (label, bytes) in crate::file_faults::faults(seed) {
        let sub = dir.join(format!("fault-{label}"));
        let lp = sub.join("core-options/n64.json");
        if let Some(b) = bytes {
            std::fs::create_dir_all(lp.parent().unwrap()).unwrap();
            std::fs::write(&lp, b).unwrap();
        }
        let migrated = picture::migrate_core_options(&sub, "n64", &lp);
        if label == "valid" {
            assert!(migrated);
            assert_eq!(
                picture::Settings::load(&sub, "n64", mario, Default::default()).core_option("mupen64plus-BilinearMode").as_deref(),
                Some("3point"),
            );
        }
    }
}

/// Both Android launch paths (Handheld view `settings_dir = <data>/handheld` and Mobile view
/// `settings_dir = <data>`) share one legacy `<data>/core-options/<system>[-core].json`. Running either path first
/// must never destroy the shared legacy options for the other path, and Restore defaults in one path must not
/// resurrect legacy options on the next start.
#[test]
fn android_core_options_migration_preserves_legacy_for_both_launch_paths() {
    for handheld_first in [true, false] {
        let dir = TestDir::new(if handheld_first { "android-migrate-hh-first" } else { "android-migrate-mob-first" });
        let handheld_dir = dir.join("handheld");
        let mobile_dir = dir.to_path_buf();
        let legacy = dir.join("core-options/n64.json");
        let legacy_bak = crate::fsutil::backup_path(&legacy);
        let seed = br#"{"mupen64plus-BilinearMode":"3point","mupen64plus-CountPerOp":"1"}"#;
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, seed).unwrap();
        std::fs::write(&legacy_bak, seed).unwrap();

        let (first_dir, second_dir) = if handheld_first {
            (handheld_dir.as_path(), mobile_dir.as_path())
        } else {
            (mobile_dir.as_path(), handheld_dir.as_path())
        };
        let rom = Path::new("/sdcard/ROMs/n64/Mario 64.z64");

        // First launch path migrates cleanly and leaves the shared legacy file and backup untouched.
        assert!(picture::migrate_core_options(first_dir, "n64", &legacy));
        assert_eq!(std::fs::read(&legacy).unwrap(), seed);
        assert_eq!(std::fs::read(&legacy_bak).unwrap(), seed);
        assert_eq!(
            picture::Settings::load(first_dir, "n64", rom, Default::default()).core_option("mupen64plus-BilinearMode").as_deref(),
            Some("3point"),
        );
        // Second start in the first path is a no-op, even after Restore defaults deletes game-settings/n64.json.
        assert!(!picture::migrate_core_options(first_dir, "n64", &legacy));
        picture::Settings::load(first_dir, "n64", rom, Default::default()).restore_defaults().unwrap();
        assert!(!picture::migrate_core_options(first_dir, "n64", &legacy), "Restore defaults stays cleared");
        assert_eq!(picture::Settings::load(first_dir, "n64", rom, Default::default()).core_option("mupen64plus-BilinearMode"), None);

        // Other launch path starts later and still migrates the exact same legacy options!
        assert!(picture::migrate_core_options(second_dir, "n64", &legacy));
        let other = picture::Settings::load(second_dir, "n64", Path::new(KEY), Default::default());
        assert_eq!(other.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));
        assert_eq!(other.core_option("mupen64plus-CountPerOp").as_deref(), Some("1"));
        assert!(!picture::migrate_core_options(second_dir, "n64", &legacy));
    }
}

/// A `play_on`-only per-game file inherits the console's picture and control settings. Migrating legacy
/// `opt.*` options must keep that file separate-only so it inherits console picture, controls, and migrated `opt.*`
/// without becoming a full game override.
#[test]
fn android_core_options_migration_preserves_play_on_only_inheritance() {
    use std::collections::BTreeMap;

    let dir = TestDir::new("android-migrate-play-on-inherit");
    let settings_dir = dir.join("handheld");
    let mario = Path::new("/sdcard/ROMs/n64/Mario 64.z64");
    let zelda = Path::new("/sdcard/ROMs/n64/Zelda.z64");

    // Console has picture + control settings.
    let console_files = crate::game_settings::Files::new(&settings_dir, "n64", mario);
    assert!(console_files.save_for_console(&BTreeMap::from([
        ("scaling".into(), "aspect".into()),
        ("effect".into(), "crt".into()),
        ("ctl.a".into(), "b".into()),
    ])));
    // Mario 64 only sets `play_on` (separate-only file, inherits console picture/controls).
    assert!(console_files.set_game_separate("play_on", Some("lower")));
    // Zelda has a real picture override + `play_on`.
    let zelda_files = crate::game_settings::Files::new(&settings_dir, "n64", zelda);
    assert!(zelda_files.save_for_game(&BTreeMap::from([
        ("scaling".into(), "fullscreen".into()),
        ("play_on".into(), "lower".into()),
    ])));

    let legacy = dir.join("core-options/n64.json");
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, br#"{"mupen64plus-BilinearMode":"3point"}"#).unwrap();

    assert!(picture::migrate_core_options(&settings_dir, "n64", &legacy));

    // Mario 64's file must remain play_on-only (not promoted to full override with opt.*).
    let raw_mario: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&console_files.game_file()).unwrap();
    assert_eq!(raw_mario, BTreeMap::from([("play_on".into(), "lower".into())]));

    // Loading Mario 64 via game_settings::Files, options::GameSettings, and picture::Settings inherits ALL console settings + opt.* + play_on!
    let (mario_vals, mario_level) = console_files.read();
    assert_eq!(mario_level, crate::game_settings::Level::Console);
    assert_eq!(mario_vals.get("scaling").map(String::as_str), Some("aspect"));
    assert_eq!(mario_vals.get("effect").map(String::as_str), Some("crt"));
    assert_eq!(mario_vals.get("ctl.a").map(String::as_str), Some("b"));
    assert_eq!(mario_vals.get("opt.mupen64plus-BilinearMode").map(String::as_str), Some("3point"));
    assert_eq!(mario_vals.get("play_on").map(String::as_str), Some("lower"));

    let mario_pic = picture::Settings::load(&settings_dir, "n64", mario, Default::default());
    assert!(!mario_pic.for_game(), "stays at Console level");
    assert_eq!(mario_pic.value("scaling"), Some("aspect"));
    assert_eq!(mario_pic.value("effect"), Some("crt"));
    assert_eq!(mario_pic.value("ctl.a"), Some("b"));
    assert_eq!(mario_pic.value("play_on"), Some("lower"));
    assert_eq!(mario_pic.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));

    // Later console picture changes continue reaching Mario 64.
    let mut updated_console: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&console_files.console_file()).unwrap();
    updated_console.insert("scaling".into(), "native".into());
    crate::fsutil::write_json(&console_files.console_file(), &updated_console).unwrap();
    let mario_after = picture::Settings::load(&settings_dir, "n64", mario, Default::default());
    assert_eq!(mario_after.value("scaling"), Some("native"));
    assert_eq!(mario_after.value("play_on"), Some("lower"));
    assert_eq!(mario_after.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));

    // Meanwhile, Zelda's full game override keeps its own scaling and receives the migrated opt.*.
    let zelda_pic = picture::Settings::load(&settings_dir, "n64", zelda, Default::default());
    assert!(zelda_pic.for_game());
    assert_eq!(zelda_pic.value("scaling"), Some("fullscreen"));
    assert_eq!(zelda_pic.value("play_on"), Some("lower"));
    assert_eq!(zelda_pic.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));
}

/// Migration must never treat an existing unreadable or corrupt target as empty and overwrite it,
/// and must never delete the legacy file or its backup when any read, write, or marker step fails.
#[test]
fn android_core_options_migration_aborts_without_data_loss_on_errors() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("android-migrate-no-data-loss");
    let seed = br#"{"mupen64plus-BilinearMode":"3point"}"#;
    let setup_legacy = |sub: &Path| {
        let legacy = sub.join("core-options/n64.json");
        let bak = crate::fsutil::backup_path(&legacy);
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, seed).unwrap();
        std::fs::write(&bak, seed).unwrap();
        (legacy, bak)
    };

    // Case A: Corrupt console target file with no valid backup must NOT be treated as empty and overwritten.
    {
        let sub = dir.join("corrupt-target");
        let (legacy, bak) = setup_legacy(&sub);
        let console_file = sub.join("game-settings/n64.json");
        std::fs::create_dir_all(console_file.parent().unwrap()).unwrap();
        let corrupt = b"{not-valid-json";
        std::fs::write(&console_file, corrupt).unwrap();

        assert!(!picture::migrate_core_options(&sub, "n64", &legacy), "corrupt target aborts migration");
        assert_eq!(std::fs::read(&console_file).unwrap(), corrupt, "existing corrupt target never overwritten");
        assert_eq!(std::fs::read(&legacy).unwrap(), seed, "legacy kept intact");
        assert_eq!(std::fs::read(&bak).unwrap(), seed, "legacy backup kept intact");
        assert!(!picture::core_options_migration_marker(&sub, "n64", &legacy).exists());
    }

    // Case B: Existing unreadable (chmod 000) per-game target aborts before touching console or game files.
    // (Skip chmod check only if running as root where DAC_OVERRIDE ignores 000.)
    if unsafe { libc::geteuid() } != 0 {
        let sub = dir.join("chmod-target");
        let (legacy, bak) = setup_legacy(&sub);
        let console_file = sub.join("game-settings/n64.json");
        let game_file = sub.join("game-settings/n64/Zelda.json");
        std::fs::create_dir_all(game_file.parent().unwrap()).unwrap();
        let console_before = br#"{"scaling":"aspect"}"#;
        let game_before = br#"{"scaling":"fullscreen"}"#;
        std::fs::write(&console_file, console_before).unwrap();
        std::fs::write(&game_file, game_before).unwrap();
        std::fs::set_permissions(&game_file, std::fs::Permissions::from_mode(0o000)).unwrap();

        let migrated = picture::migrate_core_options(&sub, "n64", &legacy);
        std::fs::set_permissions(&game_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert!(!migrated, "unreadable per-game file must abort migration");
        assert_eq!(std::fs::read(&game_file).unwrap(), game_before, "unreadable game file never overwritten");
        assert_eq!(std::fs::read(&console_file).unwrap(), console_before, "console file untouched when Phase 1 aborts");
        assert_eq!(std::fs::read(&legacy).unwrap(), seed, "legacy kept intact");
        assert_eq!(std::fs::read(&bak).unwrap(), seed, "legacy backup kept intact");

        // Once readable again, migration succeeds cleanly and preserves Zelda's picture override.
        assert!(picture::migrate_core_options(&sub, "n64", &legacy));
        let zelda = picture::Settings::load(&sub, "n64", Path::new("Zelda.z64"), Default::default());
        assert_eq!(zelda.value("scaling"), Some("fullscreen"));
        assert_eq!(zelda.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));
    }

    // Case C: Target write failure and marker write failure must abort cleanly without deleting legacy file or backup.
    {
        let sub = dir.join("write-fail");
        let (legacy, bak) = setup_legacy(&sub);
        let settings_folder = sub.join("game-settings");
        crate::fsutil::card_refuses(&settings_folder, libc::ENOSPC);
        let target_failed = picture::migrate_core_options(&sub, "n64", &legacy);
        crate::fsutil::card_works_again(&settings_folder);

        assert!(!target_failed, "target write failure returns false");
        assert_eq!(std::fs::read(&legacy).unwrap(), seed, "legacy file never deleted on target write failure");
        assert_eq!(std::fs::read(&bak).unwrap(), seed, "legacy backup never deleted on target write failure");
        assert!(!picture::core_options_migration_marker(&sub, "n64", &legacy).exists());

        let marker = picture::core_options_migration_marker(&sub, "n64", &legacy);
        let marker_dir = marker.parent().unwrap().to_path_buf();
        crate::fsutil::card_refuses(&marker_dir, libc::ENOSPC);
        let marker_failed = picture::migrate_core_options(&sub, "n64", &legacy);
        crate::fsutil::card_works_again(&marker_dir);

        assert!(!marker_failed, "marker write failure returns false");
        assert_eq!(std::fs::read(&legacy).unwrap(), seed, "legacy file never deleted on marker write failure");
        assert_eq!(std::fs::read(&bak).unwrap(), seed, "legacy backup never deleted on marker write failure");
        assert!(!marker.exists());

        assert!(picture::migrate_core_options(&sub, "n64", &legacy), "retry succeeds once writes work again");
        assert_eq!(std::fs::read(&legacy).unwrap(), seed, "legacy file still preserved");
        assert_eq!(std::fs::read(&bak).unwrap(), seed, "legacy backup still preserved");
        assert!(marker.exists());
    }

    // Case D: Restore defaults after a failed migration marks the legacy file done so the next start never re-imports it.
    {
        let sub = dir.join("restore-after-fail");
        let (legacy, _) = setup_legacy(&sub);
        let settings_folder = sub.join("game-settings");
        crate::fsutil::card_refuses(&settings_folder, libc::ENOSPC);
        assert!(!picture::migrate_core_options(&sub, "n64", &legacy), "initial migration fails");
        crate::fsutil::card_works_again(&settings_folder);
        assert!(!picture::core_options_migration_marker(&sub, "n64", &legacy).exists());

        let mut s = picture::Settings::load(&sub, "n64", Path::new("Zelda.z64"), Default::default())
            .with_legacy_options(legacy.clone());
        s.restore_defaults().unwrap();

        assert!(picture::core_options_migration_marker(&sub, "n64", &legacy).exists(), "restore_defaults writes migration marker");
        assert!(!picture::migrate_core_options(&sub, "n64", &legacy), "subsequent launch must not re-import legacy options");
        let after = picture::Settings::load(&sub, "n64", Path::new("Zelda.z64"), Default::default());
        assert_eq!(after.core_option("mupen64plus-BilinearMode"), None);
    }

    // Case E: A per-game file present only as `.json.bak` is discovered, migrated, and restored to both `.json` and `.json.bak`.
    {
        let sub = dir.join("bak-only-game");
        let (legacy, _) = setup_legacy(&sub);
        let game_dir = sub.join("game-settings/n64");
        std::fs::create_dir_all(&game_dir).unwrap();
        let bak_only = game_dir.join("Zelda.json.bak");
        std::fs::write(&bak_only, br#"{"scaling":"fullscreen"}"#).unwrap();

        assert!(picture::migrate_core_options(&sub, "n64", &legacy));
        assert!(game_dir.join("Zelda.json").exists(), "primary game file restored from .json.bak");
        let zelda = picture::Settings::load(&sub, "n64", Path::new("Zelda.z64"), Default::default());
        assert_eq!(zelda.value("scaling"), Some("fullscreen"));
        assert_eq!(zelda.core_option("mupen64plus-BilinearMode").as_deref(), Some("3point"));
    }

    // Case F: Backup write failure during migration returns false and refuses to record the completion marker.
    {
        let sub = dir.join("backup-write-fail");
        let (legacy, _) = setup_legacy(&sub);
        let console_file = sub.join("game-settings/n64.json");
        std::fs::create_dir_all(console_file.parent().unwrap()).unwrap();
        std::fs::write(&console_file, br#"{"scaling":"aspect"}"#).unwrap();
        let console_bak_dir = crate::fsutil::backup_path(&console_file);
        std::fs::create_dir_all(&console_bak_dir).unwrap();

        assert!(!picture::migrate_core_options(&sub, "n64", &legacy), "backup write failure must fail migration");
        assert!(!picture::core_options_migration_marker(&sub, "n64", &legacy).exists(), "marker must not be written when backup fails");
        std::fs::remove_dir(&console_bak_dir).unwrap();
        assert!(picture::migrate_core_options(&sub, "n64", &legacy), "migration succeeds once backup path is writable");
        assert!(console_bak_dir.is_file());
    }
}

/// Under "Every N64 game" (Console scope), explicitly choosing a value that happens to match
/// the currently running game's profile (for example `Sync` while playing Pokemon Snap) must persist the console
/// override in `game-settings/n64.json` instead of deleting it, while Game scope compares against the game default.
#[test]
fn android_console_scope_keeps_pokemon_snap_sync_override_for_all_n64_games() {
    use crate::core_options::{self, OptionDef, OptionLayers, OptionSet};

    let dir = TestDir::new("android-console-scope-sync");
    let snap = Path::new("/sdcard/ROMs/n64/Pokemon Snap (USA).z64");
    let mario = Path::new("/sdcard/ROMs/n64/Super Mario 64 (USA).z64");
    let key = "mupen64plus-EnableCopyColorToRDRAM";

    // Mid tier: system default is "Off", Pokemon Snap profile is "Sync".
    let snap_res = crate::game_profiles::resolve(
        "n64",
        "mupen64plus_next",
        &crate::game_profiles::RomIdentity::from_stem("Pokemon Snap (USA)"),
        crate::device_tier::DeviceTier::Mid,
        crate::game_profiles::Capabilities::default(),
    );
    let mut set = OptionSet::with_layers(
        core_options::android_curation("mupen64plus_next"),
        &OptionLayers {
            underlay: vec![],
            recommended: snap_res.tier_owned_pairs(),
            game_profile: snap_res.game_owned_pairs(),
            saved: vec![],
        },
    );
    set.declare(
        vec![],
        vec![OptionDef {
            key: key.into(),
            label: "Copy Color".into(),
            values: ["Off", "Sync", "Async"].iter().map(|v| (v.to_string(), v.to_string())).collect(),
            default: "Async".into(),
            visible: true,
            ..Default::default()
        }],
    );
    let (_, snapshot) = set.snapshot();
    let copy_opt = snapshot.iter().find(|o| o.key == key).expect("Copy Color option");
    assert_eq!(copy_opt.default, "Sync");
    assert_eq!(copy_opt.system_default(), "Off");

    // Switch Keep for -> Every N64 game (Console scope).
    let mut snap_pic = picture::Settings::load(&dir, "n64", snap, Default::default());
    snap_pic.change(picture::ROWS - 1, 1).unwrap();
    assert!(!snap_pic.for_game(), "Console scope active");

    // Choosing Async then Sync in Console scope must keep Sync in n64.json so Mario 64 inherits it!
    snap_pic.keep_core_option(copy_opt, "Async").unwrap();
    assert_eq!(picture::Settings::load(&dir, "n64", mario, Default::default()).core_option(key).as_deref(), Some("Async"));
    snap_pic.keep_core_option(copy_opt, "Sync").unwrap();
    assert_eq!(
        picture::Settings::load(&dir, "n64", mario, Default::default()).core_option(key).as_deref(),
        Some("Sync"),
        "explicit Sync under Every N64 game must not be dropped just because Pokemon Snap's profile is Sync",
    );

    // Choosing the system default ("Off") in Console scope removes the console override cleanly.
    snap_pic.keep_core_option(copy_opt, "Off").unwrap();
    assert_eq!(picture::Settings::load(&dir, "n64", mario, Default::default()).core_option(key), None);

    // In Game scope (Keep for = This game), choosing "Off" writes the game override and choosing "Sync" clears it.
    snap_pic.change(picture::ROWS - 1, 1).unwrap();
    assert!(snap_pic.for_game(), "Game scope active");
    snap_pic.keep_core_option(copy_opt, "Off").unwrap();
    assert_eq!(picture::Settings::load(&dir, "n64", snap, Default::default()).core_option(key).as_deref(), Some("Off"));
    assert_eq!(picture::Settings::load(&dir, "n64", mario, Default::default()).core_option(key), None);
    snap_pic.keep_core_option(copy_opt, "Sync").unwrap();
    assert_eq!(
        picture::Settings::load(&dir, "n64", snap, Default::default()).core_option(key),
        None,
        "Game scope clears opt.* when returning to Pokemon Snap's effective default Sync",
    );
}
