//! Process-isolated behavioral test for automatic `/run/pocket-rocknix-tf2` discovery via
//! `POCKETUI_ROCKNIX_TF2_ROOT` without mutating environment variables in parallel test binaries.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use pocket_ui::card_save_import::ShelfGame;
use pocket_ui::migration::{self, MigrationSelection, ScanContext};

fn valid_1x1_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[120, 80, 40]).unwrap();
    }
    out
}

#[test]
fn env_override_discovers_rocknix_tf2_root_without_extra_roots() {
    struct EnvReset;
    impl Drop for EnvReset {
        fn drop(&mut self) {
            std::env::remove_var(migration::ROCKNIX_TF2_ENV);
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let dst_roms = tmp.path().join("new/roms");
    let dst_data = tmp.path().join("new/data");
    let dst_bios = tmp.path().join("new/bios");
    fs::create_dir_all(dst_roms.join("gba")).unwrap();
    fs::create_dir_all(&dst_data).unwrap();
    fs::create_dir_all(&dst_bios).unwrap();

    let gba_rom = dst_roms.join("gba/Pokemon Emerald.gba");
    fs::write(&gba_rom, b"ROM").unwrap();

    let tf2 = tmp.path().join("pocket-rocknix-tf2");
    let acc_data = tf2.join(".acc090/data");
    let cfg_ui = tf2.join(".config/pocket-ui");
    fs::create_dir_all(tf2.join("roms/gba")).unwrap();
    fs::create_dir_all(&acc_data).unwrap();
    fs::create_dir_all(cfg_ui.join("covers/gba")).unwrap();

    fs::write(tf2.join("roms/gba/Pokemon Emerald.srm"), b"TF2-SRAM").unwrap();
    fs::write(tf2.join("roms/gba/Pokemon Emerald.rtc"), b"TF2-RTC").unwrap();
    fs::write(acc_data.join("first-seen.tsv"), b"pocket-ui first seen 1\t2026-10-01\n").unwrap();
    fs::write(cfg_ui.join("covers/gba/Pokemon Emerald.png"), valid_1x1_png()).unwrap();
    symlink(cfg_ui.join("covers"), acc_data.join("covers")).unwrap();

    std::env::set_var(migration::ROCKNIX_TF2_ENV, &tf2);
    let _reset = EnvReset;

    assert_eq!(migration::rocknix_tf2_root(), Some(tf2.clone()));

    // No `extra_roots` passed: `migration::scan` must discover `POCKETUI_ROCKNIX_TF2_ROOT` itself.
    let ctx = ScanContext::new(
        dst_roms.clone(),
        None,
        dst_data.clone(),
        dst_bios.clone(),
        vec![ShelfGame { system: "gba".into(), path: gba_rom }],
    );
    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    let card = summary
        .pocket_ui_card
        .as_ref()
        .expect("POCKETUI_ROCKNIX_TF2_ROOT card must be auto-discovered by migration::scan");
    assert_eq!(card.data_rel, PathBuf::from(".acc090/data"));
    assert_eq!(card.saves.len(), 2);
    assert_eq!(card.artwork.len(), 1);
    assert!(card.settings_files.contains(&PathBuf::from("first-seen.tsv")));

    let rep = migration::apply(
        &summary,
        &MigrationSelection::default(),
        &dst_data,
        &dst_bios,
        |_, _| {},
        &stop,
    );
    assert_eq!(rep.saves_copied, 2);
    assert_eq!(rep.artwork_copied, 1);
    assert_eq!(rep.settings_copied, 1);
    assert_eq!(fs::read(dst_roms.join("gba/Pokemon Emerald.srm")).unwrap(), b"TF2-SRAM");
    assert_eq!(fs::read(dst_roms.join("gba/Pokemon Emerald.rtc")).unwrap(), b"TF2-RTC");
    assert!(dst_data.join("covers/gba/Pokemon Emerald.png").is_file());
    assert!(dst_data.join("first-seen.tsv").is_file());
}
