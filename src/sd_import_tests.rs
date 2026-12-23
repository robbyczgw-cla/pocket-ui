//! `sd_import` on made-up cards: the layouts other handhelds leave, the places that are taken here, a full card, links and
//! loops, ancestor symlink escapes, mount swaps, atomic SRAM+RTC & PSP save units, hardened undo, durability reporting,
//! cluster/FAT32 limits, and ENOSPC partial status.

use super::*;
use crate::testutil::TestDir;

/// A made-up handheld (`here/`: `roms/<id>`, `roms/bios`, `data/`) and another card (`card/`).
struct World {
    root: TestDir,
}

const PLENTY: fn(&Path) -> Option<u64> = |_| Some(1 << 40);

impl World {
    fn new(label: &str) -> World {
        let w = World { root: TestDir::new(&format!("sd-import-{label}")) };
        for id in ["gba", "gbc", "snes", "psx", "nds", "psp", "bios"] {
            fs::create_dir_all(w.here().join("roms").join(id)).unwrap();
        }
        fs::create_dir_all(w.data()).unwrap();
        fs::create_dir_all(w.card()).unwrap();
        w
    }

    fn here(&self) -> PathBuf {
        self.root.join("here")
    }

    fn card(&self) -> PathBuf {
        self.root.join("card")
    }

    fn data(&self) -> PathBuf {
        self.here().join("data")
    }

    fn roms(&self, rel: &str) -> PathBuf {
        self.here().join("roms").join(rel)
    }

    fn put(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn target(&self) -> Target {
        let sys = |id: &str, name: &str, exts: &[&str]| SysInfo {
            id: id.into(),
            name: name.into(),
            folder: format!("roms/{id}"),
            path: self.roms(id),
            extensions: exts.iter().map(|e| e.to_string()).collect(),
        };
        Target {
            roms_root: self.here().join("roms"),
            bios_dir: self.roms("bios"),
            data_dir: self.data(),
            catalog: vec![
                sys("gba", "Game Boy Advance", &["gba", "zip"]),
                sys("gbc", "Game Boy Color", &["gbc", "zip"]),
                sys("snes", "Super Nintendo", &["sfc", "smc", "zip"]),
                sys("psx", "PlayStation", &["cue", "bin", "chd", "m3u"]),
                sys("nds", "Nintendo DS", &["nds", "zip"]),
                sys("psp", "PlayStation Portable", &["iso", "cso", "pbp"]),
            ],
            read_in_place: vec![self.here().join("roms")],
        }
    }

    fn plan(&self) -> Plan {
        plan(&self.card(), &self.target(), &PLENTY)
    }
}

fn count<'a>(plan: &'a Plan, id: &str) -> &'a SystemCount {
    plan.systems.iter().find(|s| s.system == id).unwrap_or_else(|| panic!("{id} in {:?}", plan.systems))
}

fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(&[7u8; 40]);
    b
}

#[test]
fn a_whole_card_moves_into_the_own_places_and_stays_untouched() {
    let w = World::new("whole");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"emerald-rom");
    w.put("card/Roms/GBA/Imgs/Pokemon Emerald.png", &png());
    w.put("card/Roms/Super Nintendo Entertainment System (SFC)/Super Mario World.sfc", b"smw-rom");
    w.put("card/Roms/PS/Final Fantasy VII/Final Fantasy VII.cue", b"cue");
    w.put("card/Roms/PS/Final Fantasy VII/Final Fantasy VII.bin", b"bin-bytes");
    w.put("card/Saves/CurrentProfile/saves/mGBA/Pokemon Emerald.sav", b"emerald-save");
    w.put("card/Roms/SFC/Super Mario World.srm", b"smw-save-beside");
    w.put("card/BIOS/gba_bios.bin", b"gba-bios");
    w.put("card/BIOS/dc/dc_boot.bin", b"dc-boot");
    w.put("card/Roms/GBA/readme.txt", b"not a game");
    w.put("card/Roms/GBA/Empty.gba", b"");
    let before = tree(&w.card());

    let plan = w.plan();
    assert_eq!(plan.refusal, None, "{plan:?}");
    assert_eq!(count(&plan, "gba").games, 1);
    assert_eq!(count(&plan, "gba").saves, 1);
    assert_eq!(count(&plan, "gba").covers, 1);
    assert_eq!(count(&plan, "snes").games, 1);
    assert_eq!(count(&plan, "psx").games, 1, "a cue sheet and its track are one game");
    assert_eq!(plan.bios, 2);
    assert!(plan.conflicts.is_empty() && plan.same.is_empty());
    assert_eq!(plan.need, plan.copy.iter().map(|i| i.bytes).sum::<u64>());

    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!((out.copied, out.failed, out.kept, out.unconfirmed), (plan.copy.len(), 0, 0, 0), "{out:?}");
    assert_eq!(fs::read(w.roms("gba/Pokemon Emerald.gba")).unwrap(), b"emerald-rom");
    assert_eq!(fs::read(w.roms("gba/Pokemon Emerald.srm")).unwrap(), b"emerald-save");
    assert_eq!(fs::read(w.roms("psx/Final Fantasy VII/Final Fantasy VII.bin")).unwrap(), b"bin-bytes");
    assert_eq!(fs::read(w.roms("bios/gba_bios.bin")).unwrap(), b"gba-bios");
    assert_eq!(fs::read(w.roms("bios/dc/dc_boot.bin")).unwrap(), b"dc-boot");
    assert_eq!(fs::read(crate::covers::cover_path(&w.data(), "gba", &w.roms("gba/Pokemon Emerald.gba"))).unwrap(), png());
    assert!(!w.roms("gba/readme.txt").exists() && !w.roms("gba/Empty.gba").exists());
    assert_eq!(tree(&w.card()), before, "the other card is never changed");
    assert!(no_temp_files(&w.here()));

    let receipt = Receipt::from_json(&fs::read_to_string(out.receipt.as_ref().expect("a receipt")).unwrap()).unwrap();
    assert!(!receipt.in_progress);
    assert_eq!(receipt.lines.iter().filter(|l| l.status == "copied" && l.durable).count(), out.copied);
    let save = receipt.lines.iter().find(|l| l.kind == Kind::Save && l.dst.ends_with("Pokemon Emerald.srm")).unwrap();
    assert_eq!(save.crc, Some(crc32fast::hash(b"emerald-save")));
    assert!(save.sha256.as_ref().is_some_and(|h| h.len() == 64));
}

#[test]
fn a_save_beside_the_game_goes_beside_the_copy() {
    let w = World::new("beside");
    w.put("card/ROMS/SFC/Super Mario World.sfc", b"smw-rom");
    w.put("card/ROMS/SFC/Super Mario World.srm", b"smw-save");
    w.put("card/ROMS/gba/Golden Sun.gba", b"gs");
    w.put("card/ROMS/gba/Golden Sun.gba.sav", b"gs-save");
    let plan = w.plan();
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.failed, 0, "{plan:#?} {out:?}");
    assert_eq!(fs::read(w.roms("snes/Super Mario World.srm")).unwrap(), b"smw-save");
    assert_eq!(fs::read(w.roms("gba/Golden Sun.srm")).unwrap(), b"gs-save");
}

#[test]
fn a_different_save_here_stays_and_is_named_an_equal_one_is_nothing_to_do() {
    let w = World::new("conflict");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"emerald-rom");
    w.put("card/Roms/GBA/Golden Sun.gba", b"gs-rom");
    w.put("card/saves/gba/Pokemon Emerald.srm", b"card-save");
    w.put("card/saves/gba/Golden Sun.srm", b"same-save");
    w.put("here/roms/gba/Pokemon Emerald.srm", b"my-save-here");
    w.put("here/roms/gba/Golden Sun.srm", b"same-save");

    let plan = w.plan();
    assert_eq!(plan.save_conflicts(), 1, "{plan:?}");
    assert!(plan.conflicts.iter().any(|i| i.dst.ends_with("Pokemon Emerald.srm")));
    assert!(plan.same.iter().any(|i| i.dst.ends_with("Golden Sun.srm")));
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(fs::read(w.roms("gba/Pokemon Emerald.srm")).unwrap(), b"my-save-here");
    assert_eq!((out.kept_saves, out.copied_saves), (1, 0));
    assert!(out.sentences().iter().any(|s| s == "1 save here was different and stayed as it was."), "{:?}", out.sentences());
    let receipt = Receipt::from_json(&fs::read_to_string(out.receipt.unwrap()).unwrap()).unwrap();
    assert!(receipt.lines.iter().any(|l| l.status == "kept" && l.dst.ends_with("Pokemon Emerald.srm")));
}

