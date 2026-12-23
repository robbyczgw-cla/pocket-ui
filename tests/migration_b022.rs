//! Behavioral integration tests for `B-022` Zero-Risk Migration Wizard (Slices MIG-S1..S4)
//! and Permanent Public-Copy-Guard.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::{symlink, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use pocket_ui::android_handheld::picked;
use pocket_ui::android_save_import::{
    self, AndroidGame, AndroidMigrationPlan, AndroidSaveTarget, SafSaveEntry, SafSaveReader,
};
use pocket_ui::card_save_import::{self, ShelfGame};
use pocket_ui::document_library::Document;
use pocket_ui::gamelist_page::{self, Found as GamelistFound, Page as GamelistPage};
use pocket_ui::migration::{self, MigrationSelection, MigrationSummary, ScanContext};
use pocket_ui::pad::Button;
use pocket_ui::sd_import;
use pocket_ui::setup::{Setup, SetupEvent};

struct TempTree(PathBuf);

impl TempTree {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pocket-b022-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Minimal valid 1x1 baseline RGB JPEG (160 bytes) that `jpeg_decoder` decodes cleanly.
fn valid_1x1_jpeg() -> Vec<u8> {
    // Minimal 1x1 greyscale baseline JPEG (SOI, APP0, DQT, SOF0 1x1 L8, DHT DC/AC, SOS, EOI).
    vec![
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x08, 0x06, 0x06, 0x07, 0x06,
        0x05, 0x08, 0x07, 0x07, 0x07, 0x09, 0x09, 0x08, 0x0A, 0x0C, 0x14, 0x0D, 0x0C, 0x0B, 0x0B,
        0x0C, 0x19, 0x12, 0x13, 0x0F, 0x14, 0x1D, 0x1A, 0x1F, 0x1E, 0x1D, 0x1A, 0x1C, 0x1C, 0x20,
        0x24, 0x2E, 0x27, 0x20, 0x22, 0x2C, 0x23, 0x1C, 0x1C, 0x28, 0x37, 0x29, 0x2C, 0x30, 0x31,
        0x34, 0x34, 0x34, 0x1F, 0x27, 0x39, 0x3D, 0x38, 0x32, 0x3C, 0x2E, 0x33, 0x34, 0x32, 0xFF,
        0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x08, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00,
        0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x7F, 0x00, 0xFF, 0xD9,
    ]
}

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

fn file_sig(p: &Path) -> (u64, i64, i64, Vec<u8>) {
    let m = fs::symlink_metadata(p).unwrap();
    (m.ino(), m.mtime(), m.mtime_nsec(), fs::read(p).unwrap())
}

#[test]
fn in_place_roms_and_covers_are_zero_duplication_and_read_only() {
    let tmp = TempTree::new("inplace");
    let roms = tmp.path().join("roms");
    let data = tmp.path().join("data");
    let bios = tmp.path().join("bios");
    fs::create_dir_all(roms.join("gba/Imgs")).unwrap();
    fs::create_dir_all(roms.join("snes/.media")).unwrap();
    fs::create_dir_all(roms.join("psx/media/covers")).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&bios).unwrap();

    let gba_rom = roms.join("gba/Golden Sun.gba");
    let snes_rom = roms.join("snes/Chrono Trigger.sfc");
    let psx_rom = roms.join("psx/Ridge Racer.chd");
    let gba_cover = roms.join("gba/Imgs/Golden Sun.jpg");
    let snes_cover = roms.join("snes/.media/Chrono Trigger.png");
    let psx_cover = roms.join("psx/media/covers/Ridge Racer.jpeg");
    let gba_save = roms.join("gba/Golden Sun.srm");

    fs::write(&gba_rom, b"ROM-GBA").unwrap();
    fs::write(&snes_rom, b"ROM-SNES").unwrap();
    fs::write(&psx_rom, b"ROM-PSX").unwrap();
    fs::write(&gba_cover, valid_1x1_jpeg()).unwrap();
    fs::write(&snes_cover, valid_1x1_png()).unwrap();
    fs::write(&psx_cover, valid_1x1_jpeg()).unwrap();
    fs::write(&gba_save, b"BATTERY-SAVE-DATA").unwrap();

    let before: Vec<_> = [&gba_rom, &snes_rom, &psx_rom, &gba_cover, &snes_cover, &psx_cover, &gba_save]
        .iter()
        .map(|p| file_sig(p))
        .collect();

    let games = vec![
        ShelfGame { system: "gba".into(), path: gba_rom.clone() },
        ShelfGame { system: "snes".into(), path: snes_rom.clone() },
        ShelfGame { system: "psx".into(), path: psx_rom.clone() },
    ];
    let ctx = ScanContext::new(roms.clone(), Some(tmp.path().to_path_buf()), data.clone(), bios, games);
    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);

    assert_eq!(summary.games_in_place, 3);
    assert_eq!(summary.systems_in_place, 3);
    assert_eq!(summary.covers_in_place, 3, "png, jpg and jpeg sibling covers must all be counted in place");
    assert_eq!(summary.covers_missing, 0);
    assert_eq!(summary.saves_in_place, 1);
    assert!(summary.saves_to_import.to_copy.is_empty(), "in-place save must not be duplicated");
    assert!(!data.join("covers").exists(), "scan must copy zero cover bytes into data_dir");

    let after: Vec<_> = [&gba_rom, &snes_rom, &psx_rom, &gba_cover, &snes_cover, &psx_cover, &gba_save]
        .iter()
        .map(|p| file_sig(p))
        .collect();
    assert_eq!(before, after, "every original file must remain 100% untouched (inode, mtime, content)");
}

#[test]
fn sd_import_copies_jpeg_and_png_covers_as_valid_png_without_replacing_existing() {
    let tmp = TempTree::new("sd-jpg-covers");
    let src = tmp.path().join("other-card");
    let dst_roms = tmp.path().join("dst/roms");
    let dst_bios = tmp.path().join("dst/bios");
    let dst_data = tmp.path().join("dst/data");
    fs::create_dir_all(src.join("roms/gba/Imgs")).unwrap();
    fs::create_dir_all(src.join("roms/gba/.media")).unwrap();
    fs::create_dir_all(&dst_roms).unwrap();
    fs::create_dir_all(&dst_bios).unwrap();
    fs::create_dir_all(&dst_data).unwrap();

    fs::write(src.join("roms/gba/Advance Wars.gba"), b"GBA-ROM-1").unwrap();
    fs::write(src.join("roms/gba/Minish Cap.gba"), b"GBA-ROM-2").unwrap();
    fs::write(src.join("roms/gba/Existing Art.gba"), b"GBA-ROM-3").unwrap();
    let jpg = valid_1x1_jpeg();
    let png = valid_1x1_png();
    fs::write(src.join("roms/gba/Imgs/Advance Wars.jpg"), &jpg).unwrap();
    fs::write(src.join("roms/gba/.media/Minish Cap.jpeg"), &jpg).unwrap();
    fs::write(src.join("roms/gba/Imgs/Existing Art.jpg"), &jpg).unwrap();

    // Pre-existing cover for Existing Art must NEVER be replaced.
    let existing_dst_cover = pocket_ui::covers::cover_path(&dst_data, "gba", &dst_roms.join("gba/Existing Art.gba"));
    fs::create_dir_all(existing_dst_cover.parent().unwrap()).unwrap();
    fs::write(&existing_dst_cover, &png).unwrap();

    let target = sd_import::Target {
        roms_root: dst_roms.clone(),
        bios_dir: dst_bios,
        data_dir: dst_data.clone(),
        catalog: vec![pocket_ui::library::SysInfo {
            id: "gba".into(),
            name: "Game Boy Advance".into(),
            folder: "roms/gba".into(),
            path: dst_roms.join("gba"),
            extensions: vec!["gba".into()],
        }],
        read_in_place: vec![dst_roms.clone()],
    };

    let plan = sd_import::plan(&src, &target, &|_| Some(2 << 30));
    assert_eq!(plan.refusal, None, "plan must succeed: {:?}", plan.refusal);
    let gba_counts = plan.systems.iter().find(|s| s.system == "gba").expect("gba system counted");
    assert_eq!(gba_counts.covers, 2, "both .jpg and .jpeg covers must be planned (Revert-Proof for SafeArtIndex)");
    assert_eq!(plan.covers_kept, 1, "existing cover must be kept, never replaced");

    let outcome = sd_import::apply(&plan, &dst_data, |_, _| {}, || false);
    assert_eq!(outcome.failed, 0, "apply failed: {outcome:?}");

    for stem in ["Advance Wars", "Minish Cap"] {
        let out_cover = pocket_ui::covers::cover_path(&dst_data, "gba", &dst_roms.join(format!("gba/{stem}.gba")));
        assert!(out_cover.is_file(), "transcoded PNG cover must exist at {}", out_cover.display());
        let bytes = fs::read(&out_cover).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "cover at .png path must be valid PNG");
        assert_eq!(pocket_ui::picture_loader::header_size(&out_cover), Some((1, 1)));
    }
    assert_eq!(fs::read(&existing_dst_cover).unwrap(), png, "existing cover stayed byte-identical");

    // Source JPEG stays byte-identical.
    assert_eq!(fs::read(src.join("roms/gba/Imgs/Advance Wars.jpg")).unwrap(), jpg);

    // Undo cleanly verifies and removes imported transcoded covers too!
    let receipt = outcome.receipt.expect("receipt written");
    let undone = sd_import::undo(&receipt, &target).expect("undo succeeds for transcoded JPEG covers");
    assert!(undone.removed >= 2);
}

#[test]
fn symlinks_and_traversals_are_never_followed_and_existing_files_never_replaced() {
    let tmp = TempTree::new("symlinks");
    let card = tmp.path().join("card");
    let roms = card.join("roms");
    let data = tmp.path().join("data");
    let bios = tmp.path().join("bios");
    let secret = tmp.path().join("secret.txt");
    fs::write(&secret, b"TOP-SECRET-OUTSIDE-CARD").unwrap();

    fs::create_dir_all(roms.join("gba/Imgs")).unwrap();
    fs::create_dir_all(card.join("saves/gba")).unwrap();
    fs::create_dir_all(card.join("states/gba")).unwrap();
    fs::create_dir_all(card.join("bios")).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&bios).unwrap();

    let rom = roms.join("gba/Metroid.gba");
    fs::write(&rom, b"ROM").unwrap();
    // Symlinks in every scannable location:
    symlink(&secret, card.join("saves/gba/Metroid.srm")).unwrap();
    symlink(&secret, card.join("states/gba/Metroid.state0")).unwrap();
    symlink(&secret, roms.join("gba/Imgs/Metroid.jpg")).unwrap();
    symlink(&secret, card.join("bios/gba_bios.bin")).unwrap();

    // Real BIOS that already exists at destination (must NEVER be replaced via RENAME_NOREPLACE):
    fs::write(card.join("bios/real_bios.bin"), b"NEW-BIOS-BYTES").unwrap();
    fs::write(bios.join("real_bios.bin"), b"EXISTING-BIOS-BYTES").unwrap();

    let games = vec![ShelfGame { system: "gba".into(), path: rom.clone() }];
    let ctx = ScanContext::new(roms.clone(), Some(card.clone()), data.clone(), bios.clone(), games);
    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);

    assert!(summary.saves_to_import.to_copy.is_empty(), "symlinked save must never be imported");
    assert_eq!(summary.covers_in_place, 0, "symlinked cover must never be counted");
    assert_eq!(summary.legacy_states.count, 0, "symlinked legacy state must never be followed");
    assert!(summary.bios_to_import.is_empty(), "symlinked or already-present BIOS must not be planned");
    assert_eq!(fs::read(bios.join("real_bios.bin")).unwrap(), b"EXISTING-BIOS-BYTES");
}

#[test]
fn legacy_states_counted_read_only_and_ds_dsv_never_misclassified() {
    let tmp = TempTree::new("legacy-states");
    let card = tmp.path().join("card");
    let roms = card.join("roms");
    let data = tmp.path().join("data");
    let bios = tmp.path().join("bios");
    fs::create_dir_all(roms.join("gba")).unwrap();
    fs::create_dir_all(roms.join("nds")).unwrap();
    fs::create_dir_all(card.join("states/gba")).unwrap();
    fs::create_dir_all(card.join("savestates/snes")).unwrap();
    fs::create_dir_all(card.join("RetroArch/states")).unwrap();
    fs::create_dir_all(card.join("PPSSPP_STATE")).unwrap();
    fs::create_dir_all(card.join("saves/nds")).unwrap();
    fs::create_dir_all(card.join("saves/gba")).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&bios).unwrap();

    let gba_rom = roms.join("gba/Minish.gba");
    let nds_rom = roms.join("nds/Mario Kart.nds");
    fs::write(&gba_rom, b"GBA").unwrap();
    fs::write(&nds_rom, b"NDS").unwrap();

    // 4 incompatible legacy save states:
    let st1 = card.join("states/gba/Minish.state0");
    let st2 = card.join("savestates/snes/Chrono.state.auto");
    let st3 = card.join("RetroArch/states/Zelda.st1");
    let st4 = card.join("PPSSPP_STATE/ULUS10000_0.ppst");
    for (p, b) in [(&st1, b"ST1"), (&st2, b"ST2"), (&st3, b"ST3"), (&st4, b"ST4")] {
        fs::write(p, b).unwrap();
    }
    let state_sigs_before: Vec<_> = [&st1, &st2, &st3, &st4].iter().map(|p| file_sig(p)).collect();

    // DS .dsv is a BATTERY SAVE, NEVER a legacy save state!
    let ds_dsv = card.join("saves/nds/Mario Kart.dsv");
    fs::write(&ds_dsv, b"NDS-BATTERY-DSV").unwrap();
    // pocket-ui's own state file must NOT be counted as legacy state either!
    fs::write(card.join("saves/gba/Minish.pstate.auto.z"), b"PCKSTZ\x01\0").unwrap();

    let games = vec![
        ShelfGame { system: "gba".into(), path: gba_rom },
        ShelfGame { system: "nds".into(), path: nds_rom.clone() },
    ];
    let ctx = ScanContext::new(roms.clone(), Some(card.clone()), data.clone(), bios.clone(), games);
    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);

    assert_eq!(summary.legacy_states.count, 4);
    assert!(summary.legacy_states.untouched);
    assert_eq!(summary.saves_to_import.to_copy.len(), 1, "DS .dsv must be planned as a battery save");
    assert!(summary.saves_to_import.to_copy[0].dst.ends_with("Mario Kart.dsv"));

    let report = migration::apply(&summary, &MigrationSelection::default(), &data, &bios, |_, _| {}, &stop);
    assert_eq!(report.saves_copied, 1);
    assert_eq!(report.legacy_states_untouched, 4);
    assert_eq!(fs::read(roms.join("nds/Mario Kart.dsv")).unwrap(), b"NDS-BATTERY-DSV");

    // Every legacy save state file stayed 100% untouched!
    let state_sigs_after: Vec<_> = [&st1, &st2, &st3, &st4].iter().map(|p| file_sig(p)).collect();
    assert_eq!(state_sigs_before, state_sigs_after);
}

