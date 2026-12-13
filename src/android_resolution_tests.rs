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