#[test]
fn a_different_game_of_the_same_name_stays() {
    let w = World::new("game-conflict");
    w.put("card/Roms/GBA/Advance Wars.gba", b"card-version");
    w.put("here/roms/gba/Advance Wars.gba", b"my-version!!");
    let plan = w.plan();
    assert_eq!(plan.conflicts.len(), 1);
    apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(fs::read(w.roms("gba/Advance Wars.gba")).unwrap(), b"my-version!!");
}

#[test]
fn a_different_game_here_gets_no_save_or_cover_from_the_other_card() {
    let w = World::new("other-version");
    w.put("card/Roms/GBA/Advance Wars.gba", b"card-version");
    w.put("card/Roms/GBA/Advance Wars.sav", b"card-save-beside");
    w.put("card/saves/gba/Advance Wars.srm", b"card-save");
    w.put("card/Roms/GBA/Imgs/Advance Wars.png", &png());
    w.put("here/roms/gba/Advance Wars.gba", b"my-version!!");
    let plan = w.plan();
    assert!(plan.copy.is_empty(), "{:?}", plan.copy);
    assert_eq!(plan.conflicts.len(), 1);
    apply(&plan, &w.data(), |_, _| {}, || false);
    assert!(!w.roms("gba/Advance Wars.srm").exists());
}

#[test]
fn too_little_room_refuses_before_anything_is_copied() {
    let w = World::new("room");
    w.put("card/Roms/GBA/Big.gba", &vec![1u8; 4096]);
    let little = |_: &Path| Some(ROOM_TO_SPARE);
    let plan_low = plan(&w.card(), &w.target(), &little);
    assert_eq!(plan_low.refusal, Some(Refusal::NoRoom { need: plan_low.disk_need + ROOM_TO_SPARE, free: ROOM_TO_SPARE }));
    assert!(plan_low.disk_need >= 4096, "disk_need includes file + receipt clusters");
    let out = apply(&plan_low, &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 0);
    assert!(!w.roms("gba/Big.gba").exists());
    assert_eq!(out.sentences(), [NO_ROOM]);

    let exact_need = plan_low.disk_need + ROOM_TO_SPARE;
    let enough = |_: &Path| Some(exact_need);
    assert_eq!(super::plan(&w.card(), &w.target(), &enough).refusal, None);
}

#[test]
fn links_and_loops_are_never_followed() {
    let w = World::new("links");
    w.put("card/Roms/GBA/Real.gba", b"real");
    let secret = w.put("outside/secret.gba", b"secret");
    std::os::unix::fs::symlink(&secret, w.card().join("Roms/GBA/Linked.gba")).unwrap();
    std::os::unix::fs::symlink(w.card().join("Roms"), w.card().join("Roms/GBA/loop")).unwrap();
    std::os::unix::fs::symlink(w.root.join("outside"), w.card().join("BIOS")).unwrap();
    let plan = w.plan();
    assert_eq!(count(&plan, "gba").games, 1);
    assert!(plan.copy.iter().all(|i| i.src.starts_with(w.card()) && !i.src.to_string_lossy().contains("loop")), "{:?}", plan.copy);
    assert!(plan.links_skipped >= 2);
    assert_eq!(plan.bios, 0, "a linked BIOS folder is not read");
}

#[test]
fn the_own_games_folder_is_never_copied_onto_itself() {
    let w = World::new("self");
    w.put("here/roms/gba/Mine.gba", b"mine");
    let target = w.target();
    assert_eq!(plan(&target.roms_root, &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&w.here(), &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&w.root, &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&target.bios_dir, &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&w.roms("gba"), &target, &PLENTY).refusal, Some(Refusal::SameCard), "subdir of own roms is refused too");
    assert_eq!(w.plan().refusal, Some(Refusal::NothingFound));
    let out = apply(&plan(&w.here(), &target, &PLENTY), &w.data(), |_, _| {}, || false);
    assert_eq!(out.sentences(), [SAME_CARD]);
}

#[test]
fn a_card_read_in_place_only_brings_its_saves() {
    let w = World::new("in-place");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"rom");
    w.put("card/Saves/GBA/Pokemon Emerald.sav", b"save");
    let mut target = w.target();
    target.read_in_place.push(w.card().join("Roms"));
    let plan = plan(&w.card(), &target, &PLENTY);
    assert_eq!(plan.mode, PlanMode::InPlaceCard);
    assert_eq!(count(&plan, "gba").in_place, 1);
    assert_eq!(count(&plan, "gba").games, 0);
    assert_eq!(plan.copy.len(), 1, "{:?}", plan.copy);
    assert!(plan.writes_to_source());
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(fs::read(w.card().join("Roms/GBA/Pokemon Emerald.srm")).unwrap(), b"save");
    assert!(!out.sentences().contains(&UNTOUCHED.to_string()));
    assert!(!w.roms("gba/Pokemon Emerald.gba").exists());
}

#[test]
fn an_empty_or_unknown_card_says_nothing_was_found() {
    let w = World::new("empty");
    fs::create_dir_all(w.card().join("Roms/GBA")).unwrap();
    fs::create_dir_all(w.card().join("Saves/CurrentProfile/saves")).unwrap();
    w.put("card/Roms/Atari Jaguar/Game.j64", b"jaguar");
    w.put("card/Roms/GBA/Broken.gba", b"");
    w.put("card/BIOS/empty.bin", b"");
    let plan = w.plan();
    assert_eq!(plan.refusal, Some(Refusal::NothingFound), "{plan:?}");
    assert!(!plan.found_anything());
    assert_eq!(plan_missing(&w).refusal, Some(Refusal::NothingFound));
}

fn plan_missing(w: &World) -> Plan {
    plan(&w.root.join("no-such-card"), &w.target(), &PLENTY)
}

#[test]
fn a_second_run_copies_nothing() {
    let w = World::new("twice");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"rom");
    w.put("card/saves/gba/Pokemon Emerald.srm", b"save");
    w.put("card/bios/gba_bios.bin", b"bios");
    w.put("card/Roms/GBA/Imgs/Pokemon Emerald.png", &png());
    let first = apply(&w.plan(), &w.data(), |_, _| {}, || false);
    assert_eq!(first.copied, 4, "{first:?}");
    let again = w.plan();
    assert!(again.copy.is_empty() && again.conflicts.is_empty(), "{again:?}");
    assert_eq!(again.same.len(), 3);
    assert_eq!(again.covers_kept, 1);
    let out = apply(&again, &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 0);
    assert_eq!(out.sentences(), [ALL_HERE, UNTOUCHED]);
    assert_eq!(out.receipt, None, "nothing done, nothing written down");
}

#[test]
fn two_folders_for_one_system_copy_once() {
    let w = World::new("twins");
    w.put("card/Roms/GBA/Same.gba", b"same");
    w.put("card/Roms/Game Boy Advance (MGBA)/Same.gba", b"same");
    w.put("card/Roms/GBA/Other.gba", b"one");
    w.put("card/Roms/Game Boy Advance (MGBA)/Other.gba", b"two");
    let plan = w.plan();
    assert_eq!(plan.copy.iter().filter(|i| i.kind == Kind::Game).count(), 2, "{:?}", plan.copy);
    assert_eq!(plan.conflicts.len(), 1);
}