#[test]
fn existing_pocket_ui_storage_card_transfers_saves_favs_play_log_settings_artwork_safely() {
    let tmp = TempTree::new("pocket-ui-slot2");
    let new_roms = tmp.path().join("new/roms");
    let new_data = tmp.path().join("new/data");
    let new_bios = tmp.path().join("new/bios");
    let slot2 = tmp.path().join("slot2-storage");
    let slot2_data = slot2.join(".config/pocket-ui");

    fs::create_dir_all(new_roms.join("gba")).unwrap();
    fs::create_dir_all(&new_data).unwrap();
    fs::create_dir_all(&new_bios).unwrap();
    fs::create_dir_all(slot2_data.join("covers/gba")).unwrap();
    fs::create_dir_all(slot2.join("roms/gba")).unwrap();

    let new_rom = new_roms.join("gba/Minish Cap.gba");
    fs::write(&new_rom, b"GBA-MINISH").unwrap();

    // Old ROCKNIX STORAGE card in slot 2:
    let old_save = slot2.join("roms/gba/Minish Cap.srm");
    fs::write(&old_save, b"MINISH-SRAM-DATA").unwrap();
    let old_cover = slot2_data.join("covers/gba/Minish Cap.jpg");
    fs::write(&old_cover, valid_1x1_jpeg()).unwrap();
    fs::write(slot2_data.join("sounds.json"), b"{\"on\":true}").unwrap();
    fs::write(
        slot2_data.join("favorites.json"),
        r#"[{"system":"gba","name":"Minish Cap","path":"/storage/roms/gba/Minish Cap.gba"}]"#,
    )
    .unwrap();
    fs::write(
        slot2_data.join("recents.json"),
        r#"[{"system":"gba","name":"Minish Cap","path":"/storage/roms/gba/Minish Cap.gba","last_played":1730000000,"play_secs":4200}]"#,
    )
    .unwrap();
    fs::write(
        slot2_data.join("library.json"),
        r#"{"games":{"/storage/roms/gba/Minish Cap.gba":{"rating":5}}}"#,
    )
    .unwrap();

    let old_save_sig = file_sig(&old_save);

    let games = vec![ShelfGame { system: "gba".into(), path: new_rom.clone() }];
    let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games.clone());
    ctx.extra_roots.push(slot2.clone());

    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    assert!(summary.has_migration_items());
    let card = summary.pocket_ui_card.as_ref().expect("slot-2 pocket-ui STORAGE card detected");
    assert_eq!(card.favorites_count, 1);
    assert_eq!(card.play_log_count, 1);
    assert_eq!(card.saves.len(), 1);
    assert_eq!(card.artwork.len(), 1);
    assert_eq!(card.settings_files, vec![PathBuf::from("sounds.json")]);
    assert_eq!(summary.ratings_to_add.len(), 1);
    assert_eq!(summary.ratings_to_add[0].stars, 5);

    let report = migration::apply(&summary, &MigrationSelection::default(), &new_data, &new_bios, |_, _| {}, &stop);
    assert_eq!(report.saves_copied, 1);
    assert_eq!(report.favorites_added, 1);
    assert_eq!(report.ratings_added, 1);
    assert_eq!(report.play_log_added, 1);
    assert_eq!(report.artwork_copied, 1);
    assert_eq!(report.settings_copied, 1);
    assert!(report.receipt_path.as_ref().is_some_and(|p| p.is_file()));

    // Verify real destination files:
    assert_eq!(fs::read(new_roms.join("gba/Minish Cap.srm")).unwrap(), b"MINISH-SRAM-DATA");
    assert_eq!(fs::read(new_data.join("sounds.json")).unwrap(), b"{\"on\":true}");
    let dst_cover = new_data.join("covers/gba/Minish Cap.png");
    assert!(dst_cover.is_file());
    assert!(fs::read(&dst_cover).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
    let favs = pocket_ui::favorites::Favorites::load(&new_data);
    assert!(favs.contains(&new_rom));
    let meta = pocket_ui::library_meta::LibraryMeta::load(&new_data);
    assert_eq!(meta.get(&new_rom).rating, 5);
    let recents = pocket_ui::recents::Recents::load(&new_data);
    assert_eq!(recents.list.len(), 1);
    assert_eq!(recents.list[0].play_secs, 4200);

    // Source card stayed 100% untouched!
    assert_eq!(file_sig(&old_save), old_save_sig);

    // Idempotent second scan finds 0 items left to copy!
    let mut ctx2 = ScanContext::new(new_roms, None, new_data, new_bios, games);
    ctx2.extra_roots.push(slot2);
    ctx2.existing_favorites.insert(new_rom.clone());
    ctx2.existing_ratings.insert(new_rom.clone(), 5);
    ctx2.existing_recents.insert(new_rom, 1730000000);
    let summary2 = migration::scan(&ctx2, &stop);
    assert!(summary2.saves_to_import.to_copy.is_empty());
    assert!(summary2.favorites_to_add.is_empty());
    assert!(summary2.ratings_to_add.is_empty());
    assert!(summary2.play_log_to_add.is_empty());
    assert!(summary2.pocket_ui_card.is_none(), "second scan sees nothing left on slot-2 card");
}

#[test]
fn step_migrate_hidden_on_fresh_card_and_shown_when_items_exist() {
    let tmp = TempTree::new("setup-migrate");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let themes = vec![("Shelf", "Games on a shelf")];
    let hw: Arc<dyn pocket_ui::system_ctl::Hw> =
        Arc::new(pocket_ui::system_ctl::MockHw::new(pocket_ui::system_ctl::MockState::default()));
    let shelf_games = vec![("gba".to_string(), PathBuf::from("/roms/gba/Game.gba"))];

    // 1. Fresh card: zero migration items -> Continue from Step::Found skips Step::Migrate completely!
    let mut fresh = Setup::new(
        Arc::new(|_: SetupEvent| {}),
        themes.clone(),
        0,
        data.clone(),
        shelf_games.clone(),
        hw.clone(),
    )
    .with_migration_summary(MigrationSummary::default())
    .at_stage("games");
    assert_eq!(fresh.at(), "your games");
    fresh.press(Button::East);
    assert_eq!(fresh.at(), "look", "fresh card must skip Step::Migrate with zero extra clicks");

    // 2. Card with existing migration items -> Continue from Step::Found enters Step::Migrate!
    let mut with_items = Setup::new(
        Arc::new(|_: SetupEvent| {}),
        themes,
        0,
        data,
        shelf_games,
        hw,
    )
    .with_migration_summary(MigrationSummary::demo())
    .at_stage("games");
    assert_eq!(with_items.at(), "your games");
    with_items.press(Button::East);
    assert_eq!(with_items.at(), "existing library", "Step::Migrate must appear when items exist");

    // B returns cleanly to "your games", A enters Step::Migrate again, Y skips safely to "look".
    with_items.press(Button::South);
    assert_eq!(with_items.at(), "your games");
    with_items.press(Button::East);
    assert_eq!(with_items.at(), "existing library");
    with_items.press(Button::West);
    assert_eq!(with_items.at(), "look", "Y (Skip for now) advances cleanly without modifying files");
}

struct MockSafReader(HashMap<(String, String), io::Result<Vec<u8>>>);

impl SafSaveReader for MockSafReader {
    fn read_bytes(&self, tree_uri: &str, relative_path: &str, _max_bytes: u64) -> io::Result<Vec<u8>> {
        match self.0.get(&(tree_uri.to_string(), relative_path.to_string())) {
            Some(Ok(v)) => Ok(v.clone()),
            Some(Err(e)) => Err(io::Error::new(e.kind(), e.to_string())),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "missing")),
        }
    }
}

#[test]
fn android_all_files_and_saf_battery_save_import_respects_mirror_priority_and_atomic_pairs() {
    let tmp = TempTree::new("android-saves");
    let app_files = tmp.path().join("app_files");
    let view_data = app_files.join("handheld");
    let storage = tmp.path().join("storage_emulated_0");
    let mirror_dir = storage.join("pocket-ui");
    fs::create_dir_all(&view_data).unwrap();
    fs::create_dir_all(storage.join("ROMs/gba")).unwrap();
    fs::create_dir_all(storage.join("RetroArch/saves/mGBA")).unwrap();
    fs::create_dir_all(mirror_dir.join("saves/deadbeef00000003")).unwrap();

    // Game 1: SRAM + RTC pair beside ROM
    let g1 = storage.join("ROMs/gba/Pokemon Emerald.gba");
    let g1_srm = storage.join("ROMs/gba/Pokemon Emerald.srm");
    let g1_rtc = storage.join("ROMs/gba/Pokemon Emerald.rtc");
    fs::write(&g1, b"ROM1").unwrap();
    fs::write(&g1_srm, b"EMERALD-SRAM").unwrap();
    fs::write(&g1_rtc, b"EMERALD-RTC").unwrap();
    let g1_srm_sig = file_sig(&g1_srm);

    // Game 2: Save inside RetroArch/saves/mGBA/
    let g2 = storage.join("ROMs/gba/Metroid Fusion.gba");
    let g2_sav = storage.join("RetroArch/saves/mGBA/Metroid Fusion.sav");
    fs::write(&g2, b"ROM2").unwrap();
    fs::write(&g2_sav, b"FUSION-SAVE").unwrap();

    // Game 3: Protected by existing pocket-ui/mirror.json!
    let g3 = storage.join("ROMs/gba/Zelda.gba");
    let g3_srm = storage.join("ROMs/gba/Zelda.srm");
    fs::write(&g3, b"ROM3").unwrap();
    fs::write(&g3_srm, b"OLD-FOREIGN-ZELDA").unwrap();
    fs::write(mirror_dir.join("saves/deadbeef00000003/Zelda.srm"), b"NEWER-MIRROR-ZELDA").unwrap();
    fs::write(
        mirror_dir.join("mirror.json"),
        r#"{"format":1,"games":{"deadbeef00000003":{"saves":{"Zelda.srm":{"sha256":"abc"}}}}}"#,
    )
    .unwrap();

    let games = vec![
        AndroidGame { system: "gba".into(), path: g1, game_key: "deadbeef00000001".into(), saf_tree: None, saf_relative: None },
        AndroidGame { system: "gba".into(), path: g2, game_key: "deadbeef00000002".into(), saf_tree: None, saf_relative: None },
        AndroidGame { system: "gba".into(), path: g3, game_key: "deadbeef00000003".into(), saf_tree: None, saf_relative: None },
    ];
    let target = AndroidSaveTarget {
        app_files: app_files.clone(),
        view_data: view_data.clone(),
        mirror_dir: Some(mirror_dir.clone()),
        scan_roots: vec![storage.clone()],
    };

    let plan = android_save_import::scan(&target, &games);
    assert_eq!(plan.to_copy.len(), 3, "Emerald SRAM+RTC + Fusion save = 3 files");
    assert_eq!(plan.mirror_priority_kept, 1, "existing pocket-ui/mirror.json game must win");

    let rep = android_save_import::apply(&plan, &target, &games);
    assert_eq!(rep.copied, 3);
    assert_eq!(rep.failed, 0);
    assert_eq!(rep.mirror_priority_kept, 1);
    assert!(rep.mirrored, "newly imported saves must sync to pocket-ui/ mirror");

    assert_eq!(fs::read(app_files.join("saves/deadbeef00000001/Pokemon Emerald.srm")).unwrap(), b"EMERALD-SRAM");
    assert_eq!(fs::read(app_files.join("saves/deadbeef00000001/Pokemon Emerald.rtc")).unwrap(), b"EMERALD-RTC");
    assert_eq!(fs::read(app_files.join("saves/deadbeef00000002/Metroid Fusion.srm")).unwrap(), b"FUSION-SAVE");
    assert!(!app_files.join("saves/deadbeef00000003/Zelda.srm").exists(), "mirror-protected save never overwritten");
    assert_eq!(
        fs::read(mirror_dir.join("saves/deadbeef00000003/Zelda.srm")).unwrap(),
        b"NEWER-MIRROR-ZELDA"
    );
    assert_eq!(file_sig(&g1_srm), g1_srm_sig, "original shared-storage save stayed byte-identical");

    // SAF import test: atomic SRAM+RTC pair fails cleanly if RTC cannot be read (zero partial writes).
    let saf_games = vec![AndroidGame {
        system: "gba".into(),
        path: PathBuf::from("/picked/gba/Sapphire.gba"),
        game_key: "deadbeef00000004".into(),
        saf_tree: Some("content://com.android.externalstorage.documents/tree/primary%3AROMs".into()),
        saf_relative: Some("gba/Sapphire.gba".into()),
    }];
    let saf_entries = vec![
        SafSaveEntry {
            tree_uri: "content://com.android.externalstorage.documents/tree/primary%3AROMs".into(),
            relative_path: "gba/Sapphire.srm".into(),
            bytes: 12,
        },
        SafSaveEntry {
            tree_uri: "content://com.android.externalstorage.documents/tree/primary%3AROMs".into(),
            relative_path: "gba/Sapphire.rtc".into(),
            bytes: 12,
        },
    ];
    let saf_plan = android_save_import::plan_saf_saves(&target, &saf_games, &saf_entries);
    assert_eq!(saf_plan.to_copy.len(), 2);

    let mut failing = HashMap::new();
    failing.insert(
        ("content://com.android.externalstorage.documents/tree/primary%3AROMs".into(), "gba/Sapphire.srm".into()),
        Ok(b"SAPPHIRE-SRM".to_vec()),
    );
    failing.insert(
        ("content://com.android.externalstorage.documents/tree/primary%3AROMs".into(), "gba/Sapphire.rtc".into()),
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "saf gone")),
    );
    let fail_rep = android_save_import::apply_saf(&saf_plan, &target, &saf_games, &MockSafReader(failing));
    assert_eq!(fail_rep.copied, 0);
    assert_eq!(fail_rep.failed, 2);
    assert!(!app_files.join("saves/deadbeef00000004/Sapphire.srm").exists(), "partial pair must never be published");

    let mut ok_map = HashMap::new();
    ok_map.insert(
        ("content://com.android.externalstorage.documents/tree/primary%3AROMs".into(), "gba/Sapphire.srm".into()),
        Ok(b"SAPPHIRE-SRM".to_vec()),
    );
    ok_map.insert(
        ("content://com.android.externalstorage.documents/tree/primary%3AROMs".into(), "gba/Sapphire.rtc".into()),
        Ok(b"SAPPHIRE-RTC".to_vec()),
    );
    let ok_rep = android_save_import::apply_saf(&saf_plan, &target, &saf_games, &MockSafReader(ok_map));
    assert_eq!(ok_rep.copied, 2);
    assert_eq!(fs::read(app_files.join("saves/deadbeef00000004/Sapphire.srm")).unwrap(), b"SAPPHIRE-SRM");
    assert_eq!(fs::read(app_files.join("saves/deadbeef00000004/Sapphire.rtc")).unwrap(), b"SAPPHIRE-RTC");
}