#[test]
fn a_save_made_while_copying_is_never_replaced() {
    let w = World::new("race");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"rom");
    w.put("here/roms/gba/Pokemon Emerald.gba", b"rom");
    w.put("card/saves/gba/Pokemon Emerald.srm", b"card-save");
    let plan = w.plan();
    assert_eq!(plan.copy.len(), 1);
    let dst = w.roms("gba/Pokemon Emerald.srm");
    let racer = dst.clone();
    set_before_publish(Some(Box::new(move || fs::write(&racer, b"made-in-game").unwrap())));
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!((out.copied, out.kept_saves), (0, 1), "{out:?}");
    assert_eq!(fs::read(&dst).unwrap(), b"made-in-game");
    assert!(no_temp_files(&w.here()));
}

#[test]
fn a_save_that_reads_back_wrong_is_not_published() {
    let w = World::new("spoiled");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"rom");
    w.put("here/roms/gba/Pokemon Emerald.gba", b"rom");
    w.put("card/saves/gba/Pokemon Emerald.srm", b"card-save");
    let plan = w.plan();
    assert_eq!(plan.copy.len(), 1);
    set_spoil_copy(true);
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!((out.copied, out.failed), (0, 1));
    assert!(!w.roms("gba/Pokemon Emerald.srm").exists());
    assert!(no_temp_files(&w.here()));
}

#[test]
fn a_stopped_copy_is_finished_by_the_next_run() {
    let w = World::new("stop");
    for n in 0..4 {
        w.put(&format!("card/Roms/GBA/Game {n}.gba"), format!("rom {n}").as_bytes());
    }
    let calls = std::cell::Cell::new(0);
    let out = apply(&w.plan(), &w.data(), |_, _| {}, || {
        calls.set(calls.get() + 1);
        calls.get() > 2
    });
    assert!(out.stopped && out.copied == 2, "{out:?}");
    assert!(out.sentences().contains(&STOPPED.to_string()));
    let rest = w.plan();
    assert_eq!((rest.copy.len(), rest.same.len()), (2, 2));
}

#[test]
fn undo_removes_only_unchanged_copies_and_quarantines_saves() {
    let w = World::new("undo");
    w.put("card/Roms/GBA/Pokemon Emerald.gba", b"rom");
    w.put("card/saves/gba/Pokemon Emerald.srm", b"card-save");
    w.put("card/Roms/GBA/Golden Sun.gba", b"gs");
    w.put("card/saves/gba/Golden Sun.srm", b"gs-save");
    let out = apply(&w.plan(), &w.data(), |_, _| {}, || false);
    // Modify Emerald's save so it must stay; leave Golden Sun's save unchanged so it gets quarantined & removed.
    fs::write(w.roms("gba/Pokemon Emerald.srm"), b"played since").unwrap();
    let receipt_path = out.receipt.as_ref().unwrap();
    let undone = undo(receipt_path, &w.target()).unwrap();
    assert_eq!(undone, Undone { removed: 3, changed: 1, gone: 0, quarantined: 1 });
    assert!(!w.roms("gba/Golden Sun.gba").exists() && !w.roms("gba/Pokemon Emerald.gba").exists());
    assert!(!w.roms("gba/Golden Sun.srm").exists());
    assert_eq!(fs::read(w.roms("gba/Pokemon Emerald.srm")).unwrap(), b"played since");
    assert!(w.card().join("Roms/GBA/Golden Sun.gba").exists());

    // Verify Golden Sun's undone save was durably quarantined!
    let stem = receipt_path.file_stem().unwrap().to_str().unwrap();
    let qfile = receipts_dir(&w.data()).join("quarantine").join(stem).join("roms/gba/Golden Sun.srm");
    assert_eq!(fs::read(qfile).unwrap(), b"gs-save");
}

#[test]
fn a_receipt_reads_back() {
    let r = Receipt {
        source: "/media/CARD".into(),
        at: 1_700_000_000,
        stopped: true,
        in_progress: false,
        lines: vec![ReceiptLine {
            kind: Kind::Bios,
            system: String::new(),
            src: "/a".into(),
            dst: "/b".into(),
            bytes: 3,
            crc: Some(0xdead_beef),
            sha256: Some("a".repeat(64)),
            status: "copied".into(),
            durable: true,
            root: Some("bios".into()),
            root_dev: Some(1),
            root_ino: Some(2),
            rel: Some("gba_bios.bin".into()),
            dst_dev: Some(1),
            dst_ino: Some(3),
            dst_mtime: Some((100, 200)),
            dst_ctime: Some((100, 200)),
            unit_dir: None,
        }],
    };
    assert_eq!(Receipt::from_json(&r.to_json()), Some(r));
    assert_eq!(Receipt::from_json("{\"version\":1}"), None, "legacy untrusted v1 receipts are rejected");
}

#[test]
fn bios_files_sorted_by_system_go_where_the_emulators_look() {
    let w = World::new("bios");
    w.put("card/Bios/PS/scph1001.bin", b"ps1");
    w.put("card/Bios/GBA/gba_bios.bin", b"gba");
    w.put("card/Bios/DC/dc_boot.bin", b"dc");
    w.put("card/Bios/np2kai/font.bmp", b"font");
    w.put("card/Bios/neogeo.zip", b"neo");
    let out = apply(&w.plan(), &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 5, "{out:?}");
    for (rel, bytes) in [("scph1001.bin", &b"ps1"[..]), ("gba_bios.bin", b"gba"), ("dc/dc_boot.bin", b"dc"), ("np2kai/font.bmp", b"font"), ("neogeo.zip", b"neo")] {
        assert_eq!(fs::read(w.roms("bios").join(rel)).unwrap(), bytes, "{rel}");
    }
}

#[test]
fn folder_names_in_any_case() {
    let w = World::new("case");
    w.put("card/roms/gba/A.gba", b"a");
    w.put("card/Bios/x.bin", b"x");
    w.put("card/SAVES/GBA/A.sav", b"s");
    let plan = w.plan();
    assert_eq!((count(&plan, "gba").games, count(&plan, "gba").saves, plan.bios), (1, 1, 1), "{plan:?}");
}

// ---- Security, Save-Safety, and Hardening Regression Tests (P0 & P1) ---------------------------------------------------

/// P0: Symlinked ancestors in destination (even with a real child directory inside!) and symlinked
/// cover folders on source can never escape authorized roots during plan or apply.
#[test]
fn ancestor_symlinks_in_destination_and_source_never_escape_roots() {
    use std::os::unix::fs::symlink;
    let w = World::new("ancestor-escape");
    let outside = w.root.join("outside");
    fs::create_dir_all(outside.join("real_sub")).unwrap();
    fs::write(outside.join("real_sub/Secret.png"), &png()).unwrap();

    // 1. Replace destination `roms/gba` with a symlink to `outside`, containing real dir `real_sub`.
    fs::remove_dir(w.roms("gba")).unwrap();
    symlink(&outside, w.roms("gba")).unwrap();
    // 2. Put a ROM inside `card/Roms/GBA/real_sub/Game.gba` so immediate parent `real_sub` is a real dir!
    w.put("card/Roms/GBA/real_sub/Game.gba", b"rom-payload");
    // 3. Put a symlinked BIOS subdir `here/roms/bios/dc -> outside`.
    symlink(&outside, w.roms("bios/dc")).unwrap();
    w.put("card/BIOS/dc/real_sub/dc_boot.bin", b"bios-payload");
    // 4. Put a symlinked cover folder `card/Roms/SFC/Imgs -> outside/real_sub`!
    w.put("card/Roms/SFC/Secret.sfc", b"sfc-rom");
    symlink(outside.join("real_sub"), w.card().join("Roms/SFC/Imgs")).unwrap();

    let plan = w.plan();
    let out = apply(&plan, &w.data(), |_, _| {}, || false);

    // Neither the GBA ROM nor the BIOS file may land inside `outside/real_sub`!
    assert!(!outside.join("real_sub/Game.gba").exists(), "destination ancestor symlink escape!");
    assert!(!outside.join("real_sub/dc_boot.bin").exists(), "BIOS ancestor symlink escape!");
    // And the symlinked cover directory must NOT have been read!
    assert!(!crate::covers::cover_path(&w.data(), "snes", &w.roms("snes/Secret.sfc")).exists(), "cover symlink followed!");
    assert_eq!(fs::read(w.roms("snes/Secret.sfc")).unwrap(), b"sfc-rom");
    assert_eq!(out.copied, 1);

    // Also test a TOCTOU swap: plan cleanly, then replace `roms/snes/sub` with a symlink before apply!
    let w2 = World::new("ancestor-toctou");
    w2.put("card/Roms/GBA/sub/Nested.gba", b"nested-rom");
    let plan2 = w2.plan();
    assert_eq!(plan2.copy.len(), 1);
    let outside2 = w2.root.join("outside2");
    fs::create_dir_all(&outside2).unwrap();
    symlink(&outside2, w2.roms("gba/sub")).unwrap();
    let out2 = apply(&plan2, &w2.data(), |_, _| {}, || false);
    assert_eq!((out2.copied, out2.failed), (0, 1));
    assert!(!outside2.join("Nested.gba").exists(), "TOCTOU destination symlink escape!");
}