#[test]
fn public_copy_guard_enforces_zero_foreign_names_and_full_screenscraper() {
    let mut owned: Vec<(String, String)> = vec![
        ("migration::TITLE".into(), migration::TITLE.into()),
        ("migration::REASSURANCE".into(), migration::REASSURANCE.into()),
        ("migration::LEGACY_STATES_NOTE".into(), migration::LEGACY_STATES_NOTE.into()),
        ("migration::IMPORT_BUTTON".into(), migration::IMPORT_BUTTON.into()),
        ("migration::SKIP_BUTTON".into(), migration::SKIP_BUTTON.into()),
        ("migration::SECOND_CARD_ROW".into(), migration::SECOND_CARD_ROW.into()),
        ("migration::SETTINGS_NAME".into(), migration::SETTINGS_NAME.into()),
        ("migration::SETTINGS_LINE".into(), migration::SETTINGS_LINE.into()),
        ("card_save_import::msg0".into(), card_save_import::ImportReport::default().message()),
        ("card_save_import::msg1".into(), card_save_import::ImportReport { copied: 1, ..Default::default() }.message()),
        ("card_save_import::msg2".into(), card_save_import::ImportReport { copied: 5, ..Default::default() }.message()),
        ("android_save_import::msg0".into(), android_save_import::AndroidImportReport::default().message()),
        ("android_save_import::msg1".into(), android_save_import::AndroidImportReport { copied: 2, ..Default::default() }.message()),
        ("android_save_import::mirror".into(), android_save_import::AndroidImportReport { mirror_priority_kept: 1, ..Default::default() }.message()),
        ("gamelist_page::fav0".into(), gamelist_page::favorites_added(0, 1)),
        ("gamelist_page::fav2".into(), gamelist_page::favorites_added(2, 1)),
        ("gamelist_page::rat1".into(), gamelist_page::ratings_added(1)),
    ];

    for f in [
        GamelistFound { files: 0, favorites: 0, new_favorites: 0, ratings: 0, new_ratings: 0 },
        GamelistFound { files: 2, favorites: 5, new_favorites: 3, ratings: 4, new_ratings: 2 },
        GamelistFound { files: 2, favorites: 5, new_favorites: 0, ratings: 4, new_ratings: 0 },
    ] {
        for sel in 0..gamelist_page::ROWS.len() {
            let mut p = GamelistPage::new(f);
            p.sel = sel;
            let (head, lines) = p.details();
            owned.push((format!("gamelist_page::details_head({sel})"), head));
            for (i, l) in lines.into_iter().enumerate() {
                owned.push((format!("gamelist_page::details_line({sel},{i})"), l));
            }
            for r in gamelist_page::ROWS {
                owned.push((format!("gamelist_page::value({r:?})"), p.value(r)));
            }
            if let Some(h) = p.a_hint() {
                owned.push((format!("gamelist_page::a_hint({sel})"), h.to_string()));
            }
        }
    }

    let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let violations = migration::public_copy_violations(&borrowed);
    assert!(violations.is_empty(), "public copy violations found:\n{}", violations.join("\n"));

    // Prove the guard catches every forbidden class (foreign frontends, ScreenScraper abbreviation, em/en dash, Switch):
    let abbrev_probe = format!("Download art from {}{}", "S", "S");
    for bad in [
        "From EmulationStation",
        "Reads from ES-DE's folder",
        "Works with NextUI cards",
        abbrev_probe.as_str(),
        "Zero risk — guaranteed",
        "Also supports Nintendo Switch",
    ] {
        assert!(
            !migration::public_copy_violations(&[("negative", bad)]).is_empty(),
            "public copy guard MUST reject {bad:?}"
        );
    }
}

#[test]
fn slot2_card_sram_and_rtc_pair_imports_both_files_even_when_rtc_created_first() {
    let tmp = TempTree::new("slot2-sram-rtc-pair");
    let new_roms = tmp.path().join("new/roms");
    let new_data = tmp.path().join("new/data");
    let new_bios = tmp.path().join("new/bios");
    let slot2 = tmp.path().join("slot2-storage");
    let slot2_data = slot2.join(".config/pocket-ui");

    fs::create_dir_all(new_roms.join("gba")).unwrap();
    fs::create_dir_all(&new_data).unwrap();
    fs::create_dir_all(&new_bios).unwrap();
    fs::create_dir_all(&slot2_data).unwrap();
    fs::create_dir_all(slot2.join("roms/gba")).unwrap();

    fs::write(slot2_data.join("settings.json"), b"{}").unwrap();

    let emerald_rom = new_roms.join("gba/Pokemon Emerald.gba");
    let ruby_rom = new_roms.join("gba/Pokemon Ruby.gba");
    let orphan_rom = new_roms.join("gba/Orphan Clock.gba");
    fs::write(&emerald_rom, b"ROM-EMERALD").unwrap();
    fs::write(&ruby_rom, b"ROM-RUBY").unwrap();
    fs::write(&orphan_rom, b"ROM-ORPHAN").unwrap();

    // Create `.rtc` BEFORE `.srm` for Emerald (and `.srm` before `.rtc` for Ruby) so both
    // directory-entry orders are exercised, plus an orphan `.rtc` with no SRAM.
    let emerald_rtc = slot2.join("roms/gba/Pokemon Emerald.rtc");
    let emerald_srm = slot2.join("roms/gba/Pokemon Emerald.srm");
    let ruby_srm = slot2.join("roms/gba/Pokemon Ruby.srm");
    let ruby_rtc = slot2.join("roms/gba/Pokemon Ruby.rtc");
    let orphan_rtc = slot2.join("roms/gba/Orphan Clock.rtc");
    fs::write(&emerald_rtc, b"EMERALD-RTC-DATA").unwrap();
    fs::write(&emerald_srm, b"EMERALD-SRAM-DATA").unwrap();
    fs::write(&ruby_srm, b"RUBY-SRAM-DATA").unwrap();
    fs::write(&ruby_rtc, b"RUBY-RTC-DATA").unwrap();
    fs::write(&orphan_rtc, b"ORPHAN-RTC-ONLY").unwrap();

    let src_sigs_before: Vec<_> = [&emerald_rtc, &emerald_srm, &ruby_srm, &ruby_rtc, &orphan_rtc]
        .iter()
        .map(|p| file_sig(p))
        .collect();

    let games = vec![
        ShelfGame { system: "gba".into(), path: emerald_rom },
        ShelfGame { system: "gba".into(), path: ruby_rom },
        ShelfGame { system: "gba".into(), path: orphan_rom },
    ];
    let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games.clone());
    ctx.extra_roots.push(slot2.clone());

    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    let card = summary.pocket_ui_card.as_ref().expect("slot-2 card detected");
    assert_eq!(card.saves.len(), 4, "both SRAM+RTC pairs must be planned (4 files; orphan RTC skipped)");

    let report = migration::apply(&summary, &MigrationSelection::default(), &new_data, &new_bios, |_, _| {}, &stop);
    assert_eq!(report.saves_copied, 4, "every SRAM and RTC file of both pairs must publish together: {report:?}");
    assert_eq!(report.saves_kept, 0, "sibling check must never block the second half of an imported pair");
    assert_eq!(report.saves_failed, 0);

    assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.srm")).unwrap(), b"EMERALD-SRAM-DATA");
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.rtc")).unwrap(), b"EMERALD-RTC-DATA");
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Ruby.srm")).unwrap(), b"RUBY-SRAM-DATA");
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Ruby.rtc")).unwrap(), b"RUBY-RTC-DATA");
    assert!(!new_roms.join("gba/Orphan Clock.rtc").exists(), "orphan .rtc without SRAM must never be copied");

    let src_sigs_after: Vec<_> = [&emerald_rtc, &emerald_srm, &ruby_srm, &ruby_rtc, &orphan_rtc]
        .iter()
        .map(|p| file_sig(p))
        .collect();
    assert_eq!(src_sigs_before, src_sigs_after, "source saves stayed untouched");

    // Second scan sees both pairs already present and plans 0 saves.
    let mut ctx2 = ScanContext::new(new_roms, None, new_data, new_bios, games);
    ctx2.extra_roots.push(slot2);
    let summary2 = migration::scan(&ctx2, &stop);
    assert!(summary2.pocket_ui_card.as_ref().is_none_or(|c| c.saves.is_empty()));
}