/// P0: Swapping the source card directory between `plan` and `apply` is detected by root identity
/// and refused before copying a single file.
#[test]
fn card_swapped_between_plan_and_apply_is_refused() {
    let w = World::new("card-swap");
    w.put("card/Roms/GBA/Game.gba", b"original-card-rom");
    let plan = w.plan();
    assert_eq!(plan.refusal, None);
    assert_eq!(plan.copy.len(), 1);

    // Swap `card/` with a different directory inode (simulates another SD card mounted at the same path).
    fs::rename(w.card(), w.root.join("card-old")).unwrap();
    w.put("card/Roms/GBA/Game.gba", b"other-card-rom");

    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.refusal, Some(Refusal::CardChanged));
    assert_eq!(out.copied, 0);
    assert!(!w.roms("gba/Game.gba").exists());
    assert_eq!(out.sentences(), [CARD_CHANGED]);
}

/// P0: SRAM + RTC are planned and published atomically as one unit: existing SRAM blocks source RTC,
/// existing RTC blocks source SRAM, and fresh SRAM+RTC copy together atomically.
#[test]
fn sram_and_rtc_never_mix_generations_and_fresh_pair_copies_atomically() {
    let w = World::new("sram-rtc");
    // Game 1: destination already has SRAM without RTC; source has SRAM + RTC -> must NOT mix!
    w.put("card/Roms/GBC/Crystal.gbc", b"crystal-rom");
    w.put("here/roms/gbc/Crystal.gbc", b"crystal-rom");
    w.put("here/roms/gbc/Crystal.srm", b"player-sram-only");
    w.put("card/Saves/GBC/Crystal.sav", b"card-old-sram");
    w.put("card/Saves/GBC/Crystal.rtc", b"card-old-rtc");

    // Game 2: fresh game with BOTH SRAM + RTC -> copied atomically as one unit!
    w.put("card/Roms/GBC/Gold.gbc", b"gold-rom");
    w.put("card/Roms/GBC/Gold.srm", b"gold-sram");
    w.put("card/Roms/GBC/Gold.rtc", b"gold-rtc");

    let plan = w.plan();
    assert_eq!(plan.refusal, None);
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.failed, 0, "{out:?}");
    assert_eq!(fs::read(w.roms("gbc/Crystal.srm")).unwrap(), b"player-sram-only");
    assert!(!w.roms("gbc/Crystal.rtc").exists(), "source RTC must never be added beside existing SRAM");
    assert_eq!(fs::read(w.roms("gbc/Gold.srm")).unwrap(), b"gold-sram");
    assert_eq!(fs::read(w.roms("gbc/Gold.rtc")).unwrap(), b"gold-rtc");
}

/// P0: PSP SAVEDATA slots are staged and published atomically per Save-ID directory; an existing
/// Save-ID is never mixed with missing files from another generation.
#[test]
fn psp_savedata_publishes_atomically_and_never_mixes_existing_slot() {
    let w = World::new("psp-unit");
    w.put("card/Roms/PSP/Persona.cso", b"psp-rom");
    // Occupied slot ULUS10041: destination has DATA.BIN only; source has DATA.BIN + PARAM.SFO.
    w.put("here/roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"player-data");
    w.put("card/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"card-data");
    w.put("card/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"card-sfo");
    // Fresh slot ULUS10042: must publish atomically as a complete directory.
    w.put("card/PSP/SAVEDATA/ULUS10042/DATA.BIN", b"slot2-data");
    w.put("card/PSP/SAVEDATA/ULUS10042/PARAM.SFO", b"slot2-sfo");

    let plan = w.plan();
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.failed, 0, "{out:?}");
    assert_eq!(fs::read(w.roms("psp/PSP/SAVEDATA/ULUS10041/DATA.BIN")).unwrap(), b"player-data");
    assert!(!w.roms("psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO").exists(), "must never mix PARAM.SFO into existing PSP Save-ID");
    assert_eq!(fs::read(w.roms("psp/PSP/SAVEDATA/ULUS10042/DATA.BIN")).unwrap(), b"slot2-data");
    assert_eq!(fs::read(w.roms("psp/PSP/SAVEDATA/ULUS10042/PARAM.SFO")).unwrap(), b"slot2-sfo");
    assert!(no_temp_files(&w.here()));
}

/// A PSP slot comes with every file of it, an empty one too, or stays on the card when one can't be looked at.
#[test]
fn a_psp_slot_is_never_imported_in_part() {
    let w = World::new("psp-part");
    w.put("card/Roms/PSP/Persona.cso", b"psp-rom");
    for slot in ["ULUS10042", "ULUS10043"] {
        w.put(&format!("card/PSP/SAVEDATA/{slot}/PARAM.SFO"), b"sfo");
        w.put(&format!("card/PSP/SAVEDATA/{slot}/EMPTY.BIN"), b"");
    }
    w.put("card/PSP/SAVEDATA/ULUS10043/LOST.BIN", b"lost");
    crate::fsutil::dirfd::stat_fails_for(Some("LOST.BIN"));
    let plan = w.plan();
    crate::fsutil::dirfd::stat_fails_for(None);
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.failed, 0, "{out:?}");
    assert_eq!(fs::read(w.roms("psp/PSP/SAVEDATA/ULUS10042/EMPTY.BIN")).unwrap(), b"");
    assert_eq!(fs::read(w.roms("psp/PSP/SAVEDATA/ULUS10042/PARAM.SFO")).unwrap(), b"sfo");
    assert!(!w.roms("psp/PSP/SAVEDATA/ULUS10043").exists());
}

/// P0: `undo` rejects external receipt paths, path traversal in JSON, tampered roots, and refuses
/// to delete a file swapped for a different inode even when it holds identical bytes.
#[test]
fn undo_enforces_root_bounds_and_file_identity() {
    let w = World::new("undo-hard");
    w.put("card/Roms/GBA/Game.gba", b"rom-bytes");
    let out = apply(&w.plan(), &w.data(), |_, _| {}, || false);
    let receipt_path = out.receipt.unwrap();

    // 1. A receipt outside `<data>/card-imports/` is rejected.
    let outside_victim = w.put("outside/victim.txt", b"rom-bytes");
    let fake_receipt = w.put("outside/fake.json", &fs::read(&receipt_path).unwrap());
    assert!(undo(&fake_receipt, &w.target()).is_err(), "receipt outside card-imports must be rejected");
    assert!(outside_victim.exists());

    // 2. A tampered receipt inside card-imports with `../` traversal is rejected.
    let tampered_text = fs::read_to_string(&receipt_path).unwrap().replace("gba/Game.gba", "../../../outside/victim.txt");
    let bad_path = receipts_dir(&w.data()).join("tampered.json");
    fs::write(&bad_path, tampered_text).unwrap();
    assert!(undo(&bad_path, &w.target()).is_err(), "traversal rel must be rejected");
    assert!(outside_victim.exists());

    // 3. Replace `roms/gba/Game.gba` with a NEW file holding the EXACT SAME bytes (different inode!).
    let game_dst = w.roms("gba/Game.gba");
    fs::remove_file(&game_dst).unwrap();
    fs::write(&game_dst, b"rom-bytes").unwrap();
    let undone = undo(&receipt_path, &w.target()).unwrap();
    assert_eq!(undone.removed, 0, "file replaced with new inode must not be deleted even with identical bytes");
    assert_eq!(undone.changed, 1);
    assert!(game_dst.exists());
}

/// P1: If a different ROM appears at the destination between `plan` and `apply` (or ROM copy fails),
/// dependent saves and covers are blocked and never placed beside the wrong ROM.
#[test]
fn dependent_save_is_blocked_when_different_rom_arrives_before_apply() {
    let w = World::new("dep-rom");
    w.put("card/Roms/GBA/Advance Wars.gba", b"card-rom-v1");
    w.put("card/saves/gba/Advance Wars.srm", b"card-save-v1");
    w.put("card/Roms/GBA/Imgs/Advance Wars.png", &png());

    let plan = w.plan();
    assert_eq!(plan.copy.len(), 3);

    // Before apply runs, a DIFFERENT ROM of the same name lands at destination!
    w.put("here/roms/gba/Advance Wars.gba", b"other-rom-v2!");

    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 0, "neither ROM, save, nor cover may be copied beside a different ROM: {out:?}");
    assert_eq!(fs::read(w.roms("gba/Advance Wars.gba")).unwrap(), b"other-rom-v2!");
    assert!(!w.roms("gba/Advance Wars.srm").exists(), "save must not land beside a different ROM");
    assert!(!crate::covers::cover_path(&w.data(), "gba", &w.roms("gba/Advance Wars.gba")).exists());
}

/// P1: DS `.sav` at destination blocks beside-game `.dsv`, case-variant destination ROM blocks
/// dependent save, and files > 64 MiB are still compared in full rather than assumed equal by size.
#[test]
fn ds_alternate_case_collision_and_over_64mib_full_compare() {
    let w = World::new("ds-case-big");
    // DS: existing .sav blocks card's beside .dsv.
    w.put("card/Roms/NDS/Mario.nds", b"nds-rom");
    w.put("here/roms/nds/Mario.nds", b"nds-rom");
    w.put("here/roms/nds/Mario.sav", b"existing-ds-sav");
    w.put("card/Roms/NDS/Mario.dsv", b"card-ds-dsv");

    // Case-variant ROM on destination: `advance wars.gba` differs from `Advance Wars.gba`!
    w.put("card/Roms/GBA/Advance Wars.gba", b"card-rom");
    w.put("card/Roms/GBA/Advance Wars.srm", b"card-srm");
    w.put("here/roms/gba/advance wars.gba", b"diff-rom");

    let plan = w.plan();
    assert!(plan.copy.is_empty(), "neither DS .dsv nor case-colliding GBA ROM/save may be planned: {plan:?}");
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 0);
    assert!(!w.roms("nds/Mario.dsv").exists());
    assert!(!w.roms("gba/Advance Wars.srm").exists());

    // > 64 MiB sparse files with equal size but differing final byte must NOT be treated as identical!
    let big_len = (65u64 << 20) + 1;
    let a_path = w.root.join("big_a.bin");
    let b_path = w.root.join("big_b.bin");
    {
        use std::io::{Seek, SeekFrom};
        let mut fa = fs::File::create(&a_path).unwrap();
        fa.seek(SeekFrom::Start(big_len - 1)).unwrap();
        fa.write_all(&[0x11]).unwrap();
        let mut fb = fs::File::create(&b_path).unwrap();
        fb.seek(SeekFrom::Start(big_len - 1)).unwrap();
        fb.write_all(&[0x22]).unwrap();
    }
    let root_fd = DirFd::open_root_allow_mount(&w.root).unwrap();
    let (fa, ida) = root_fd.open_file_read(OsStr::new("big_a.bin")).unwrap();
    let (fb, idb) = root_fd.open_file_read(OsStr::new("big_b.bin")).unwrap();
    assert_eq!(ida.size, idb.size);
    assert!(!same_open_files(fa, ida, fb, idb), ">64 MiB files with differing tail byte must not match");
}

/// P1: Mount identity detects same physical block partition mounted at overlapping subtrees and
/// symlinked aliases of own folders.
#[test]
fn mount_identity_detects_overlapping_mounts_and_aliases() {
    use crate::fsutil::dirfd::parse_mountinfo_line;
    let m1 = parse_mountinfo_line("36 35 179:2 / /mnt/sd2 rw,relatime - exfat /dev/mmcblk1p1 rw").unwrap();
    let m2 = parse_mountinfo_line("48 35 179:2 /roms /storage/roms rw,relatime - exfat /dev/mmcblk1p1 rw").unwrap();
    let id1 = MountIdentity {
        dev: 10,
        ino: 1,
        mnt_id: Some(m1.mount_id),
        major_minor: Some(m1.major_minor),
        mount_root: Some(m1.mount_root.clone()),
        mount_point: Some(m1.mount_point.clone()),
        mount_source: Some(m1.mount_source.clone()),
        fstype: Some(m1.fstype.clone()),
        canonical_path: Some(PathBuf::from("/mnt/sd2")),
        fs_rel_path: Some(PathBuf::from("/")),
    };
    let id2 = MountIdentity {
        dev: 10,
        ino: 99,
        mnt_id: Some(m2.mount_id),
        major_minor: Some(m2.major_minor),
        mount_root: Some(m2.mount_root.clone()),
        mount_point: Some(m2.mount_point.clone()),
        mount_source: Some(m2.mount_source.clone()),
        fstype: Some(m2.fstype.clone()),
        canonical_path: Some(PathBuf::from("/storage/roms")),
        fs_rel_path: Some(PathBuf::from("/roms")),
    };
    assert!(id1.overlaps(&id2), "root mount of /dev/mmcblk1p1 overlaps subtree mount /roms of same partition");

    // Non-overlapping sibling subtrees on the same partition must NOT trigger false SameCard.
    let mut id3 = id2.clone();
    id3.ino = 100;
    id3.canonical_path = Some(PathBuf::from("/mnt/other"));
    id3.fs_rel_path = Some(PathBuf::from("/other_card"));
    assert!(!id2.overlaps(&id3));

    // Symlink alias of parent above own roms is refused as SameCard.
    let w = World::new("alias-self");
    w.put("here/roms/gba/Mine.gba", b"mine");
    let alias_parent = w.root.join("alias_link");
    std::os::unix::fs::symlink(w.here(), &alias_parent).unwrap();
    assert_eq!(plan(&alias_parent.join("roms"), &w.target(), &PLENTY).refusal, Some(Refusal::SameCard));
}