#[test]
fn migration_refuses_symlink_and_inode_swap_on_destination_and_source_dirs_between_scan_and_apply() {
    // Case A: Destination ROM subdir swapped for a directory symlink between scan and apply.
    {
        let tmp = TempTree::new("swap-dst-symlink");
        let new_roms = tmp.path().join("new/roms");
        let new_data = tmp.path().join("new/data");
        let new_bios = tmp.path().join("new/bios");
        let slot2 = tmp.path().join("slot2");
        let outside = tmp.path().join("outside-escape");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let rom = new_roms.join("gba/Minish Cap.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(slot2.join("roms/gba/Minish Cap.srm"), b"MINISH-SRAM").unwrap();
        fs::write(slot2.join("roms/gba/Minish Cap.rtc"), b"MINISH-RTC").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.pocket_ui_card.as_ref().unwrap().saves.len(), 2);

        // Swap `<roms_root>/gba` for a symlink pointing outside the library!
        fs::remove_dir_all(new_roms.join("gba")).unwrap();
        symlink(&outside, new_roms.join("gba")).unwrap();

        let report = migration::apply(&summary, &MigrationSelection::default(), &new_data, &new_bios, |_, _| {}, &stop);
        assert_eq!(report.saves_copied, 0, "symlinked target subdir must never receive saves");
        assert_eq!(report.saves_failed, 2);
        assert!(!outside.join("Minish Cap.srm").exists(), "save must never escape outside ROM library");
        assert!(!outside.join("Minish Cap.rtc").exists(), "RTC must never escape outside ROM library");
    }

    // Case B: Destination ROM subdir replaced with a different real directory (inode swap).
    {
        let tmp = TempTree::new("swap-dst-inode");
        let new_roms = tmp.path().join("new/roms");
        let new_data = tmp.path().join("new/data");
        let new_bios = tmp.path().join("new/bios");
        let slot2 = tmp.path().join("slot2");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let rom = new_roms.join("gba/Minish Cap.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(slot2.join("roms/gba/Minish Cap.srm"), b"MINISH-SRAM").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.pocket_ui_card.as_ref().unwrap().saves.len(), 1);

        // Replace `new_roms/gba` with a fresh directory (different inode).
        fs::rename(new_roms.join("gba"), new_roms.join("gba-original")).unwrap();
        fs::create_dir_all(new_roms.join("gba")).unwrap();

        let report = migration::apply(&summary, &MigrationSelection::default(), &new_data, &new_bios, |_, _| {}, &stop);
        assert_eq!(report.saves_copied, 0, "replaced destination directory must fail identity check");
        assert_eq!(report.saves_failed, 1);
        assert!(!new_roms.join("gba/Minish Cap.srm").exists());
    }

    // Case C: Source card's `roms` directory swapped for a symlink between scan and apply.
    {
        let tmp = TempTree::new("swap-src-symlink");
        let new_roms = tmp.path().join("new/roms");
        let new_data = tmp.path().join("new/data");
        let new_bios = tmp.path().join("new/bios");
        let slot2 = tmp.path().join("slot2");
        let outside_src = tmp.path().join("outside-src");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();
        fs::create_dir_all(outside_src.join("gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let rom = new_roms.join("gba/Minish Cap.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(slot2.join("roms/gba/Minish Cap.srm"), b"REAL-CARD-1").unwrap();
        fs::write(outside_src.join("gba/Minish Cap.srm"), b"SPOOF-DATA1").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2.clone());

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.pocket_ui_card.as_ref().unwrap().saves.len(), 1);

        // Swap `<slot2>/roms` for a symlink to `outside_src`!
        fs::remove_dir_all(slot2.join("roms")).unwrap();
        symlink(&outside_src, slot2.join("roms")).unwrap();

        let report = migration::apply(&summary, &MigrationSelection::default(), &new_data, &new_bios, |_, _| {}, &stop);
        assert_eq!(report.saves_copied, 0, "symlinked source roms dir must never be followed");
        assert_eq!(report.saves_failed, 1);
        assert!(!new_roms.join("gba/Minish Cap.srm").exists());
    }
}

struct BridgeBackedSafReader {
    stage_dir: PathBuf,
    files: HashMap<(String, String), Vec<u8>>,
}

impl SafSaveReader for BridgeBackedSafReader {
    fn read_bytes(&self, tree_uri: &str, relative_path: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
        android_save_import::read_via_bridge(
            &self.stage_dir,
            tree_uri,
            relative_path,
            max_bytes,
            |tree, rel, local, limit| {
                let Some(bytes) = self.files.get(&(tree.to_string(), rel.to_string())) else {
                    return Ok("gone".to_string());
                };
                if bytes.len() as u64 > limit {
                    return Ok("too-large".to_string());
                }
                if Path::new(local).exists() {
                    return Ok("kept".to_string());
                }
                fs::write(local, bytes).map_err(|e| e.to_string())?;
                Ok("ok".to_string())
            },
        )
    }
}

#[test]
fn android_saf_product_path_wires_picked_sync_bridge_reader_and_first_start_setup() {
    let tmp = TempTree::new("android-saf-product");
    let app_files = tmp.path().join("app_files");
    let view_data = app_files.join("handheld");
    let mirror_dir = tmp.path().join("shared/pocket-ui");
    fs::create_dir_all(&view_data).unwrap();
    fs::create_dir_all(&mirror_dir).unwrap();

    let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";
    let rom_doc_id = "primary:ROMs/gba/Pokemon Sapphire.gba";
    let docs = vec![
        Document {
            uri: format!("{tree}/document/primary%3AROMs%2Fgba%2FPokemon%20Sapphire.gba"),
            id: rom_doc_id.to_string(),
            authority: pocket_ui::android_handheld::STORAGE_AUTHORITY.to_string(),
            relative: "gba/Pokemon Sapphire.gba".to_string(),
            root_name: "ROMs".to_string(),
            sheet: String::new(),
            size: 16_777_216,
        },
        Document {
            uri: format!("{tree}/document/primary%3AROMs%2Fgba%2FPokemon%20Sapphire.srm"),
            id: "primary:ROMs/gba/Pokemon Sapphire.srm".to_string(),
            authority: pocket_ui::android_handheld::STORAGE_AUTHORITY.to_string(),
            relative: "gba/Pokemon Sapphire.srm".to_string(),
            root_name: "ROMs".to_string(),
            sheet: String::new(),
            size: 15,
        },
        Document {
            uri: format!("{tree}/document/primary%3AROMs%2Fgba%2FPokemon%20Sapphire.rtc"),
            id: "primary:ROMs/gba/Pokemon Sapphire.rtc".to_string(),
            authority: pocket_ui::android_handheld::STORAGE_AUTHORITY.to_string(),
            relative: "gba/Pokemon Sapphire.rtc".to_string(),
            root_name: "ROMs".to_string(),
            sheet: String::new(),
            size: 15,
        },
        // Incompatible save state must NOT be listed as a battery save.
        Document {
            uri: format!("{tree}/document/primary%3AROMs%2Fstates%2Fgba%2FPokemon%20Sapphire.state0"),
            id: "primary:ROMs/states/gba/Pokemon Sapphire.state0".to_string(),
            authority: pocket_ui::android_handheld::STORAGE_AUTHORITY.to_string(),
            relative: "states/gba/Pokemon Sapphire.state0".to_string(),
            root_name: "ROMs".to_string(),
            sheet: String::new(),
            size: 4096,
        },
    ];

    // 1. Real picked::sync writes placeholders and persists battery save docs in picked.json.
    let mut index = picked::Index::default();
    picked::sync(&view_data, &mut index, tree, &docs).unwrap();
    index.save(&view_data).unwrap();
    assert_eq!(index.folders.len(), 1);
    assert_eq!(index.folders[0].saves.len(), 2, "picked::sync must record both .srm and .rtc battery saves");

    let placeholder_rom = picked::mirror_root(&view_data, "primary:ROMs").join("gba/Pokemon Sapphire.gba");
    assert!(placeholder_rom.is_file(), "placeholder ROM created");

    // 2. Real build_android_games resolves the exact player document_key + saf_tree + saf_relative.
    let shelf_games = vec![ShelfGame {
        system: "gba".into(),
        path: placeholder_rom.clone(),
    }];
    let android_games = android_save_import::build_android_games(&view_data, &app_files, &shelf_games);
    assert_eq!(android_games.len(), 1);
    let expected_key = pocket_ui::android_handheld::document_key(rom_doc_id, "gba", false);
    assert_eq!(android_games[0].game_key, expected_key, "document_key must use doc.id, not relative path");
    assert_eq!(android_games[0].saf_tree.as_deref(), Some(tree));
    assert_eq!(android_games[0].saf_relative.as_deref(), Some("gba/Pokemon Sapphire.gba"));

    // 3. Real scan_with_picked discovers SAF saves from picked.json with NO All-Files scan roots.
    let target = AndroidSaveTarget {
        app_files: app_files.clone(),
        view_data: view_data.clone(),
        mirror_dir: Some(mirror_dir.clone()),
        scan_roots: Vec::new(),
    };
    let saf_plan = android_save_import::scan_with_picked(&target, &android_games);
    assert_eq!(saf_plan.to_copy.len(), 2, "scan_with_picked must plan SAF SRAM+RTC pair from picked.json");

    // 4. Verify read_via_bridge error handling and staging cleanup.
    let stage_dir = app_files.join("saves/.saf-stage");
    let err_gone = android_save_import::read_via_bridge(&stage_dir, tree, "gba/Missing.srm", 1024, |_, _, _, _| {
        Ok("gone".to_string())
    });
    assert_eq!(err_gone.unwrap_err().kind(), io::ErrorKind::NotFound);
    let err_denied = android_save_import::read_via_bridge(&stage_dir, tree, "gba/Lost.srm", 1024, |_, _, _, _| {
        Ok("no-access".to_string())
    });
    assert_eq!(err_denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);

    // 5. Drive real first-start Setup (`Step::Found` -> `Step::Migrate` -> Confirm) using the
    // bridge-backed SAF reader (exact SaveCopy.readPickedSave staging protocol).
    let mut saf_files = HashMap::new();
    saf_files.insert((tree.to_string(), "gba/Pokemon Sapphire.srm".to_string()), b"SAPPHIRE-SRAM!!".to_vec());
    saf_files.insert((tree.to_string(), "gba/Pokemon Sapphire.rtc".to_string()), b"SAPPHIRE-RTC!!!".to_vec());
    let reader: Arc<dyn SafSaveReader> = Arc::new(BridgeBackedSafReader {
        stage_dir: stage_dir.clone(),
        files: saf_files,
    });

    let (tx, rx) = mpsc::channel::<SetupEvent>();
    let hw: Arc<dyn pocket_ui::system_ctl::Hw> =
        Arc::new(pocket_ui::system_ctl::MockHw::new(pocket_ui::system_ctl::MockState::default()));
    let mut summary = MigrationSummary {
        games_in_place: 1,
        systems_in_place: 1,
        android_save_mode: true,
        ..Default::default()
    };
    // Even with zero Linux migration items, Android SAF saves must surface Step::Migrate!
    assert!(!summary.has_migration_items());

    let mut setup = Setup::new(
        Arc::new(move |ev| {
            let _ = tx.send(ev);
        }),
        vec![("Shelf", "Games on a shelf")],
        0,
        view_data.clone(),
        vec![("gba".into(), placeholder_rom.clone())],
        hw,
    )
    .with_migration_summary(summary.clone())
    .with_android_migration(AndroidMigrationPlan {
        scan: saf_plan,
        target: target.clone(),
        games: android_games.clone(),
    })
    .with_migration_saf_reader(reader)
    .at_stage("games");

    assert_eq!(setup.at(), "your games");
    setup.press(Button::East);
    assert_eq!(setup.at(), "existing library", "Step::Migrate must appear for Android SAF saves");

    // Default selection is Continue ("Import selected & continue"); press East to run real import.
    setup.press(Button::East);
    let mut finished_report = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) => {
                setup.on_event(ev);
                if let Some(rep) = setup.take_migration_done() {
                    finished_report = Some(rep);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let report = finished_report.expect("Setup Step::Migrate finished Android SAF import");
    assert_eq!(report.saves_copied, 2, "both SAF SRAM and RTC must import through Step::Migrate: {report:?}");
    assert_eq!(report.saves_failed, 0);
    assert_eq!(setup.at(), "look", "Setup advances cleanly after SAF migration completes");

    assert_eq!(
        fs::read(app_files.join(format!("saves/{expected_key}/Pokemon Sapphire.srm"))).unwrap(),
        b"SAPPHIRE-SRAM!!"
    );
    assert_eq!(
        fs::read(app_files.join(format!("saves/{expected_key}/Pokemon Sapphire.rtc"))).unwrap(),
        b"SAPPHIRE-RTC!!!"
    );
    assert!(
        mirror_dir.join(format!("saves/{expected_key}/Pokemon Sapphire.srm")).is_file(),
        "imported SAF save must sync to pocket-ui/ mirror"
    );
    // Nothing written beside the placeholder ROM!
    let placeholder_dir = placeholder_rom.parent().unwrap();
    assert!(!placeholder_dir.join("Pokemon Sapphire.srm").exists());
    assert!(!placeholder_dir.join("Pokemon Sapphire.rtc").exists());
    // Staging directory must have zero leftover temporary files.
    let leftover: Vec<_> = fs::read_dir(&stage_dir).unwrap().flatten().collect();
    assert!(leftover.is_empty(), "temporary SAF staging files must always be cleaned up");
    summary.games_in_place = 1;
}

#[test]
fn android_migration_and_setup_never_write_saves_beside_roms() {
    let tmp = TempTree::new("android-no-rom-writes");
    let app_files = tmp.path().join("app_files");
    let view_data = app_files.join("handheld");
    let bios_dir = app_files.join("bios");
    let storage = tmp.path().join("storage_emulated_0");
    let roms_root = storage.join("ROMs");
    let mirror_dir = storage.join("pocket-ui");
    let slot2 = tmp.path().join("slot2-card");

    fs::create_dir_all(&view_data).unwrap();
    fs::create_dir_all(&bios_dir).unwrap();
    fs::create_dir_all(roms_root.join("gba")).unwrap();
    fs::create_dir_all(storage.join("saves/gba")).unwrap();
    fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
    fs::create_dir_all(slot2.join("roms/gba")).unwrap();

    let zelda_rom = roms_root.join("gba/Zelda.gba");
    let metroid_rom = roms_root.join("gba/Metroid.gba");
    fs::write(&zelda_rom, b"ROM-ZELDA").unwrap();
    fs::write(&metroid_rom, b"ROM-METROID").unwrap();

    // Separate saves/ folder with saves for BOTH games, plus a slot-2 pocket-ui card save.
    fs::write(storage.join("saves/gba/Zelda.srm"), b"OLD-EXTERNAL-ZELDA").unwrap();
    fs::write(storage.join("saves/gba/Zelda.rtc"), b"OLD-EXTERNAL-ZELDA-RTC").unwrap();
    fs::write(storage.join("saves/gba/Metroid.srm"), b"METROID-EXTERNAL-SAVE").unwrap();
    fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
    fs::write(slot2.join("roms/gba/Metroid.srm"), b"SLOT2-METROID-SAVE").unwrap();

    let zelda_key = "deadbeef00000101".to_string();
    let metroid_key = "deadbeef00000102".to_string();

    // Existing pocket-ui/mirror.json protects Zelda!
    fs::create_dir_all(mirror_dir.join(format!("saves/{zelda_key}"))).unwrap();
    fs::write(mirror_dir.join(format!("saves/{zelda_key}/Zelda.srm")), b"NEWER-MIRROR-ZELDA").unwrap();
    fs::write(
        mirror_dir.join("mirror.json"),
        format!(r#"{{"format":1,"games":{{"{zelda_key}":{{"saves":{{"Zelda.srm":{{"sha256":"abc"}}}}}}}}}}"#),
    )
    .unwrap();

    let shelf_games = vec![
        ShelfGame { system: "gba".into(), path: zelda_rom.clone() },
        ShelfGame { system: "gba".into(), path: metroid_rom.clone() },
    ];
    let mut ctx = ScanContext::new(
        roms_root.clone(),
        Some(storage.clone()),
        view_data.clone(),
        bios_dir.clone(),
        shelf_games,
    );
    ctx.android_save_mode = true;
    ctx.extra_roots.push(slot2);

    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    assert!(summary.android_save_mode);
    assert!(
        summary.saves_to_import.to_copy.is_empty(),
        "Android scan must never plan Linux ROM-adjacent saves"
    );
    assert!(
        summary.pocket_ui_card.as_ref().is_none_or(|c| c.saves.is_empty()),
        "Android scan must never plan slot-2 ROM-adjacent saves"
    );

    let android_games = vec![
        AndroidGame {
            system: "gba".into(),
            path: zelda_rom.clone(),
            game_key: zelda_key.clone(),
            saf_tree: None,
            saf_relative: None,
        },
        AndroidGame {
            system: "gba".into(),
            path: metroid_rom.clone(),
            game_key: metroid_key.clone(),
            saf_tree: None,
            saf_relative: None,
        },
    ];
    let target = AndroidSaveTarget {
        app_files: app_files.clone(),
        view_data: view_data.clone(),
        mirror_dir: Some(mirror_dir.clone()),
        scan_roots: vec![storage.clone()],
    };
    let android_scan = android_save_import::scan_with_picked(&target, &android_games);
    assert_eq!(android_scan.to_copy.len(), 1, "only Metroid should be planned for Android app-private import");
    assert_eq!(android_scan.mirror_priority_kept, 1, "mirror-protected Zelda must stay untouched");

    // Defense in depth: even if someone passes a summary with Linux saves AND android_save_mode=true,
    // `migration::apply` must refuse to write beside ROMs!
    let mut polluted = summary.clone();
    polluted.saves_to_import = card_save_import::scan(&roms_root, Some(&storage), &[
        ShelfGame { system: "gba".into(), path: zelda_rom.clone() },
        ShelfGame { system: "gba".into(), path: metroid_rom.clone() },
    ]);
    assert!(!polluted.saves_to_import.to_copy.is_empty());
    let guarded_rep = migration::apply(&polluted, &MigrationSelection::default(), &view_data, &bios_dir, |_, _| {}, &stop);
    assert_eq!(guarded_rep.saves_copied, 0, "migration::apply must skip Linux ROM-adjacent saves in Android mode");
    assert!(!roms_root.join("gba/Zelda.srm").exists());
    assert!(!roms_root.join("gba/Metroid.srm").exists());

    // Now execute the real Setup Step::Migrate path with AndroidMigrationPlan!
    let (tx, rx) = mpsc::channel::<SetupEvent>();
    let hw: Arc<dyn pocket_ui::system_ctl::Hw> =
        Arc::new(pocket_ui::system_ctl::MockHw::new(pocket_ui::system_ctl::MockState::default()));
    let mut setup = Setup::new(
        Arc::new(move |ev| {
            let _ = tx.send(ev);
        }),
        vec![("Shelf", "Games on a shelf")],
        0,
        view_data.clone(),
        vec![("gba".into(), zelda_rom), ("gba".into(), metroid_rom)],
        hw,
    )
    .with_migration_summary(summary)
    .with_android_migration(AndroidMigrationPlan {
        scan: android_scan,
        target,
        games: android_games,
    })
    .at_stage("games");

    setup.press(Button::East);
    assert_eq!(setup.at(), "existing library");
    setup.press(Button::East);

    let mut report = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) => {
                setup.on_event(ev);
                if let Some(rep) = setup.take_migration_done() {
                    report = Some(rep);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let report = report.expect("Setup Step::Migrate completed on Android");
    assert_eq!(report.saves_copied, 1, "Metroid imported into app-private storage: {report:?}");
    assert_eq!(report.saves_kept, 1, "mirror-protected Zelda counted as kept");
    assert_eq!(report.saves_failed, 0);

    // HARD INVARIANT: ZERO save files ever written beside ROMs on Android!
    assert!(!roms_root.join("gba/Zelda.srm").exists(), "Zelda.srm must NEVER be written beside ROM on Android");
    assert!(!roms_root.join("gba/Zelda.rtc").exists(), "Zelda.rtc must NEVER be written beside ROM on Android");
    assert!(!roms_root.join("gba/Metroid.srm").exists(), "Metroid.srm must NEVER be written beside ROM on Android");

    // App-private storage + mirror have exact expected state!
    assert_eq!(
        fs::read(app_files.join(format!("saves/{metroid_key}/Metroid.srm"))).unwrap(),
        b"METROID-EXTERNAL-SAVE"
    );
    assert!(!app_files.join(format!("saves/{zelda_key}/Zelda.srm")).exists());
    assert_eq!(
        fs::read(mirror_dir.join(format!("saves/{zelda_key}/Zelda.srm"))).unwrap(),
        b"NEWER-MIRROR-ZELDA"
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[test]
fn reconciles_separate_sram_against_complete_card_sram_rtc_pair_without_blocking_rtc() {
    // Case A: Lone SRAM in `saves/gba/Pokemon Emerald.srm` + complete identical SRAM+RTC pair
    // under `<slot2>/roms/gba/Pokemon Emerald.{srm,rtc}`. The separate plan must NOT write first
    // and block the pair's RTC; both `.srm` and `.rtc` must publish together.
    {
        let tmp = TempTree::new("reconcile-sep-vs-card-pair");
        let storage = tmp.path().join("storage");
        let new_roms = storage.join("roms");
        let new_data = tmp.path().join("data");
        let new_bios = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let emerald_rom = new_roms.join("gba/Pokemon Emerald.gba");
        fs::write(&emerald_rom, b"ROM-EMERALD").unwrap();

        fs::write(storage.join("saves/gba/Pokemon Emerald.srm"), b"EMERALD-SRAM-V1").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon Emerald.srm"), b"EMERALD-SRAM-V1").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon Emerald.rtc"), b"EMERALD-RTC-V1").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: emerald_rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert!(
            summary.saves_to_import.to_copy.is_empty(),
            "lone separate SRAM must be superseded by the complete card SRAM+RTC pair: {:?}",
            summary.saves_to_import.to_copy
        );
        let card = summary.pocket_ui_card.as_ref().expect("slot-2 card detected");
        assert_eq!(card.saves.len(), 2, "complete SRAM+RTC pair must remain planned on the card");

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &new_data,
            &new_bios,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 2, "both SRAM and RTC must copy atomically: {report:?}");
        assert_eq!(report.saves_kept, 0);
        assert_eq!(report.saves_failed, 0);
        assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.srm")).unwrap(), b"EMERALD-SRAM-V1");
        assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.rtc")).unwrap(), b"EMERALD-RTC-V1");
    }

    // Case B: Symmetric: complete SRAM+RTC pair in `saves/gba/` + same lone SRAM on card `roms/gba/`.
    {
        let tmp = TempTree::new("reconcile-sep-pair-vs-card-sram");
        let storage = tmp.path().join("storage");
        let new_roms = storage.join("roms");
        let new_data = tmp.path().join("data");
        let new_bios = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let ruby_rom = new_roms.join("gba/Pokemon Ruby.gba");
        fs::write(&ruby_rom, b"ROM-RUBY").unwrap();

        fs::write(storage.join("saves/gba/Pokemon Ruby.srm"), b"RUBY-SRAM-V1").unwrap();
        fs::write(storage.join("saves/gba/Pokemon Ruby.rtc"), b"RUBY-RTC-V1").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon Ruby.srm"), b"RUBY-SRAM-V1").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: ruby_rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.saves_to_import.to_copy.len(), 2, "complete separate pair kept");
        assert!(
            summary.pocket_ui_card.as_ref().is_none_or(|c| c.saves.is_empty()),
            "redundant lone card SRAM must be dropped"
        );

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &new_data,
            &new_bios,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 2);
        assert_eq!(report.saves_kept, 0);
        assert_eq!(fs::read(new_roms.join("gba/Pokemon Ruby.srm")).unwrap(), b"RUBY-SRAM-V1");
        assert_eq!(fs::read(new_roms.join("gba/Pokemon Ruby.rtc")).unwrap(), b"RUBY-RTC-V1");
    }

    // Case C: Differing SRAMs between `saves/gba/` and `<slot2>/roms/gba/` must be refused as a
    // conflict instead of silently shadowing one generation or leaving a half-baked RTC.
    {
        let tmp = TempTree::new("reconcile-conflict-diff-sram");
        let storage = tmp.path().join("storage");
        let new_roms = storage.join("roms");
        let new_data = tmp.path().join("data");
        let new_bios = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let sapph_rom = new_roms.join("gba/Pokemon Sapphire.gba");
        fs::write(&sapph_rom, b"ROM-SAPPHIRE").unwrap();

        fs::write(storage.join("saves/gba/Pokemon Sapphire.srm"), b"SEPARATE-OLDER").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon Sapphire.srm"), b"CARD-NEWER").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon Sapphire.rtc"), b"CARD-RTC").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: sapph_rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert!(summary.saves_to_import.to_copy.is_empty());
        assert!(summary.pocket_ui_card.as_ref().is_none_or(|c| c.saves.is_empty()));
        assert_eq!(summary.saves_to_import.ambiguous.len(), 3, "all 3 conflicting files reported");

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &new_data,
            &new_bios,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 0);
        assert!(!new_roms.join("gba/Pokemon Sapphire.srm").exists());
        assert!(!new_roms.join("gba/Pokemon Sapphire.rtc").exists());
    }

    // Case D: Defense in depth: even if `migration::apply` receives a synthetic un-reconciled
    // `MigrationSummary` containing both plans for the same game, apply reconciles before writing.
    {
        let tmp = TempTree::new("reconcile-apply-defense");
        let storage = tmp.path().join("storage");
        let new_roms = storage.join("roms");
        let new_data = tmp.path().join("data");
        let new_bios = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");

        fs::create_dir_all(new_roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&new_data).unwrap();
        fs::create_dir_all(&new_bios).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();

        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        let rom = new_roms.join("gba/Pokemon FireRed.gba");
        fs::write(&rom, b"ROM-FR").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon FireRed.srm"), b"FIRERED-SRAM").unwrap();
        fs::write(slot2.join("roms/gba/Pokemon FireRed.rtc"), b"FIRERED-RTC").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games.clone());
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let mut synthetic = migration::scan(&ctx, &stop);
        assert_eq!(synthetic.pocket_ui_card.as_ref().unwrap().saves.len(), 2);

        // Inject a separate-saves scan with the same lone SRAM directly into the summary.
        fs::write(storage.join("saves/gba/Pokemon FireRed.srm"), b"FIRERED-SRAM").unwrap();
        synthetic.saves_to_import = card_save_import::scan(&new_roms, Some(&storage), &games);
        assert_eq!(synthetic.saves_to_import.to_copy.len(), 1);

        let report = migration::apply(
            &synthetic,
            &MigrationSelection::default(),
            &new_data,
            &new_bios,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 2, "apply must reconcile overlapping plans before writing: {report:?}");
        assert_eq!(fs::read(new_roms.join("gba/Pokemon FireRed.srm")).unwrap(), b"FIRERED-SRAM");
        assert_eq!(fs::read(new_roms.join("gba/Pokemon FireRed.rtc")).unwrap(), b"FIRERED-RTC");
    }
}