/// P1: Directory sync EIO, hardlink temp cleanup failure, syncfs fallback, and receipt write failure
/// are accurately tracked and reported instead of silently counting as confirmed copies.
#[test]
fn durability_dir_sync_hardlink_fallback_and_receipt_errors_are_reported() {
    // 1. Directory sync EIO -> published file counted as `unconfirmed`, NOT `copied`.
    let w = World::new("dir-eio");
    w.put("card/Roms/GBA/Game.gba", b"rom-bytes");
    let plan = w.plan();
    crate::fsutil::dir_syncs_fail(true);
    let out = apply(&plan, &w.data(), |_, _| {}, || false);
    crate::fsutil::dir_syncs_fail(false);
    assert_eq!(out.copied, 0);
    assert_eq!(out.unconfirmed, 1, "dir sync EIO must mark published file as unconfirmed");
    assert!(out.receipt_failed, "receipt dir sync EIO must be reported");
    assert!(out.sentences().iter().any(|s| s == "1 copied file could not be confirmed on the card."));
    assert!(out.sentences().iter().any(|s| s == RECEIPT_FAILED));

    // 2. Hardlink fallback temp-unlink failure -> file IS live, reported as `unconfirmed`, NOT `failed`.
    let w2 = World::new("hl-fail");
    w2.put("card/Roms/GBA/Game.gba", b"rom-bytes");
    let plan2 = w2.plan();
    crate::fsutil::dirfd::set_force_hardlink_unlink_fail(true);
    let out2 = apply(&plan2, &w2.data(), |_, _| {}, || false);
    crate::fsutil::dirfd::set_force_hardlink_unlink_fail(false);
    assert_eq!((out2.copied, out2.unconfirmed, out2.failed), (0, 1, 0), "{out2:?}");
    assert_eq!(fs::read(w2.roms("gba/Game.gba")).unwrap(), b"rom-bytes");
    let receipt2 = Receipt::from_json(&fs::read_to_string(out2.receipt.unwrap()).unwrap()).unwrap();
    assert_eq!(receipt2.lines[0].status, "copied_unconfirmed");
    assert!(!receipt2.lines[0].durable);

    // 3. Filesystem without dir fsync falls back to checked syncfs, and syncfs EIO surfaces!
    let w3 = World::new("syncfs-fb");
    w3.put("card/Roms/GBA/Game.gba", b"rom-bytes");
    let plan3 = w3.plan();
    crate::fsutil::dirfd::set_force_dir_fsync_unsupported(true);
    crate::fsutil::dirfd::set_force_syncfs_fail(true);
    let out3 = apply(&plan3, &w3.data(), |_, _| {}, || false);
    crate::fsutil::dirfd::set_force_dir_fsync_unsupported(false);
    crate::fsutil::dirfd::set_force_syncfs_fail(false);
    assert_eq!(out3.unconfirmed, 1);
    assert!(out3.receipt_failed);
}

/// P1: Unknown free space refuses, cluster rounding accounts for allocation units, FAT32 4 GiB limit
/// refuses oversized files, and mid-copy ENOSPC stops cleanly with partial status.
#[test]
fn space_unknown_cluster_rounding_fat32_limit_and_enospc_partial_status() {
    let w = World::new("space-hard");
    for i in 0..10 {
        w.put(&format!("card/Roms/GBA/Tiny{i}.gba"), b"x");
    }

    // 1. Unknown free space MUST refuse instead of silently proceeding!
    let unknown = |_: &Path| None;
    let p_unk = plan(&w.card(), &w.target(), &unknown);
    assert_eq!(p_unk.refusal, Some(Refusal::SpaceUnknown));
    let out_unk = apply(&p_unk, &w.data(), |_, _| {}, || false);
    assert_eq!(out_unk.copied, 0);
    assert_eq!(out_unk.sentences(), [SPACE_UNKNOWN]);

    // 2. Cluster rounding with 32 KiB clusters: ten 1-byte files require >= 10 * 32 KiB + receipt!
    let ov_32k = FsLimitsOverride { block_size: 32 << 10, max_file_size: None, free_override: None };
    let p_32k = plan_with_override(&w.card(), &w.target(), &PLENTY, Some(ov_32k));
    assert_eq!(p_32k.need, 10);
    assert!(p_32k.disk_need >= 11 * (32 << 10), "disk_need {} must reflect 32 KiB clusters + receipt", p_32k.disk_need);

    // 3. FAT32 file size limit (simulated via max_file_size = 5 bytes): refuses oversized file!
    let w_fat = World::new("fat32-limit");
    w_fat.put("card/Roms/GBA/Over.gba", b"1234567890");
    let ov_fat = FsLimitsOverride { block_size: 4096, max_file_size: Some(5), free_override: None };
    let p_fat = plan_with_override(&w_fat.card(), &w_fat.target(), &PLENTY, Some(ov_fat));
    assert!(matches!(p_fat.refusal, Some(Refusal::FileTooLarge { bytes: 10, limit: 5, .. })));
    let out_fat = apply(&p_fat, &w_fat.data(), |_, _| {}, || false);
    assert_eq!(out_fat.copied, 0);
    assert_eq!(out_fat.sentences(), [FILE_TOO_LARGE]);

    // 4. Mid-copy ENOSPC stops immediately, cleans up temp file, and sets out_of_space + stopped!
    let w_full = World::new("enospc");
    w_full.put("card/Roms/GBA/A.gba", b"aaa");
    w_full.put("card/Roms/GBA/B.gba", b"bbb");
    let p_full = w_full.plan();
    set_force_enospc(true);
    let out_full = apply(&p_full, &w_full.data(), |_, _| {}, || false);
    assert!(out_full.out_of_space && out_full.stopped);
    assert_eq!(out_full.copied, 0);
    assert_eq!(out_full.failed, 1, "must stop immediately after ENOSPC instead of continuing");
    assert!(out_full.sentences().contains(&OUT_OF_SPACE.to_string()));
    assert!(no_temp_files(&w_full.here()));
}