#[test]
fn separate_saves_and_additional_library_roots_enforce_dirfd_identity_and_intermediate_nofollow() {
    // Case A1: Separate saves under primary `roms_root`: destination subdir swapped for symlink between scan and apply.
    {
        let tmp = TempTree::new("sep-dst-symlink-swap");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let rom = roms.join("gba/Golden Sun.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(storage.join("saves/gba/Golden Sun.srm"), b"GS-SRAM").unwrap();
        fs::write(storage.join("saves/gba/Golden Sun.rtc"), b"GS-RTC").unwrap();

        let plan = card_save_import::scan(&roms, Some(&storage), &[ShelfGame { system: "gba".into(), path: rom }]);
        assert_eq!(plan.to_copy.len(), 2);

        fs::remove_dir_all(roms.join("gba")).unwrap();
        symlink(&outside, roms.join("gba")).unwrap();

        let report = card_save_import::apply(&plan);
        assert_eq!(report.copied, 0, "separate save import must refuse symlinked dst dir");
        assert_eq!(report.failed, 2);
        assert!(!outside.join("Golden Sun.srm").exists());
        assert!(!outside.join("Golden Sun.rtc").exists());
    }

    // Case A2: Separate saves under primary `roms_root`: destination subdir replaced with fresh directory (inode swap).
    {
        let tmp = TempTree::new("sep-dst-inode-swap");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();

        let rom = roms.join("gba/Golden Sun.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(storage.join("saves/gba/Golden Sun.srm"), b"GS-SRAM").unwrap();

        let plan = card_save_import::scan(&roms, Some(&storage), &[ShelfGame { system: "gba".into(), path: rom }]);
        assert_eq!(plan.to_copy.len(), 1);

        fs::rename(roms.join("gba"), roms.join("gba-old")).unwrap();
        fs::create_dir_all(roms.join("gba")).unwrap();

        let report = card_save_import::apply(&plan);
        assert_eq!(report.copied, 0, "separate save import must refuse replaced dst inode");
        assert_eq!(report.failed, 1);
        assert!(!roms.join("gba/Golden Sun.srm").exists());
    }

    // Case A3: Separate saves: source subdir swapped for a symlink between scan and apply.
    {
        let tmp = TempTree::new("sep-src-symlink-swap");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        let spoof = tmp.path().join("spoof");
        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&spoof).unwrap();

        let rom = roms.join("gba/Golden Sun.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(storage.join("saves/gba/Golden Sun.srm"), b"REAL-123").unwrap();
        fs::write(spoof.join("Golden Sun.srm"), b"SPOOF123").unwrap();

        let plan = card_save_import::scan(&roms, Some(&storage), &[ShelfGame { system: "gba".into(), path: rom }]);
        assert_eq!(plan.to_copy.len(), 1);

        fs::remove_dir_all(storage.join("saves/gba")).unwrap();
        symlink(&spoof, storage.join("saves/gba")).unwrap();

        let report = card_save_import::apply(&plan);
        assert_eq!(report.copied, 0, "separate save import must refuse symlinked source dir");
        assert_eq!(report.failed, 1);
        assert!(!roms.join("gba/Golden Sun.srm").exists());
    }

    // Case B: Additional library root (`games-internal/roms`, `library::library_roots`): destination
    // folder swapped for a symlink between scan and apply must NEVER be followed!
    {
        let tmp = TempTree::new("extra-lib-root-swap");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        let internal_roms = storage.join("games-internal/roms");
        let data_dir = tmp.path().join("data");
        let bios_dir = tmp.path().join("bios");
        let outside = tmp.path().join("outside");

        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(internal_roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&bios_dir).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let rom = internal_roms.join("gba/Metroid Fusion.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(storage.join("saves/gba/Metroid Fusion.srm"), b"FUSION-SRAM").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let ctx = ScanContext::new(roms.clone(), None, data_dir.clone(), bios_dir.clone(), games);
        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.saves_to_import.to_copy.len(), 1);

        // Swap `<storage>/games-internal/roms/gba` (the destination dir itself!) for a symlink to `outside`!
        fs::remove_dir_all(internal_roms.join("gba")).unwrap();
        symlink(&outside, internal_roms.join("gba")).unwrap();

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &data_dir,
            &bios_dir,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 0, "additional library root must verify root + O_NOFOLLOW, never follow symlink");
        assert_eq!(report.saves_failed, 1);
        assert!(!outside.join("Metroid Fusion.srm").exists(), "save must NEVER escape into symlinked target");
    }

    // Case C1: Unlisted/fallback root during scan: intermediate symlink MUST be rejected (not only final component!).
    {
        let tmp = TempTree::new("fallback-intermediate-symlink-scan");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        let data_dir = tmp.path().join("data");
        let bios_dir = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");
        let unlisted = tmp.path().join("unlisted-lib");
        let outside = tmp.path().join("outside");

        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(storage.join("saves/gba")).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&bios_dir).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();
        fs::create_dir_all(&unlisted).unwrap();
        fs::create_dir_all(outside.join("sub")).unwrap();

        // Intermediate component `unlisted/gba` is a symlink while final component `sub` is a real directory!
        symlink(&outside, unlisted.join("gba")).unwrap();
        let rom_via_link = unlisted.join("gba/sub/Minish Cap.gba");
        fs::write(outside.join("sub/Minish Cap.gba"), b"ROM").unwrap();
        fs::write(storage.join("saves/gba/Minish Cap.srm"), b"SEP-MINISH").unwrap();
        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        fs::write(slot2.join("roms/gba/Minish Cap.srm"), b"CARD-MINISH").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom_via_link }];
        let mut ctx = ScanContext::new(roms, None, data_dir.clone(), bios_dir.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert!(
            summary.saves_to_import.to_copy.is_empty(),
            "separate saves fallback scan must reject intermediate symlink component"
        );
        assert!(
            summary.pocket_ui_card.as_ref().is_none_or(|c| c.saves.is_empty()),
            "card ROM saves fallback scan must reject intermediate symlink component"
        );

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &data_dir,
            &bios_dir,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 0);
        assert!(!outside.join("sub/Minish Cap.srm").exists());
    }

    // Case C2: Unlisted/fallback root: real dirs at scan, then intermediate OR leaf component swapped
    // for a symlink between scan and apply must be rejected by both `card_save_import` and `migration`!
    {
        let tmp = TempTree::new("fallback-post-scan-swap");
        let storage = tmp.path().join("storage");
        let roms = storage.join("roms");
        let data_dir = tmp.path().join("data");
        let bios_dir = tmp.path().join("bios");
        let slot2 = tmp.path().join("slot2");
        let unlisted = tmp.path().join("unlisted-lib");
        let outside = tmp.path().join("outside");

        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&bios_dir).unwrap();
        fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
        fs::create_dir_all(slot2.join("roms/gba")).unwrap();
        fs::create_dir_all(unlisted.join("gba/sub")).unwrap();
        fs::create_dir_all(outside.join("sub")).unwrap();

        let rom = unlisted.join("gba/sub/Advance Wars.gba");
        fs::write(&rom, b"ROM").unwrap();
        fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();
        fs::write(slot2.join("roms/gba/Advance Wars.srm"), b"AW-CARD-SRAM").unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let mut ctx = ScanContext::new(roms, None, data_dir.clone(), bios_dir.clone(), games);
        ctx.extra_roots.push(slot2);

        let stop = AtomicBool::new(false);
        let summary = migration::scan(&ctx, &stop);
        assert_eq!(summary.pocket_ui_card.as_ref().unwrap().saves.len(), 1);

        // Swap intermediate component `unlisted/gba` for a symlink to `outside`!
        fs::remove_dir_all(unlisted.join("gba")).unwrap();
        symlink(&outside, unlisted.join("gba")).unwrap();

        let report = migration::apply(
            &summary,
            &MigrationSelection::default(),
            &data_dir,
            &bios_dir,
            |_, _| {},
            &stop,
        );
        assert_eq!(report.saves_copied, 0, "fallback root must reject post-scan intermediate symlink swap");
        assert_eq!(report.saves_failed, 1);
        assert!(!outside.join("sub/Advance Wars.srm").exists());
    }
}

#[test]
fn migration_and_card_save_scan_are_strictly_read_only_with_pending_pair_journal() {
    let tmp = TempTree::new("scan-readonly-journal");
    let storage = tmp.path().join("storage");
    let new_roms = storage.join("roms");
    let new_data = tmp.path().join("data");
    let new_bios = tmp.path().join("bios");
    let slot2 = tmp.path().join("slot2");

    fs::create_dir_all(new_roms.join("gba")).unwrap();
    fs::create_dir_all(storage.join("saves/gba")).unwrap();
    fs::create_dir_all(&new_data).unwrap();
    fs::create_dir_all(&new_bios).unwrap();
    fs::create_dir_all(slot2.join(".config/pocket-ui")).unwrap();
    fs::create_dir_all(slot2.join("roms/gba")).unwrap();

    fs::write(slot2.join(".config/pocket-ui/settings.json"), b"{}").unwrap();

    // Game 1 (Pokemon Emerald): pending journal that CAN recover forward (SRAM published + RTC temp intact).
    let em_rom = new_roms.join("gba/Pokemon Emerald.gba");
    fs::write(&em_rom, b"ROM-EM").unwrap();
    let em_sram = b"EMERALD-SRAM-BYTES";
    let em_rtc = b"EMERALD-RTC-BYTES";
    fs::write(slot2.join("roms/gba/Pokemon Emerald.srm"), em_sram).unwrap();
    fs::write(slot2.join("roms/gba/Pokemon Emerald.rtc"), em_rtc).unwrap();

    fs::write(new_roms.join("gba/Pokemon Emerald.srm"), em_sram).unwrap();
    fs::write(new_roms.join("gba/.pocket-migrate-rtc.tmp"), em_rtc).unwrap();
    let em_journal = serde_json::json!({
        "version": 1,
        "sram_name": "Pokemon Emerald.srm",
        "sram_tmp": ".pocket-migrate-sram.tmp",
        "sram_sha256": sha256_hex(em_sram),
        "sram_bytes": em_sram.len() as u64,
        "rtc_name": "Pokemon Emerald.rtc",
        "rtc_tmp": ".pocket-migrate-rtc.tmp",
        "rtc_sha256": sha256_hex(em_rtc),
        "rtc_bytes": em_rtc.len() as u64,
    });
    fs::write(
        new_roms.join("gba/.Pokemon Emerald.pocket-pair-journal.json"),
        serde_json::to_vec(&em_journal).unwrap(),
    )
    .unwrap();

    // Game 2 (Pokemon Gold): pending journal that WILL roll back (SRAM published, RTC temp missing).
    let gold_rom = new_roms.join("gba/Pokemon Gold.gba");
    fs::write(&gold_rom, b"ROM-GOLD").unwrap();
    let gold_sram = b"GOLD-SRAM-BYTES";
    let gold_rtc = b"GOLD-RTC-BYTES";
    fs::write(storage.join("saves/gba/Pokemon Gold.srm"), gold_sram).unwrap();
    fs::write(storage.join("saves/gba/Pokemon Gold.rtc"), gold_rtc).unwrap();

    fs::write(new_roms.join("gba/Pokemon Gold.srm"), gold_sram).unwrap();
    let gold_journal = serde_json::json!({
        "version": 1,
        "sram_name": "Pokemon Gold.srm",
        "sram_tmp": ".pocket-import-sram.tmp",
        "sram_sha256": sha256_hex(gold_sram),
        "sram_bytes": gold_sram.len() as u64,
        "rtc_name": "Pokemon Gold.rtc",
        "rtc_tmp": ".pocket-import-rtc-missing.tmp",
        "rtc_sha256": sha256_hex(gold_rtc),
        "rtc_bytes": gold_rtc.len() as u64,
    });
    fs::write(
        new_roms.join("gba/.Pokemon Gold.pocket-pair-journal.json"),
        serde_json::to_vec(&gold_journal).unwrap(),
    )
    .unwrap();

    let snapshot_dir = |dir: &Path| -> Vec<(String, Vec<u8>)> {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().to_string();
                let bytes = fs::read(e.path()).unwrap();
                (name, bytes)
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    };
    let before = snapshot_dir(&new_roms.join("gba"));
    let before_data = snapshot_dir(&new_data);

    let games = vec![
        ShelfGame { system: "gba".into(), path: em_rom },
        ShelfGame { system: "gba".into(), path: gold_rom },
    ];
    let mut ctx = ScanContext::new(new_roms.clone(), None, new_data.clone(), new_bios.clone(), games.clone());
    ctx.extra_roots.push(slot2);

    let stop = AtomicBool::new(false);
    // Run BOTH migration::scan AND card_save_import::scan (preview only, NO confirmation yet!).
    let summary = migration::scan(&ctx, &stop);
    let _sep_scan = card_save_import::scan(&new_roms, Some(&storage), &games);
    pocket_ui::gamelist::join_writers();

    // HARD INVARIANT: directory contents MUST be 100% byte-for-byte identical after preview/scan!
    let after_scan = snapshot_dir(&new_roms.join("gba"));
    assert_eq!(
        before, after_scan,
        "preview/scan must NEVER rename, create, or delete files when a pair journal is pending"
    );
    assert_eq!(
        before_data,
        snapshot_dir(&new_data),
        "preview/scan must NEVER create or modify files in data_dir"
    );
    assert!(
        !new_roms.join("gba/Pokemon Emerald.rtc").exists(),
        "forward recovery must NOT run before user confirms apply"
    );
    assert!(
        new_roms.join("gba/Pokemon Gold.srm").exists(),
        "rollback must NOT delete half-published SRAM before user confirms apply"
    );
    assert!(new_roms.join("gba/.Pokemon Emerald.pocket-pair-journal.json").exists());
    assert!(new_roms.join("gba/.Pokemon Gold.pocket-pair-journal.json").exists());

    // Now the user confirms apply: journal recovery runs during apply and completes BOTH pairs cleanly!
    let report = migration::apply(
        &summary,
        &MigrationSelection::default(),
        &new_data,
        &new_bios,
        |_, _| {},
        &stop,
    );
    assert_eq!(report.saves_failed, 0, "confirmed apply must finish cleanly: {report:?}");
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.srm")).unwrap(), em_sram);
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Emerald.rtc")).unwrap(), em_rtc);
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Gold.srm")).unwrap(), gold_sram);
    assert_eq!(fs::read(new_roms.join("gba/Pokemon Gold.rtc")).unwrap(), gold_rtc);
    assert!(!new_roms.join("gba/.Pokemon Emerald.pocket-pair-journal.json").exists());
    assert!(!new_roms.join("gba/.Pokemon Gold.pocket-pair-journal.json").exists());
    assert!(!new_roms.join("gba/.pocket-migrate-rtc.tmp").exists());
}

#[test]
fn migration_scan_preview_with_fresh_gamelist_leaves_data_dir_untouched() {
    fn snapshot_tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let rel = path.strip_prefix(base).unwrap().to_path_buf();
                let ft = entry.file_type().unwrap();
                if ft.is_dir() {
                    out.push((rel, None));
                    walk(base, &path, out);
                } else {
                    out.push((rel, Some(fs::read(&path).unwrap())));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    // Case 1: Empty data_dir + fresh gamelist.xml -> preview reads metadata/covers, writes nothing.
    let tmp1 = TempTree::new("scan-readonly-gamelist-empty");
    let roms1 = tmp1.path().join("roms");
    let data1 = tmp1.path().join("data");
    let bios1 = tmp1.path().join("bios");
    fs::create_dir_all(roms1.join("gba/covers")).unwrap();
    fs::create_dir_all(&data1).unwrap();
    fs::create_dir_all(&bios1).unwrap();

    let rom1 = roms1.join("gba/Advance Wars.gba");
    fs::write(&rom1, b"ROM-AW").unwrap();
    fs::write(roms1.join("gba/covers/Advance Wars.png"), valid_1x1_png()).unwrap();
    fs::write(
        roms1.join("gba/gamelist.xml"),
        "<gameList><game><path>./Advance Wars.gba</path><name>Advance Wars</name>\
         <favorite>true</favorite><rating>0.8</rating><lastplayed>20250101T120000</lastplayed>\
         <image>./covers/Advance Wars.png</image></game></gameList>",
    )
    .unwrap();

    let before_data1 = snapshot_tree(&data1);
    let before_roms1 = snapshot_tree(&roms1.join("gba"));
    let ctx1 = ScanContext::new(
        roms1.clone(),
        None,
        data1.clone(),
        bios1.clone(),
        vec![ShelfGame { system: "gba".into(), path: rom1 }],
    );
    let stop = AtomicBool::new(false);
    let summary1 = migration::scan(&ctx1, &stop);
    pocket_ui::gamelist::join_writers();

    // Confirm the fresh gamelist.xml was actually parsed during the preview.
    assert_eq!(summary1.covers_in_place, 1);
    assert_eq!(summary1.favorites_to_add.len(), 1);
    assert_eq!(summary1.ratings_to_add.len(), 1);
    assert_eq!(summary1.play_log_to_add.len(), 1);

    // data_dir and ROM folder must remain 100% untouched after scan and all cache writers settle.
    assert!(
        !data1.join(pocket_ui::gamelist::FILE).exists(),
        "migration::scan must NEVER create gamelist-cache.json during read-only preview"
    );
    assert_eq!(before_data1, snapshot_tree(&data1));
    assert_eq!(before_roms1, snapshot_tree(&roms1.join("gba")));

    // A later flush must also remain a no-op because the read-only scan must not set DIRTY.
    pocket_ui::gamelist::flush(&data1);
    pocket_ui::gamelist::join_writers();
    assert!(
        !data1.join(pocket_ui::gamelist::FILE).exists(),
        "migration::scan must NOT dirty the gamelist cache for a later flush"
    );
    assert_eq!(before_data1, snapshot_tree(&data1));

    // Case 2: Existing gamelist-cache.json + fresh gamelist.xml -> existing cache file untouched.
    let tmp2 = TempTree::new("scan-readonly-gamelist-existing");
    let roms2 = tmp2.path().join("roms");
    let data2 = tmp2.path().join("data");
    let bios2 = tmp2.path().join("bios");
    fs::create_dir_all(roms2.join("gba")).unwrap();
    fs::create_dir_all(&data2).unwrap();
    fs::create_dir_all(&bios2).unwrap();

    let sentinel_cache = data2.join(pocket_ui::gamelist::FILE);
    let sentinel_bytes = br#"{"version":999,"sentinel":"must-not-be-replaced"}"#;
    fs::write(&sentinel_cache, sentinel_bytes).unwrap();
    let before_cache_sig = file_sig(&sentinel_cache);
    let before_data2 = snapshot_tree(&data2);

    let rom2 = roms2.join("gba/Metroid Fusion.gba");
    fs::write(&rom2, b"ROM-MF").unwrap();
    fs::write(
        roms2.join("gba/gamelist.xml"),
        "<gameList><game><path>./Metroid Fusion.gba</path><name>Metroid Fusion</name>\
         <favorite>true</favorite></game></gameList>",
    )
    .unwrap();

    let ctx2 = ScanContext::new(
        roms2,
        None,
        data2.clone(),
        bios2,
        vec![ShelfGame { system: "gba".into(), path: rom2 }],
    );
    let summary2 = migration::scan(&ctx2, &stop);
    pocket_ui::gamelist::join_writers();
    pocket_ui::gamelist::flush(&data2);
    pocket_ui::gamelist::join_writers();

    assert_eq!(summary2.favorites_to_add.len(), 1);
    assert_eq!(
        before_cache_sig,
        file_sig(&sentinel_cache),
        "migration::scan must NEVER replace an existing gamelist-cache.json during preview"
    );
    assert_eq!(before_data2, snapshot_tree(&data2));
}

#[test]
fn rocknix_tf2_acc090_data_and_sibling_artwork_scan_readonly_and_import_all() {
    fn snapshot_tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>, Option<PathBuf>)> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>, Option<PathBuf>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let rel = path.strip_prefix(base).unwrap().to_path_buf();
                let ft = entry.file_type().unwrap();
                if ft.is_symlink() {
                    out.push((rel, None, Some(fs::read_link(&path).unwrap())));
                } else if ft.is_dir() {
                    out.push((rel, None, None));
                    walk(base, &path, out);
                } else {
                    out.push((rel, Some(fs::read(&path).unwrap()), None));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    let tmp = TempTree::new("rocknix-tf2-acc090");
    let dst_roms = tmp.path().join("new/roms");
    let dst_data = tmp.path().join("new/data");
    let dst_bios = tmp.path().join("new/bios");
    fs::create_dir_all(dst_roms.join("gba")).unwrap();
    fs::create_dir_all(dst_roms.join("snes")).unwrap();
    fs::create_dir_all(&dst_data).unwrap();
    fs::create_dir_all(&dst_bios).unwrap();

    let gba_rom = dst_roms.join("gba/Pokemon Emerald.gba");
    let snes_rom = dst_roms.join("snes/Chrono Trigger.sfc");
    fs::write(&gba_rom, b"ROM-EMERALD").unwrap();
    fs::write(&snes_rom, b"ROM-CHRONO").unwrap();

    // Realistic ROCKNIX STORAGE card mounted read-only at `/run/pocket-rocknix-tf2` (overridden via env).
    let tf2 = tmp.path().join("pocket-rocknix-tf2");
    let acc_data = tf2.join(".acc090/data");
    let cfg_ui = tf2.join(".config/pocket-ui");
    fs::create_dir_all(tf2.join("roms/gba")).unwrap();
    fs::create_dir_all(tf2.join("roms/snes")).unwrap();
    fs::create_dir_all(tf2.join("roms/bios")).unwrap();
    fs::create_dir_all(acc_data.join("game-settings/gba")).unwrap();
    fs::create_dir_all(acc_data.join("core-options")).unwrap();
    fs::create_dir_all(acc_data.join("frames/gba")).unwrap();
    fs::create_dir_all(acc_data.join("web")).unwrap();
    fs::create_dir_all(cfg_ui.join("covers/gba")).unwrap();
    fs::create_dir_all(cfg_ui.join("boxbacks/gba")).unwrap();
    fs::create_dir_all(cfg_ui.join("boxsides/gba")).unwrap();

    // Battery saves (including SRAM+RTC pair) and BIOS on the ROCKNIX card.
    fs::write(tf2.join("roms/gba/Pokemon Emerald.srm"), b"EMERALD-SRAM-V1").unwrap();
    fs::write(tf2.join("roms/gba/Pokemon Emerald.rtc"), b"EMERALD-RTC-V1").unwrap();
    fs::write(tf2.join("roms/snes/Chrono Trigger.srm"), b"CHRONO-SRAM-V1").unwrap();
    fs::write(tf2.join("roms/bios/gba_bios.bin"), b"GBA-BIOS-BYTES").unwrap();

    // Data files inside `.acc090/data/`.
    fs::write(
        acc_data.join("favorites.json"),
        r#"[{"system":"gba","name":"Pokemon Emerald","path":"/storage/roms/gba/Pokemon Emerald.gba"}]"#,
    )
    .unwrap();
    fs::write(
        acc_data.join("recents.json"),
        r#"[{"system":"snes","name":"Chrono Trigger","path":"/storage/roms/snes/Chrono Trigger.sfc","last_played":1760000100,"play_secs":7200}]"#,
    )
    .unwrap();
    fs::write(
        acc_data.join("library.json"),
        r#"{"games":{"/storage/roms/gba/Pokemon Emerald.gba":{"rating":5}}}"#,
    )
    .unwrap();
    let first_seen_bytes = b"pocket-ui first seen 1\t2026-10-01\n2026-10-01\tgba/Pokemon Emerald.gba\n";
    fs::write(acc_data.join("first-seen.tsv"), first_seen_bytes).unwrap();
    fs::write(acc_data.join("sounds.json"), br#"{"on":true,"volume":7}"#).unwrap();
    fs::write(
        acc_data.join("game-settings/gba/Pokemon Emerald.json"),
        br#"{"scaling":"native"}"#,
    )
    .unwrap();
    let valid_core_opts = br#"{"core":"mgba","rom":"/storage/roms/gba/Pokemon Emerald.gba","options":[{"key":"mgba_solar_sensor_level","label":"Solar sensor","values":[{"value":"0","label":"0"},{"value":"3","label":"3"}],"default":"0","current":"3"}]}"#;
    fs::write(
        acc_data.join("core-options/gba.json"),
        valid_core_opts,
    )
    .unwrap();
    let frame_png = valid_1x1_png();
    fs::write(acc_data.join("frames/gba/Pokemon Emerald.png"), &frame_png).unwrap();

    // Secrets that MUST NEVER be migrated.
    fs::write(acc_data.join("screenscraper.json"), br#"{"user":"demo","pass":"secret"}"#).unwrap();
    fs::write(acc_data.join("web.json"), br#"{"enabled":true}"#).unwrap();
    fs::write(acc_data.join("web/sessions.json"), br#"{"tokens":["secret"]}"#).unwrap();

    // Real artwork under sibling `.config/pocket-ui/{covers,boxbacks,boxsides}`.
    let cover_png = valid_1x1_png();
    let back_png = valid_1x1_png();
    let side_png = valid_1x1_png();
    fs::write(cfg_ui.join("covers/gba/Pokemon Emerald.png"), &cover_png).unwrap();
    fs::write(cfg_ui.join("boxbacks/gba/Pokemon Emerald.png"), &back_png).unwrap();
    fs::write(cfg_ui.join("boxsides/gba/Pokemon Emerald.png"), &side_png).unwrap();

    // Real ROCKNIX layout: `.acc090/data/{covers,boxbacks,boxsides}` are symlinks pointing to
    // `.config/pocket-ui/{covers,boxbacks,boxsides}` (never followed by `O_NOFOLLOW`!).
    symlink(cfg_ui.join("covers"), acc_data.join("covers")).unwrap();
    symlink(cfg_ui.join("boxbacks"), acc_data.join("boxbacks")).unwrap();
    symlink(cfg_ui.join("boxsides"), acc_data.join("boxsides")).unwrap();

    let before_tf2 = snapshot_tree(&tf2);
    let before_dst_data = snapshot_tree(&dst_data);
    let before_dst_roms = snapshot_tree(&dst_roms);
    let before_dst_bios = snapshot_tree(&dst_bios);

    // Attach the mock read-only ROCKNIX TF2 card via `extra_roots` (env-var auto-discovery via
    // `POCKETUI_ROCKNIX_TF2_ROOT` is verified in its own process in `tests/migration_rocknix_tf2.rs`
    // so parallel tests in this binary never race on process-wide environment variables).
    let games = vec![
        ShelfGame { system: "gba".into(), path: gba_rom.clone() },
        ShelfGame { system: "snes".into(), path: snes_rom.clone() },
    ];
    let mut ctx = ScanContext::new(dst_roms.clone(), None, dst_data.clone(), dst_bios.clone(), games);
    ctx.extra_roots.push(tf2.clone());
    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);

    // 1. Scan MUST be 100% read-only: 0 bytes written to source or destination, no gamelist-cache.json.
    assert_eq!(before_tf2, snapshot_tree(&tf2), "scan must leave ROCKNIX TF2 card untouched");
    assert_eq!(before_dst_data, snapshot_tree(&dst_data), "scan must write 0 bytes to dst_data");
    assert_eq!(before_dst_roms, snapshot_tree(&dst_roms), "scan must write 0 bytes to dst_roms");
    assert_eq!(before_dst_bios, snapshot_tree(&dst_bios), "scan must write 0 bytes to dst_bios");
    assert!(!dst_data.join(pocket_ui::gamelist::FILE).exists());

    // 2. Verify discovery of `.acc090/data`, saves (incl. SRAM+RTC), BIOS, metadata, and sibling artwork.
    let card = summary
        .pocket_ui_card
        .as_ref()
        .expect("ROCKNIX .acc090/data card via POCKETUI_ROCKNIX_TF2_ROOT must be detected");
    assert_eq!(card.data_rel, PathBuf::from(".acc090/data"));
    assert_eq!(card.saves.len(), 3, "Pokemon SRAM+RTC pair + Chrono Trigger SRAM");
    assert_eq!(summary.favorites_to_add.len(), 1);
    assert_eq!(summary.play_log_to_add.len(), 1);
    assert_eq!(summary.ratings_to_add.len(), 1);
    assert_eq!(summary.bios_to_import.len(), 1);
    assert_eq!(card.artwork.len(), 3, "covers, boxbacks, and boxsides from sibling .config/pocket-ui");
    assert!(card.settings_files.contains(&PathBuf::from("first-seen.tsv")));
    assert!(card.settings_files.contains(&PathBuf::from("sounds.json")));
    assert!(card.settings_files.contains(&PathBuf::from("game-settings/gba/Pokemon Emerald.json")));
    assert!(card.settings_files.contains(&PathBuf::from("core-options/gba.json")));
    assert!(card.settings_files.contains(&PathBuf::from("frames/gba/Pokemon Emerald.png")));
    assert!(
        !card.settings_files.iter().any(|p| p.to_string_lossy().contains("screenscraper")
            || p.to_string_lossy().contains("web")),
        "secrets and web sessions must never enter settings_files: {:?}",
        card.settings_files
    );

    // 3. Apply migration and verify every imported artifact + untouched source card.
    let report = migration::apply(
        &summary,
        &MigrationSelection::default(),
        &dst_data,
        &dst_bios,
        |_, _| {},
        &stop,
    );
    assert_eq!(report.saves_copied, 3);
    assert_eq!(report.saves_failed, 0);
    assert_eq!(report.favorites_added, 1);
    assert_eq!(report.play_log_added, 1);
    assert_eq!(report.ratings_added, 1);
    assert_eq!(report.bios_copied, 1);
    assert_eq!(report.artwork_copied, 3);
    assert_eq!(report.settings_copied, 5);

    assert_eq!(fs::read(dst_roms.join("gba/Pokemon Emerald.srm")).unwrap(), b"EMERALD-SRAM-V1");
    assert_eq!(fs::read(dst_roms.join("gba/Pokemon Emerald.rtc")).unwrap(), b"EMERALD-RTC-V1");
    assert_eq!(fs::read(dst_roms.join("snes/Chrono Trigger.srm")).unwrap(), b"CHRONO-SRAM-V1");
    assert_eq!(fs::read(dst_bios.join("gba_bios.bin")).unwrap(), b"GBA-BIOS-BYTES");
    assert_eq!(fs::read(dst_data.join("first-seen.tsv")).unwrap(), first_seen_bytes);
    assert_eq!(fs::read(dst_data.join("sounds.json")).unwrap(), br#"{"on":true,"volume":7}"#);
    assert_eq!(
        fs::read(dst_data.join("game-settings/gba/Pokemon Emerald.json")).unwrap(),
        br#"{"scaling":"native"}"#
    );
    assert_eq!(
        fs::read(dst_data.join("core-options/gba.json")).unwrap(),
        valid_core_opts
    );
    assert_eq!(fs::read(dst_data.join("frames/gba/Pokemon Emerald.png")).unwrap(), frame_png);
    assert_eq!(fs::read(dst_data.join("covers/gba/Pokemon Emerald.png")).unwrap(), cover_png);
    assert_eq!(fs::read(dst_data.join("boxbacks/gba/Pokemon Emerald.png")).unwrap(), back_png);
    assert_eq!(fs::read(dst_data.join("boxsides/gba/Pokemon Emerald.png")).unwrap(), side_png);

    // Secrets must NOT exist in dst_data.
    assert!(!dst_data.join("screenscraper.json").exists());
    assert!(!dst_data.join("web.json").exists());
    assert!(!dst_data.join("web").exists());

    // Source ROCKNIX card must remain 100% untouched.
    assert_eq!(before_tf2, snapshot_tree(&tf2));

    // Re-scan must be idempotent (nothing left to copy, never overwrites local files).
    let mut ctx2 = ctx.clone();
    ctx2.existing_favorites.insert(gba_rom.clone());
    ctx2.existing_ratings.insert(gba_rom.clone(), 5);
    ctx2.existing_recents.insert(snes_rom.clone(), 1_760_000_100);
    let summary2 = migration::scan(&ctx2, &stop);
    assert!(
        summary2.pocket_ui_card.is_none(),
        "second scan after full ROCKNIX import must see nothing left to copy"
    );
    assert!(summary2.bios_to_import.is_empty());
}

#[test]
fn rocknix_acc090_symlink_escape_is_blocked_and_never_followed() {
    let tmp = TempTree::new("rocknix-symlink-escape");
    let outside = tmp.path().join("outside-secret");
    fs::create_dir_all(outside.join("gba")).unwrap();
    let secret_png = valid_1x1_png();
    fs::write(outside.join("gba/Escape.png"), &secret_png).unwrap();
    fs::write(outside.join("secret.json"), br#"{"secret":"never"}"#).unwrap();
    fs::write(outside.join("secret.tsv"), b"secret-first-seen").unwrap();

    let dst_roms = tmp.path().join("new/roms");
    let dst_data = tmp.path().join("new/data");
    let dst_bios = tmp.path().join("new/bios");
    fs::create_dir_all(dst_roms.join("gba")).unwrap();
    fs::create_dir_all(&dst_data).unwrap();
    fs::create_dir_all(&dst_bios).unwrap();
    let gba_rom = dst_roms.join("gba/Legit.gba");
    fs::write(&gba_rom, b"ROM").unwrap();

    let card = tmp.path().join("card");
    let acc_data = card.join(".acc090/data");
    let cfg_ui = card.join(".config/pocket-ui");
    fs::create_dir_all(&acc_data).unwrap();
    fs::create_dir_all(cfg_ui.join("covers/gba")).unwrap();

    // Planted symlink escapes inside `.acc090/data/` and `.config/pocket-ui/`.
    symlink(&outside, acc_data.join("covers")).unwrap();
    symlink(&outside, acc_data.join("game-settings")).unwrap();
    symlink(outside.join("secret.tsv"), acc_data.join("first-seen.tsv")).unwrap();
    symlink(outside.join("secret.json"), acc_data.join("sounds.json")).unwrap();
    symlink(&outside, cfg_ui.join("boxbacks")).unwrap();
    symlink(outside.join("gba/Escape.png"), cfg_ui.join("covers/gba/Escape.png")).unwrap();

    // One legitimate non-symlink cover inside `.config/pocket-ui/covers/gba/`.
    let legit_png = valid_1x1_png();
    fs::write(cfg_ui.join("covers/gba/Legit.png"), &legit_png).unwrap();

    let mut ctx = ScanContext::new(
        dst_roms,
        None,
        dst_data.clone(),
        dst_bios.clone(),
        vec![ShelfGame { system: "gba".into(), path: gba_rom }],
    );
    ctx.extra_roots.push(card);

    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    let found = summary.pocket_ui_card.as_ref().expect("card detected via real sibling covers");
    assert_eq!(found.artwork.len(), 1, "only non-symlink Legit.png may be planned: {:?}", found.artwork);
    assert_eq!(found.artwork[0].dst_rel, PathBuf::from("covers/gba/Legit.png"));
    assert!(found.settings_files.is_empty(), "symlinked settings/dirs must never be planned: {:?}", found.settings_files);

    let report = migration::apply(&summary, &MigrationSelection::default(), &dst_data, &dst_bios, |_, _| {}, &stop);
    assert_eq!(report.artwork_copied, 1);
    assert_eq!(report.settings_copied, 0);
    assert!(dst_data.join("covers/gba/Legit.png").is_file());
    assert!(!dst_data.join("covers/gba/Escape.png").exists());
    assert!(!dst_data.join("boxbacks").exists());
    assert!(!dst_data.join("game-settings").exists());
    assert!(!dst_data.join("first-seen.tsv").exists());
    assert!(!dst_data.join("sounds.json").exists());
}

#[test]
fn b1_slot2_excludes_secrets_backup_cache_under_game_settings_and_core_options() {
    let tmp = TempTree::new("b1-slot2-narrow");
    let dst_roms = tmp.path().join("new/roms");
    let dst_data = tmp.path().join("new/data");
    let dst_bios = tmp.path().join("new/bios");
    fs::create_dir_all(dst_roms.join("gba")).unwrap();
    fs::create_dir_all(&dst_data).unwrap();
    fs::create_dir_all(&dst_bios).unwrap();
    let gba_rom = dst_roms.join("gba/Pokemon.gba");
    fs::write(&gba_rom, b"ROM").unwrap();

    let card = tmp.path().join("old-card");
    let acc_data = card.join(".acc090/data");
    fs::create_dir_all(acc_data.join("game-settings/gba")).unwrap();
    fs::create_dir_all(acc_data.join("game-settings/backup")).unwrap();
    fs::create_dir_all(acc_data.join("core-options/gba")).unwrap();
    fs::create_dir_all(acc_data.join("core-options/backup")).unwrap();

    // Legitimate settings/core-option files that MUST be migrated
    let valid_core_opts = br#"{"core":"mgba","rom":"/storage/roms/gba/Pokemon.gba","options":[{"key":"mgba_frameskip","label":"Frameskip","values":[{"value":"0","label":"0"}],"default":"0","current":"0"}]}"#;
    fs::write(acc_data.join("game-settings/gba.json"), br#"{"scaling":"native"}"#).unwrap();
    fs::write(acc_data.join("game-settings/gba/Pokemon.json"), br#"{"effect":"grid","opt.mgba_frameskip":"0","ctl.a":"b"}"#).unwrap();
    fs::write(acc_data.join("core-options/gba.json"), valid_core_opts).unwrap();

    // Games whose names hold "key", "log" or "pass".
    fs::create_dir_all(acc_data.join("game-settings/snes")).unwrap();
    fs::create_dir_all(acc_data.join("game-settings/scummvm")).unwrap();
    fs::write(acc_data.join("game-settings/snes/Donkey Kong Country (USA).json"), br#"{"scaling":"native"}"#).unwrap();
    fs::write(acc_data.join("game-settings/scummvm/Monkey Island.json"), br#"{"scaling":"native"}"#).unwrap();

    // Sensitive/junk/non-schema files that MUST NEVER be migrated
    fs::write(acc_data.join("game-settings/snes/wifi.json"), br#"{"scaling":"native"}"#).unwrap();
    fs::write(acc_data.join("game-settings/secrets.json"), br#"{"token":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("game-settings/backup/old.json"), br#"{"old":true}"#).unwrap();
    fs::write(acc_data.join("game-settings/gba/api_key.json"), br#"{"key":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("game-settings/gba/wifi_pass.json"), br#"{"pass":"TOP-SECRET"}"#).unwrap();
    // Benign filename under a known system containing arbitrary non-schema fields (must be excluded by content check!).
    fs::write(acc_data.join("game-settings/gba/auth.json"), br#"{"bearer":"TOP-SECRET","user":"alice"}"#).unwrap();
    fs::write(acc_data.join("core-options/gba/auth.opt"), b"api_token = \"TOP-SECRET\"\n").unwrap();
    fs::write(acc_data.join("core-options/snes.json"), br#"{"arbitrary":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("core-options/nes.json"), br#"{"core":"nestopia","rom":"/roms/nes/A.nes","extra":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("core-options/backup/cache.json"), br#"{"cache":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("core-options/secrets.json"), br#"{"secret":"TOP-SECRET"}"#).unwrap();
    fs::write(acc_data.join("core-options/gba/debug.log"), b"log-line").unwrap();

    let mut ctx = ScanContext::new(
        dst_roms,
        None,
        dst_data.clone(),
        dst_bios.clone(),
        vec![ShelfGame { system: "gba".into(), path: gba_rom }],
    );
    ctx.extra_roots.push(card);

    let stop = AtomicBool::new(false);
    let summary = migration::scan(&ctx, &stop);
    let found = summary.pocket_ui_card.as_ref().expect("slot-2 card detected");
    let planned: Vec<String> = found
        .settings_files
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    for want in [
        "game-settings/gba.json",
        "game-settings/gba/Pokemon.json",
        "game-settings/snes/Donkey Kong Country (USA).json",
        "game-settings/scummvm/Monkey Island.json",
        "core-options/gba.json",
    ] {
        assert!(planned.iter().any(|p| p == want), "missing {want} in {planned:?}");
    }
    for forbid in [
        "secrets.json",
        "backup",
        "api_key",
        "wifi_pass",
        "auth.json",
        "auth.opt",
        "snes.json",
        "nes.json",
        "cache.json",
        "debug.log",
    ] {
        assert!(
            !planned.iter().any(|p| p.contains(forbid)),
            "forbidden file '{forbid}' planned in slot-2 scan: {planned:?}"
        );
    }

    let rep = migration::apply(&summary, &MigrationSelection::default(), &dst_data, &dst_bios, |_, _| {}, &stop);
    assert_eq!(rep.settings_copied, 5);
    assert!(dst_data.join("game-settings/gba/Pokemon.json").is_file());
    assert!(dst_data.join("core-options/gba.json").is_file());
    assert!(dst_data.join("game-settings/snes/Donkey Kong Country (USA).json").is_file());
    assert!(dst_data.join("game-settings/scummvm/Monkey Island.json").is_file());
    assert!(!dst_data.join("game-settings/snes/wifi.json").exists());
    assert!(!dst_data.join("game-settings/secrets.json").exists());
    assert!(!dst_data.join("game-settings/backup").exists());
    assert!(!dst_data.join("game-settings/gba/api_key.json").exists());
    assert!(!dst_data.join("game-settings/gba/auth.json").exists());
    assert!(!dst_data.join("core-options/gba/auth.opt").exists());
    assert!(!dst_data.join("core-options/snes.json").exists());
    assert!(!dst_data.join("core-options/nes.json").exists());
    assert!(!dst_data.join("core-options/backup/cache.json").exists());
    assert!(!dst_data.join("core-options/secrets.json").exists());

    // TOCTOU defense: if a scanned valid game-settings file is swapped to arbitrary fields
    // between `scan` and `apply`, `apply` must still re-validate and refuse to copy it.
    let dst_data_toctou = tmp.path().join("new/data-toctou");
    fs::create_dir_all(&dst_data_toctou).unwrap();
    fs::write(
        acc_data.join("game-settings/gba/Pokemon.json"),
        br#"{"bearer":"TOCTOU-SECRET"}"#,
    )
    .unwrap();
    let rep_toctou = migration::apply(
        &summary,
        &MigrationSelection::default(),
        &dst_data_toctou,
        &dst_bios,
        |_, _| {},
        &stop,
    );
    assert_eq!(rep_toctou.settings_copied, 4, "swapped non-schema Pokemon.json must not copy");
    assert!(!dst_data_toctou.join("game-settings/gba/Pokemon.json").exists());
}

/// A new device with a few games and a ROCKNIX card from an old one: its `/storage` is `old`.
struct TwoCards {
    tmp: TempTree,
    ctx: ScanContext,
}

impl TwoCards {
    fn new(tag: &str, games: &[(&str, &str)]) -> Self {
        let tmp = TempTree::new(tag);
        let new = |d: &str| {
            let d = tmp.path().join("new").join(d);
            fs::create_dir_all(&d).unwrap();
            d
        };
        let (roms, data, bios) = (new("roms"), new("data"), new("bios"));
        let shelf: Vec<ShelfGame> = games
            .iter()
            .map(|(system, file)| {
                let path = roms.join(system).join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, b"ROM").unwrap();
                ShelfGame { system: system.to_string(), path }
            })
            .collect();
        let mut ctx = ScanContext::new(roms, None, data, bios, shelf);
        ctx.extra_roots.push(tmp.path().join("old"));
        fs::create_dir_all(tmp.path().join("old/roms")).unwrap();
        Self { tmp, ctx }
    }

    fn old(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let p = self.tmp.path().join("old").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }

    fn scan(&self) -> MigrationSummary {
        migration::scan(&self.ctx, &AtomicBool::new(false))
    }

    fn import(&self) -> migration::MigrationReport {
        let sel = MigrationSelection::default();
        migration::apply(&self.scan(), &sel, &self.ctx.data_dir, &self.ctx.bios_dir, |_, _| {}, &AtomicBool::new(false))
    }

    fn data(&self, rel: &str) -> String {
        fs::read_to_string(self.ctx.data_dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
}

/// PSP saves lie in `PSP/SAVEDATA` of a memory stick, and on a ROCKNIX card that stick is the games folder `roms/psp`.
#[test]
fn psp_saves_come_from_the_games_folder_and_from_a_stick() {
    for (stick, tag) in [("roms/psp/PSP/SAVEDATA", "games"), ("roms/PSP/psp/SaveData", "case"), ("PSP/SAVEDATA", "stick"), ("roms/psp/SAVEDATA", "flat"), ("roms/psp/ppsspp/PSP/SAVEDATA", "darkos")] {
        let c = TwoCards::new(&format!("psp-{tag}"), &[("psp", "Peace Walker.iso")]);
        let files = [("PARAM.SFO", "SFO"), ("00000000.000", "GAME"), ("GAMEDATA/SUB.DAT", "SUB"), ("GAMEDATA/DEEP/X", "DEEP")];
        for (file, bytes) in files {
            c.old(&format!("{stick}/ULUS10509GAME/{file}"), bytes);
        }
        let summary = c.scan();
        assert_eq!(summary.saves_to_import.to_copy.len(), 4, "{stick}: each file once: {:?}", summary.saves_to_import);
        let report = c.import();
        assert_eq!((report.saves_copied, report.saves_failed), (4, 0), "{stick}");
        let dst = c.ctx.roms_root.join("psp/PSP/SAVEDATA/ULUS10509GAME");
        for (file, bytes) in files {
            assert_eq!(fs::read_to_string(dst.join(file)).ok().as_deref(), Some(bytes), "{stick}: {file}");
        }
        assert!(c.scan().saves_to_import.to_copy.is_empty(), "{stick}: nothing new a second time");
    }
}

/// A password some script left in the old card's settings stays there, whatever file it is in; the settings come across.
#[test]
fn a_secret_in_the_old_cards_settings_stays_there() {
    let c = TwoCards::new("secret", &[("gba", "Tetris.gba")]);
    let dirty = [
        ("settings.json", r#"{"theme":"shelf","appearance":"dark","wifi_password":"CANARY","accounts":{"token":"CANARY"}}"#),
        ("sounds.json", r#"{"on":true,"volume":3,"api_key":"CANARY"}"#),
        ("curator.json", r#"{"lens":true,"session":"CANARY"}"#),
        ("frames/night/pack.json", r#"{"name":"Night","token":"CANARY","frames":[{"systems":["gba"],"image":"gba.png","hole":[1,2,3,4],"key":"CANARY"}]}"#),
        ("library.json", r#"{"version":2,"password":"CANARY","games":{"/storage/roms/gba/Tetris.gba":{"hidden":true,"token":"CANARY"}}}"#),
    ];
    for (name, json) in dirty {
        c.old(&format!(".config/pocket-ui/{name}"), json);
    }
    // Nothing checks this one, so it isn't taken at all.
    c.old(".config/pocket-ui/frames/night/notes.json", r#"{"x":"CANARY"}"#);
    let report = c.import();
    assert_eq!((report.settings_copied, report.library_added), (4, 1), "{report:?}");
    let settings: serde_json::Value = serde_json::from_str(&c.data("settings.json")).unwrap();
    assert_eq!(settings, serde_json::json!({"theme": "shelf", "appearance": "dark"}));
    for (name, _) in dirty {
        assert!(!c.data(name).contains("CANARY"), "{name}");
    }
    assert!(!c.ctx.data_dir.join("frames/night/notes.json").exists());
}

/// A card with several data folders: all of them count, and of what two have, the first folder's.
#[test]
fn every_data_folder_of_a_card_is_read_and_the_first_one_wins() {
    let c = TwoCards::new("folders", &[("gba", "Tetris.gba"), ("gba", "Zelda.gba"), ("snes", "Mario.sfc")]);
    let (first, second, third) = (".acc090/data", ".config/pocket-ui", "pocket-ui");
    c.old(&format!("{first}/settings.json"), r#"{"theme":"shelf"}"#);
    c.old(&format!("{second}/settings.json"), r#"{"theme":"cabinet"}"#);
    c.old(&format!("{first}/sounds.json"), "damaged");
    c.old(&format!("{second}/sounds.json"), r#"{"on":true,"volume":3}"#);
    c.old(&format!("{second}/favorites.json"), r#"[{"system":"gba","name":"Zelda","path":"/storage/roms/gba/Zelda.gba"}]"#);
    c.old(&format!("{third}/favorites.json"), r#"[{"system":"snes","name":"Mario","path":"/storage/roms/snes/Mario.sfc"}]"#);
    let recent = |last: u64| format!(r#"[{{"system":"gba","name":"Tetris","path":"/storage/roms/gba/Tetris.gba","last_played":{last},"play_secs":60}}]"#);
    c.old(&format!("{first}/recents.json"), recent(1_760_000_000));
    c.old(&format!("{second}/recents.json"), recent(1_765_000_000));
    c.old(&format!("{first}/library.json"), r#"{"version":2,"games":{"/storage/roms/gba/Tetris.gba":{"note":"first","rating":2}}}"#);
    c.old(&format!("{second}/library.json"), r#"{"version":2,"games":{"/storage/roms/gba/Tetris.gba":{"note":"second","rating":5,"hidden":true},"/storage/roms/gba/Zelda.gba":{"rating":4}}}"#);
    c.old(&format!("{second}/game-settings/gba/Tetris.json"), r#"{"scaling":"native"}"#);
    c.old(&format!("{third}/covers/gba/Tetris.png"), valid_1x1_png());
    c.old("roms/gba/Tetris.srm", "SAVE");

    let summary = c.scan();
    let card = summary.pocket_ui_card.as_ref().expect("a pocket-ui card");
    assert_eq!(card.data_rel, PathBuf::from(first));
    assert_eq!(card.saves.len(), 1, "the saves beside the games are read once");
    let report = c.import();
    assert_eq!((report.favorites_added, report.play_log_added, report.artwork_copied, report.saves_copied), (2, 1, 1, 1), "{report:?}");
    assert_eq!(c.data("settings.json"), r#"{"theme":"shelf"}"#);
    assert_eq!(c.data("sounds.json"), r#"{"on":true,"volume":3}"#, "a damaged file doesn't hide the sound one");
    assert_eq!(c.data("game-settings/gba/Tetris.json"), r#"{"scaling":"native"}"#);
    let recents = pocket_ui::recents::Recents::load(&c.ctx.data_dir);
    assert_eq!(recents.list.iter().map(|r| r.last_played).collect::<Vec<_>>(), [1_760_000_000]);
    let library = pocket_ui::library_meta::LibraryMeta::load(&c.ctx.data_dir);
    let tetris = library.get(&c.ctx.games[0].path);
    assert_eq!((tetris.note.as_str(), tetris.rating, tetris.hidden), ("first", 2, true));
    assert_eq!(library.get(&c.ctx.games[1].path).rating, 4);
}

/// The old card's `library.json` is more than ratings: a game hidden there is hidden here, and notes, statuses, stickers and
/// the preferred version come along, without taking anything the player already set here.
#[test]
fn hidden_games_and_the_rest_of_the_library_come_along() {
    let c = TwoCards::new("library", &[("gba", "Tetris.gba"), ("gba", "Zelda.gba")]);
    c.old(
        ".config/pocket-ui/library.json",
        r#"{"version":2,"games":{
            "/storage/roms/gba/Tetris.gba":{"hidden":true,"note":"theirs","status":"completed","status_set":true,"stickers":[4],"sessions":3,"secs":900},
            "/storage/roms/gba/Gone.gba":{"hidden":true}},
            "stickers":[{"id":4,"name":"Couch"}],"preferred":{"Q1":"/storage/roms/gba/Zelda.gba"}}"#,
    );
    let (tetris, zelda) = (c.ctx.games[0].path.clone(), c.ctx.games[1].path.clone());
    let mut here = pocket_ui::library_meta::LibraryMeta::load(&c.ctx.data_dir);
    here.set_note(&tetris, "mine").unwrap();

    let summary = c.scan();
    assert!(summary.has_migration_items() && summary.pocket_ui_card.is_some(), "a library alone is worth the step");
    let off = MigrationSelection { favorites_and_ratings: false, ..Default::default() };
    assert_eq!(migration::apply(&summary, &off, &c.ctx.data_dir, &c.ctx.bios_dir, |_, _| {}, &AtomicBool::new(false)).library_added, 0);
    let report = c.import();
    assert_eq!(report.library_added, 2, "{report:?}");
    assert_eq!(report.summary_line(), "Imported details for 2 games. Originals stayed untouched.");
    let library = pocket_ui::library_meta::LibraryMeta::load(&c.ctx.data_dir);
    let t = library.get(&tetris);
    assert_eq!((t.hidden, t.note.as_str(), t.sessions, t.secs), (true, "mine", 3, 900));
    assert_eq!(t.status, pocket_ui::library_meta::Status::Completed);
    assert_eq!(library.stickers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Couch"]);
    assert_eq!(library.preferred().get("Q1").map(String::as_str), zelda.to_str());
    assert!(pocket_ui::library_meta::hidden_paths(&c.ctx.data_dir).contains(&tetris));
    assert!(c.scan().pocket_ui_card.is_none(), "the same card has nothing new");
}

/// The play log comes along with its sessions at the games' places here, from every data folder, once, and one recorded
/// before Play history was switched off stays where it is.
#[test]
fn the_play_log_comes_along_once() {
    use pocket_ui::play_log::{self, Game, Session};
    let c = TwoCards::new("history", &[("gba", "Tetris.gba")]);
    let log = |name: &str, start: u64| {
        let game = Game { path: format!("/storage/roms/gba/{name}.gba"), name: name.into(), system: "gba".into() };
        let session = Session { start, secs: 600, ended: true, tz: 3600, emulator: "mgba".into(), ..Default::default() };
        play_log::encode(&play_log::build(vec![game], vec![session], Vec::new(), Vec::new()))
    };
    c.old(".acc090/data/play-log.bin", log("Tetris", 1_760_000_000));
    c.old(".config/pocket-ui/play-log.bin", log("Gone", 1_750_000_000));
    fs::write(c.ctx.data_dir.join(play_log::FILE), log("Here", 1_770_000_000)).unwrap();

    let summary = c.scan();
    assert_eq!((summary.play_history.sessions.len(), summary.played_games()), (2, 2));
    assert!(summary.pocket_ui_card.is_some() && summary.has_migration_items());
    let report = c.import();
    assert_eq!((report.history_added, report.history_failed), (2, false));
    assert_eq!(report.summary_line(), "Imported 2 play log entries. Originals stayed untouched.");
    let got = play_log::read(&c.ctx.data_dir);
    let sessions: Vec<(&str, u64)> = got.sessions.iter().map(|s| (got.games[s.game].path.as_str(), s.start)).collect();
    let tetris = c.ctx.games[0].path.to_str().unwrap();
    assert_eq!(sessions, [("/storage/roms/gba/Gone.gba", 1_750_000_000), (tetris, 1_760_000_000), ("/storage/roms/gba/Here.gba", 1_770_000_000)]);
    assert_eq!(c.scan().play_history.sessions.len(), 0, "the same card has nothing new");

    let c = TwoCards::new("history-off", &[("gba", "Tetris.gba")]);
    c.old(".config/pocket-ui/play-log.bin", log("Tetris", 1_760_000_000));
    c.old(".config/pocket-ui/curator.json", r#"{"history":false}"#);
    assert!(c.scan().play_history.is_empty());
}

/// A damaged switch on the card, or one that is off in any of its folders read so far, keeps the play log private; so does
/// this device's own.
#[test]
fn the_play_log_stays_behind_when_its_switch_is_off_or_unreadable() {
    use pocket_ui::play_log::{self, Game, Session};
    let game = Game { path: "/storage/roms/gba/Tetris.gba".into(), name: "Tetris".into(), system: "gba".into() };
    let session = Session { start: 1_760_000_000, secs: 600, ended: true, tz: 3600, emulator: "mgba".into(), ..Default::default() };
    let log = play_log::encode(&play_log::build(vec![game], vec![session], Vec::new(), Vec::new()));
    for (tag, first, own, sessions) in [
        ("damaged", Some("{\"history\":"), None, 0),
        ("off", Some(r#"{"history":false}"#), None, 0),
        ("off-here", None, Some(r#"{"history":false}"#), 0),
        ("damaged-here", None, Some("{"), 0),
        ("on", Some(r#"{"lens":true}"#), Some(r#"{"history":true}"#), 1),
    ] {
        let c = TwoCards::new(&format!("history-{tag}"), &[("gba", "Tetris.gba")]);
        // The log lies in the card's older folder, the switch in the newer one.
        c.old(".acc090/data/settings.json", r#"{"theme":"shelf"}"#);
        c.old(".config/pocket-ui/play-log.bin", &log);
        if let Some(json) = first {
            c.old(".acc090/data/curator.json", json);
        }
        if let Some(json) = own {
            fs::write(c.ctx.data_dir.join("curator.json"), json).unwrap();
        }
        assert_eq!(c.scan().play_history.sessions.len(), sessions, "{tag}");
        assert_eq!(c.import().history_added, sessions, "{tag}");
        assert_eq!(c.ctx.data_dir.join(play_log::FILE).exists(), sessions > 0, "{tag}");
    }
}

/// A settings file with nothing in it that pocket-ui knows doesn't stand in the way of the sound one in the card's next folder.
#[test]
fn a_settings_file_that_says_nothing_hides_no_other() {
    let c = TwoCards::new("says-nothing", &[("gba", "Tetris.gba")]);
    let (first, second) = (".acc090/data", ".config/pocket-ui");
    c.old(&format!("{first}/settings.json"), r#"{"wifi_password":"CANARY"}"#);
    c.old(&format!("{second}/settings.json"), r#"{"theme":"cabinet"}"#);
    c.old(&format!("{first}/game-settings/gba/Tetris.json"), "{}");
    c.old(&format!("{second}/game-settings/gba/Tetris.json"), r#"{"scaling":"native"}"#);
    let report = c.import();
    assert_eq!(report.settings_copied, 2, "{report:?}");
    assert_eq!(c.data("settings.json"), r#"{"theme":"cabinet"}"#);
    assert_eq!(c.data("game-settings/gba/Tetris.json"), r#"{"scaling":"native"}"#);
}