/// ROCKNIX slot-2 games card (`/storage/games-external` with `roms/` bound onto `/storage/roms`)
/// must run in `PlanMode::InPlaceCard` instead of being refused as `Refusal::SameCard`, while
/// direct self-imports (`/storage/roms`, `games-external/roms`, `/storage`) stay refused.
#[test]
fn rocknix_slot2_bind_mount_runs_in_place_instead_of_same_card() {
    use crate::fsutil::dirfd::parse_mountinfo_line;

    // 1. Mount topology classification using real ROCKNIX mountinfo rows.
    let m_ext = parse_mountinfo_line("36 35 179:2 / /storage/games-external rw,relatime - exfat /dev/mmcblk1p1 rw").unwrap();
    let m_roms = parse_mountinfo_line("48 35 179:2 /roms /storage/roms rw,relatime - exfat /dev/mmcblk1p1 rw").unwrap();
    let id_ext = MountIdentity {
        dev: 10,
        ino: 1,
        mnt_id: Some(m_ext.mount_id),
        major_minor: Some(m_ext.major_minor),
        mount_root: Some(m_ext.mount_root.clone()),
        mount_point: Some(m_ext.mount_point.clone()),
        mount_source: Some(m_ext.mount_source.clone()),
        fstype: Some(m_ext.fstype.clone()),
        canonical_path: Some(PathBuf::from("/storage/games-external")),
        fs_rel_path: Some(PathBuf::from("/")),
    };
    let id_roms = MountIdentity {
        dev: 10,
        ino: 99,
        mnt_id: Some(m_roms.mount_id),
        major_minor: Some(m_roms.major_minor),
        mount_root: Some(m_roms.mount_root.clone()),
        mount_point: Some(m_roms.mount_point.clone()),
        mount_source: Some(m_roms.mount_source.clone()),
        fstype: Some(m_roms.fstype.clone()),
        canonical_path: Some(PathBuf::from("/storage/roms")),
        fs_rel_path: Some(PathBuf::from("/roms")),
    };
    let mut id_ext_roms = id_ext.clone();
    id_ext_roms.ino = 99;
    id_ext_roms.canonical_path = Some(PathBuf::from("/storage/games-external/roms"));
    id_ext_roms.fs_rel_path = Some(PathBuf::from("/roms"));
    let mut id_bios = id_roms.clone();
    id_bios.ino = 101;
    id_bios.canonical_path = Some(PathBuf::from("/storage/roms/bios"));
    id_bios.fs_rel_path = Some(PathBuf::from("/roms/bios"));
    let mut id_gba = id_roms.clone();
    id_gba.ino = 102;
    id_gba.canonical_path = Some(PathBuf::from("/storage/roms/gba"));
    id_gba.fs_rel_path = Some(PathBuf::from("/roms/gba"));

    assert!(id_ext.overlaps(&id_roms));
    assert!(id_ext.strictly_contains(&id_roms));
    assert!(id_ext_roms.same_dir(&id_roms));
    assert!(
        !is_own_place_with_ids(
            &id_ext,
            &[&id_roms, &id_bios, &id_gba],
            Some(&id_roms),
            &[id_roms.clone()],
            &[id_ext_roms.clone()],
        ),
        "slot-2 card root whose `roms/` child is bound to `/storage/roms` must be allowed in-place"
    );
    assert!(
        is_own_place_with_ids(&id_roms, &[&id_roms], Some(&id_roms), &[id_roms.clone()], &[]),
        "`/storage/roms` itself is still SameCard"
    );
    assert!(
        is_own_place_with_ids(&id_ext_roms, &[&id_roms], Some(&id_roms), &[id_roms.clone()], &[]),
        "`games-external/roms` itself is still SameCard"
    );
    assert!(
        is_own_place_with_ids(&id_gba, &[&id_roms, &id_gba], Some(&id_roms), &[id_roms.clone()], &[]),
        "a system folder inside `/storage/roms` is still SameCard"
    );
    assert!(
        is_own_place_with_ids(&id_ext, &[&id_roms], Some(&id_roms), &[id_roms.clone()], &[]),
        "an overlapping ancestor without a direct `roms` child matching read_in_place stays SameCard"
    );

    // 2. End-to-end filesystem test simulating `games-external/roms` bound onto `storage/roms`.
    let root = TestDir::new("sd-import-rocknix-bind");
    let sd2 = root.join("games-external");
    let storage = root.join("storage");
    let data = storage.join("data");
    fs::create_dir_all(sd2.join("roms/gba")).unwrap();
    fs::create_dir_all(sd2.join("roms/psp")).unwrap();
    fs::create_dir_all(sd2.join("roms/bios")).unwrap();
    fs::create_dir_all(&data).unwrap();
    // Simulate ROCKNIX's bind-mount: `storage/roms` resolves to the exact same directory inode as `sd2/roms`.
    let storage_roms = storage.join("roms");
    std::os::unix::fs::symlink(sd2.join("roms"), &storage_roms).unwrap();

    fs::write(sd2.join("roms/gba/Pokemon Emerald.gba"), b"emerald-rom").unwrap();
    fs::write(sd2.join("roms/psp/Persona.cso"), b"psp-rom").unwrap();
    fs::write(sd2.join("roms/bios/already_here.bin"), b"own-bios").unwrap();
    fs::create_dir_all(sd2.join("saves/gba")).unwrap();
    fs::write(sd2.join("saves/gba/Pokemon Emerald.srm"), b"emerald-save").unwrap();
    fs::create_dir_all(sd2.join("PSP/SAVEDATA/ULUS10041")).unwrap();
    fs::write(sd2.join("PSP/SAVEDATA/ULUS10041/DATA.BIN"), b"psp-save-data").unwrap();
    fs::create_dir_all(sd2.join("BIOS")).unwrap();
    fs::write(sd2.join("BIOS/gba_bios.bin"), b"top-bios").unwrap();

    let sys = |id: &str, name: &str, exts: &[&str]| SysInfo {
        id: id.into(),
        name: name.into(),
        folder: format!("roms/{id}"),
        path: storage_roms.join(id),
        extensions: exts.iter().map(|e| e.to_string()).collect(),
    };
    let target = Target {
        roms_root: storage_roms.clone(),
        bios_dir: storage_roms.join("bios"),
        data_dir: data.clone(),
        catalog: vec![
            sys("gba", "Game Boy Advance", &["gba", "zip"]),
            sys("psp", "PlayStation Portable", &["iso", "cso", "pbp"]),
        ],
        read_in_place: vec![storage_roms.clone()],
    };

    let p = plan(&sd2, &target, &PLENTY);
    assert_eq!(p.refusal, None, "slot-2 bind-mount card must not be refused: {p:?}");
    assert_eq!(p.mode, PlanMode::InPlaceCard);
    assert_eq!(count(&p, "gba").in_place, 1);
    assert_eq!(count(&p, "gba").games, 0);
    assert_eq!(count(&p, "gba").saves, 1);
    assert_eq!(count(&p, "psp").in_place, 1);
    assert_eq!(count(&p, "psp").saves, 1);
    assert_eq!(p.bios, 1, "top-level BIOS copies while own `roms/bios` is skipped");
    assert!(p.writes_to_source());

    let out = apply(&p, &data, |_, _| {}, || false);
    assert_eq!((out.copied, out.failed, out.unconfirmed), (3, 0, 0), "{out:?}");
    assert_eq!(fs::read(storage_roms.join("gba/Pokemon Emerald.srm")).unwrap(), b"emerald-save");
    assert_eq!(fs::read(storage_roms.join("psp/PSP/SAVEDATA/ULUS10041/DATA.BIN")).unwrap(), b"psp-save-data");
    assert_eq!(fs::read(storage_roms.join("bios/gba_bios.bin")).unwrap(), b"top-bios");

    // Self-imports remain refused even in this bind-mount topology.
    assert_eq!(plan(&sd2.join("roms"), &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&sd2.join("roms/gba"), &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert_eq!(plan(&storage, &target, &PLENTY).refusal, Some(Refusal::SameCard));
    assert!(plan(&storage_roms, &target, &PLENTY).refusal.is_some(), "symlinked root is also refused");
}

/// Conflicting duplicate source saves for the same game (such as an old SRAM beside the ROM plus a
/// newer SRAM+RTC in `saves/`, or SRAM and RTC split across folders) must never mix generations or
/// silently pick one copy; they are reported as conflicts and left uncopied.
#[test]
fn duplicate_source_srams_never_mix_generations_and_report_conflict() {
    let w = World::new("dup-source-saves");

    // 1. Old SRAM beside ROM + newer SRAM & RTC in `saves/gbc`: must conflict and copy neither.
    w.put("card/Roms/GBC/Crystal.gbc", b"crystal-rom");
    w.put("card/Roms/GBC/Crystal.srm", b"old-beside-sram");
    w.put("card/saves/gbc/Crystal.srm", b"new-folder-sram");
    w.put("card/saves/gbc/Crystal.rtc", b"new-folder-rtc");

    // 2. SRAM beside ROM + RTC in `saves/gbc` (different folders, no SRAM in `saves/gbc`): must never pair!
    w.put("card/Roms/GBC/Gold.gbc", b"gold-rom");
    w.put("card/Roms/GBC/Gold.srm", b"gold-beside-sram");
    w.put("card/saves/gbc/Gold.rtc", b"gold-other-folder-rtc");

    // 3. Two differing saves beside the same ROM (`.srm` vs `.sav`): must conflict!
    w.put("card/Roms/GBA/Emerald.gba", b"emerald-rom");
    w.put("card/Roms/GBA/Emerald.srm", b"emerald-sram-a");
    w.put("card/Roms/GBA/Emerald.sav", b"emerald-sram-b");

    // 4. Same SRAM bytes beside ROM (no RTC) + same SRAM bytes WITH RTC in `saves/gbc`: differs on RTC -> conflict!
    w.put("card/Roms/GBC/Silver.gbc", b"silver-rom");
    w.put("card/Roms/GBC/Silver.srm", b"silver-sram");
    w.put("card/saves/gbc/Silver.srm", b"silver-sram");
    w.put("card/saves/gbc/Silver.rtc", b"silver-rtc");

    // 5. Byte-identical duplicate saves across both locations (no RTC mismatch): deduplicates cleanly!
    w.put("card/Roms/GBA/Minish.gba", b"minish-rom");
    w.put("card/Roms/GBA/Minish.srm", b"minish-same-save");
    w.put("card/saves/gba/Minish.sav", b"minish-same-save");

    let p = w.plan();
    assert_eq!(p.refusal, None);
    assert_eq!(p.saves(), 1, "only byte-identical Minish save may be planned: {p:?}");
    assert!(p.save_conflicts() >= 10, "all conflicting duplicate source saves must be reported: {:?}", p.conflicts);

    let out = apply(&p, &w.data(), |_, _| {}, || false);
    assert_eq!(out.failed, 0, "{out:?}");
    assert!(!w.roms("gbc/Crystal.srm").exists() && !w.roms("gbc/Crystal.rtc").exists());
    assert!(!w.roms("gbc/Gold.srm").exists() && !w.roms("gbc/Gold.rtc").exists());
    assert!(!w.roms("gba/Emerald.srm").exists());
    assert!(!w.roms("gbc/Silver.srm").exists() && !w.roms("gbc/Silver.rtc").exists());
    assert_eq!(fs::read(w.roms("gba/Minish.srm")).unwrap(), b"minish-same-save");
}

/// Repeated scans over equal-sized games reuse the verified digest cache instead of re-reading
/// every file twice, immediately catch head/middle/tail edits in 12 KiB, invalidate on interior
/// changes, and respect cancellation.
#[test]
fn repeated_scans_use_digest_cache_and_detect_edits_and_cancel() {
    let w = World::new("digest-cache");
    let big_size = 512usize << 10; // 512 KiB (>= DIGEST_CACHE_MIN_BYTES)
    let rom_bytes: Vec<u8> = (0..big_size).map(|i| ((i.wrapping_mul(17) ^ (i >> 7)) & 0xff) as u8).collect();
    w.put("card/Roms/GBA/BigGame.gba", &rom_bytes);

    // 1. Apply copies the game and populates the digest cache with zero extra reads.
    let first_plan = w.plan();
    assert_eq!(first_plan.copy.len(), 1);
    let out = apply(&first_plan, &w.data(), |_, _| {}, || false);
    assert_eq!(out.copied, 1);

    // 2. Second scan right after apply finds the game identical with ZERO full-file reads!
    reset_full_compare_reads();
    let second_plan = w.plan();
    assert!(second_plan.copy.is_empty() && second_plan.conflicts.is_empty(), "{second_plan:?}");
    assert_eq!(second_plan.same.len(), 1);
    assert_eq!(full_compare_reads(), 0, "second scan after apply must hit the verified digest cache");

    // 3. Clearing the cache: first scan hashes once, subsequent scan performs ZERO full-file reads.
    fs::remove_file(receipts_dir(&w.data()).join(DIGEST_CACHE_NAME)).unwrap();
    reset_full_compare_reads();
    let cold_plan = w.plan();
    assert_eq!(cold_plan.same.len(), 1);
    assert_eq!(full_compare_reads(), 1, "cold scan hashes once");

    reset_full_compare_reads();
    let warm_plan = w.plan();
    assert_eq!(warm_plan.same.len(), 1);
    assert_eq!(full_compare_reads(), 0, "warm scan must not re-read the whole game");

    // 4. Tail byte flip (same file size, even in the same timestamp tick) is caught via edge check with 0 full reads!
    let mut tail_changed = rom_bytes.clone();
    tail_changed[big_size - 1] ^= 0xff;
    fs::write(w.roms("gba/BigGame.gba"), &tail_changed).unwrap();
    reset_full_compare_reads();
    let tail_plan = w.plan();
    assert_eq!(tail_plan.conflicts.len(), 1, "tail edit must be detected as conflict");
    assert!(tail_plan.same.is_empty());
    assert_eq!(full_compare_reads(), 0, "edge fingerprint rejects differing tail without full read");

    // 5. Interior byte flip outside head/mid/tail windows (via new file/inode) misses cache and detects conflict!
    let mut inner_changed = rom_bytes.clone();
    inner_changed[20_000] ^= 0xff;
    let dst_path = w.roms("gba/BigGame.gba");
    fs::remove_file(&dst_path).unwrap();
    fs::write(&dst_path, &inner_changed).unwrap();
    reset_full_compare_reads();
    let inner_plan = w.plan();
    assert_eq!(inner_plan.conflicts.len(), 1, "interior edit must be detected via full compare");
    assert_eq!(full_compare_reads(), 1, "new inode must miss cache and stream-verify");

    // 6. Cancellable scan aborts immediately when stop() is true.
    reset_full_compare_reads();
    let cancelled = plan_cancellable(&w.card(), &w.target(), &PLENTY, &|| true);
    assert_eq!(cancelled.refusal, Some(Refusal::NothingFound));
    assert_eq!(full_compare_reads(), 0);
}

/// Every file of the tree under `dir` with its bytes.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let m = fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                out.insert(e.path(), fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

fn no_temp_files(dir: &Path) -> bool {
    tree(dir).keys().all(|p| !p.to_string_lossy().contains(".pocket-card-import-"))
}

/// A ROCKNIX card in slot 2 of a handheld with pocket-ui OS: its read-only mount is the second slot, and its storage
/// (`roms/<system>` with saves and `images` beside the games, `roms/bios`) is planned whole into the own places.
#[test]
fn a_rocknix_card_in_the_second_slot_is_recognised_and_planned() {
    assert_eq!(ROCKNIX_SECOND_SLOT, "/run/pocket-rocknix-tf2");
    assert!(second_slot(Path::new("/run/pocket-rocknix-tf2")) && second_slot(Path::new(SECOND_SLOT)));
    assert!(!second_slot(Path::new("/run/pocket-tf2")) && !second_slot(Path::new("/var/media/USB")));

    let w = World::new("rocknix-tf2");
    assert!(!rocknix_games(&w.card()), "an empty storage has no games to offer");
    w.put("card/roms/gba/Sample.gba", b"game");
    w.put("card/roms/gba/Sample.srm", b"save");
    w.put("card/roms/gba/images/Sample-thumb.png", &png());
    w.put("card/roms/snes/Other.sfc", b"other");
    w.put("card/roms/bios/scph1001.bin", b"bios");
    w.put("card/.config/system/configs/system.cfg", b"x=1");
    assert!(rocknix_games(&w.card()));
    let before = tree(&w.card());

    let plan = w.plan();
    assert_eq!(plan.refusal, None);
    let gba = count(&plan, "gba");
    assert_eq!((gba.games, gba.saves, gba.covers), (1, 1, 1), "{:?}", plan.copy);
    assert_eq!((count(&plan, "snes").games, plan.bios), (1, 1));
    // The free space asked for is the own card's; without room nothing is planned to be copied over it.
    let full = super::plan(&w.card(), &w.target(), &|_| Some(1));
    assert!(matches!(full.refusal, Some(Refusal::NoRoom { .. })), "{:?}", full.refusal);

    let outcome = apply(&plan, &w.data(), |_, _| {}, || false);
    assert_eq!(outcome.failed, 0);
    assert_eq!(fs::read(w.roms("gba/Sample.gba")).unwrap(), b"game");
    assert_eq!(fs::read(w.roms("gba/Sample.srm")).unwrap(), b"save");
    assert_eq!(fs::read(w.roms("bios/scph1001.bin")).unwrap(), b"bios");
    assert_eq!(tree(&w.card()), before, "the old card is only read");
}

#[test]
fn psp_slot_changed_after_scan_is_not_partially_imported() {
    let w = World::new("psp-slot-changed");
    w.put("card/roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"save-data");
    w.put("card/roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"param-sfo");
    let plan = w.plan();
    assert_eq!(plan.refusal, None);
    // A new file appears in the slot after scan and before copy: the slot must not be reported as copied whole.
    w.put("card/roms/psp/PSP/SAVEDATA/ULUS10041/EXTRA.BIN", b"late-file");
    let outcome = apply(&plan, &w.data(), |_, _| {}, || false);
    assert!(outcome.failed > 0, "changed PSP slot must fail instead of copying partially: {outcome:?}");
    assert!(!w.roms("psp/PSP/SAVEDATA/ULUS10041").exists(), "incomplete PSP slot must not be published");
}
