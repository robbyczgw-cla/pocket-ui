//! pocket-ui on BaseOS (H700) reuses the Brick transaction and boot rollback: the card's pocket-ui/start.sh is
//! deploy/brick/boot.sh there too (deploy/baseos/System/launch_frontend.sh runs it).
use super::*;

/// A BaseOS program folder (`BASEOS-PORT` marker, brick-hw, no Brick pictures) whose start script is `start`.
fn baseos_package(dir: &Path, version: &str, marker: Option<&str>, start: &str) -> Release {
    let (_, archive) = app_tarball(dir, version, Some(version), start);
    let src = dir.join(format!("app-src-{version}"));
    std::fs::remove_dir_all(src.join("msg")).unwrap();
    if let Some(m) = marker {
        std::fs::write(src.join(m), "1\n").unwrap();
    }
    complete_baseos_folder(&src);
    assert!(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&src).arg(".").status().unwrap().success());
    let bytes = std::fs::read(&archive).unwrap();
    Release { version: version.into(), url: archive.file_name().unwrap().to_str().unwrap().into(),
        size: bytes.len() as u64, sha256: store::sha256_hex(&bytes), mirrors: vec![], preferred_sources: vec![], notes: String::new() }
}

/// The files only a BaseOS package brings: the sound and system lists and every hardware helper.
const BASEOS_HELPERS: &[&str] = &[
    "baseos-hdmi", "baseos-suspend", "brick-bluetooth", "brick-bluetoothctl", "brick-ssh", "brick-syncthing", "brick-tailscale",
    "brightness", "grim", "nmcli", "pactl", "systemctl", "tailscale", "timedatectl", "volume", "wifictl",
];

fn complete_baseos_folder(src: &Path) {
    std::fs::write(src.join("asoundrc"), "pcm.!default { type hw card audiocodec }\n").unwrap();
    std::fs::write(
        src.join("es_systems.cfg"),
        "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core></cores></emulator></emulators></system></systemList>\n",
    )
    .unwrap();
    std::fs::create_dir_all(src.join("hwroot/usr/bin")).unwrap();
    for h in BASEOS_HELPERS {
        write_executable(&src.join("hwroot/usr/bin").join(h), "#!/bin/sh\nexit 0\n");
    }
}

/// Re-packs `rel`'s source folder after `change` and returns the release for it.
fn repack(dir: &Path, rel: &Release, change: impl FnOnce(&Path)) -> Release {
    let src = dir.join(format!("app-src-{}", rel.version));
    change(&src);
    let archive = dir.join(&rel.url);
    assert!(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&src).arg(".").status().unwrap().success());
    let bytes = std::fs::read(&archive).unwrap();
    Release { size: bytes.len() as u64, sha256: store::sha256_hex(&bytes), ..rel.clone() }
}

/// A package that lacks one of the files only it can bring (the sound list, the system list, a hardware helper), whose
/// helper can't run, or whose system list names a core it doesn't carry is refused before anything moves: the running
/// version stays. Red before: the list was the Brick's few programs, and such a package was put in place.
#[test]
fn baseos_refuses_a_package_without_its_sound_list_system_list_helpers_or_listed_cores() {
    let mut cases: Vec<(String, Box<dyn Fn(&Path)>, &str)> = vec![
        ("asoundrc".into(), Box::new(|s: &Path| std::fs::remove_file(s.join("asoundrc")).unwrap()), "missing asoundrc"),
        ("es_systems".into(), Box::new(|s: &Path| std::fs::remove_file(s.join("es_systems.cfg")).unwrap()), "missing es_systems.cfg"),
        (
            "core".into(),
            Box::new(|s: &Path| std::fs::remove_file(s.join("cores/gpsp_libretro.so")).unwrap()),
            "missing the gpsp core",
        ),
        (
            "not runnable".into(),
            Box::new(|s: &Path| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(s.join("hwroot/usr/bin/volume"), std::fs::Permissions::from_mode(0o644)).unwrap()
            }),
            "hwroot/usr/bin/volume can't run",
        ),
    ];
    for h in BASEOS_HELPERS {
        let h = h.to_string();
        let f = format!("hwroot/usr/bin/{h}");
        cases.push((h.clone(), Box::new(move |s: &Path| std::fs::remove_file(s.join(&f)).unwrap()), "missing hwroot/usr/bin/"));
    }
    for (i, (what, change, says)) in cases.into_iter().enumerate() {
        let dir = TestDir::new(&format!("baseos-incomplete-{i}"));
        let p = baseos_card(&dir);
        let rel = baseos_package(&dir, "2", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
        let rel = repack(&dir, &rel, change);
        let error = install(&dir, &p, &rel).unwrap_err();
        assert!(error.contains(says) && error.contains("Nothing was changed"), "{what}: {error}");
        assert_eq!(release_of(&p, "app"), "1", "{what}: the running version stays");
        assert!(!p.join("app.new").exists() && !p.join("storage/pocket-ui/update-pending").exists(), "{what}");
    }
}

/// A card as the BaseOS image or zip leaves it: pocket-ui/start.sh is the shared boot script from the first install on.
fn baseos_card(dir: &Path) -> PathBuf {
    let p = card(dir);
    std::fs::write(p.join("start.sh"), include_bytes!("../../../deploy/brick/boot.sh")).unwrap();
    p
}

fn install(dir: &Path, p: &Path, rel: &Release) -> Result<(), String> {
    let url = format!("file://{}/update.json", dir.display());
    super::super::brick::install_folder_with(&TOOLS, rel, &url, p, &Cancel::new(), &|_| {}, &plenty,
        &crate::untar::unpack_file_skipping, super::super::brick::Folder::Baseos)
}

/// Every `<core>` tag in the real `deploy/baseos/es_systems.cfg` must correspond to a real libretro core
/// (never a standalone runner like `pico8`), so existing BaseOS OTA installers accept the update cleanly.
#[test]
fn baseos_shipped_es_systems_only_lists_libretro_cores_in_core_tags() {
    let dir = TestDir::new("baseos-es-ota");
    let app = dir.join("app");
    std::fs::create_dir_all(app.join("cores")).unwrap();
    let xml = include_str!("../../../deploy/baseos/es_systems.cfg");
    std::fs::write(app.join("es_systems.cfg"), xml).unwrap();
    let doc = roxmltree::Document::parse(xml).unwrap();
    for emu in doc.descendants().filter(|n| n.has_tag_name("emulator")) {
        let name = emu.attribute("name").unwrap_or("");
        for core in emu.descendants().filter(|n| n.has_tag_name("core")) {
            let core_name = core.text().unwrap_or("").trim();
            assert_eq!(name, "pocket-core", "non-pocket-core emulator '{name}' must not declare <core>{core_name}</core>");
            std::fs::write(app.join("cores").join(format!("{core_name}_libretro.so")), b"elf").unwrap();
        }
    }
    assert_eq!(
        super::super::brick::missing_listed_core(&app, None, &super::super::brick_delta::Delta::default()),
        Ok(None)
    );
}

#[test]
fn baseos_ota_refuses_symlinked_parent_delta_multiline_missing_core_and_unreadable_es_systems() {
    let same_core = vec![0x5Au8; 80_000];

    // 1. Linked parent folder (`app/cores -> outside_dir`) + unchanged >64 KiB file outside `app/`:
    //    must NEVER be reused via delta, must NOT count as present in `missing_listed_core`, and end-to-end
    //    install must unpack cleanly from the tarball while leaving `outside_dir` completely untouched!
    let dir = TestDir::new("baseos-delta-linked-parent");
    let p = baseos_card(&dir);
    let outside = dir.join("outside_cores");
    std::fs::create_dir_all(&outside).unwrap();
    let outside_core = outside.join("gpsp_libretro.so");
    std::fs::write(&outside_core, &same_core).unwrap();
    let _ = std::fs::remove_dir_all(p.join("app/cores"));
    std::os::unix::fs::symlink(&outside, p.join("app/cores")).unwrap();

    let rel = baseos_package(&dir, "2", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let rel = repack(&dir, &rel, |src| {
        std::fs::write(src.join("cores/gpsp_libretro.so"), &same_core).unwrap();
    });
    let plan = super::super::brick_delta::plan(&dir.join(&rel.url), &p, &[]);
    assert!(
        !plan.skips("cores/gpsp_libretro.so"),
        "symlinked parent app/cores -> outside_dir must not schedule delta reuse: {plan:?}"
    );
    // Even if a forged delta claimed `cores/gpsp_libretro.so`, `missing_listed_core` must refuse the symlinked parent!
    let fake_staging = dir.join("fake_staging");
    std::fs::create_dir_all(&fake_staging).unwrap();
    std::fs::write(
        fake_staging.join("es_systems.cfg"),
        "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core>gpsp</core></cores></emulator></emulators></system></systemList>\n",
    )
    .unwrap();
    let forged = super::super::brick_delta::Delta { moves: vec!["cores/gpsp_libretro.so".into()] };
    assert_eq!(
        super::super::brick::missing_listed_core(&fake_staging, Some(&p.join("app")), &forged),
        Ok(Some("gpsp".into())),
        "missing_listed_core must reject symlinked parent app/cores -> outside_dir"
    );
    // Full install unpacks fresh cores/ from tarball and leaves outside_dir/gpsp_libretro.so untouched.
    install(&dir, &p, &rel).unwrap();
    assert_eq!(release_of(&p, "app"), "2");
    assert_eq!(std::fs::read(&outside_core).unwrap(), same_core, "outside file must remain intact");
    assert!(
        std::fs::symlink_metadata(p.join("app/cores")).unwrap().is_dir(),
        "installed app/cores must be a real unpacked directory"
    );
}

#[test]
fn baseos_ota_missing_listed_core_parses_multiline_xml_and_errors_on_unreadable_cfg() {
    // 1. Multiline `<core\n  default="true">foo</core>` must be parsed by `missing_listed_core` (same XML parser as emu_choice).
    let dir2 = TestDir::new("baseos-xml-multiline-core");
    let st2 = dir2.join("staging");
    std::fs::create_dir_all(st2.join("cores")).unwrap();
    std::fs::write(
        st2.join("es_systems.cfg"),
        "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core\n  default=\"true\">foo</core></cores></emulator></emulators></system></systemList>\n",
    )
    .unwrap();
    assert_eq!(
        super::super::brick::missing_listed_core(&st2, None, &super::super::brick_delta::Delta::default()),
        Ok(Some("foo".into())),
        "multiline <core\\n ...>foo</core> must detect missing core foo"
    );
    std::fs::write(st2.join("cores/foo_libretro.so"), b"elf").unwrap();
    assert_eq!(
        super::super::brick::missing_listed_core(&st2, None, &super::super::brick_delta::Delta::default()),
        Ok(None)
    );

    // 3. Missing, unreadable (directory), or malformed `es_systems.cfg` MUST return Err (never Ok(None)!).
    let dir3 = TestDir::new("baseos-xml-missing-unreadable");
    let st3 = dir3.join("staging");
    std::fs::create_dir_all(&st3).unwrap();
    assert!(
        super::super::brick::missing_listed_core(&st3, None, &super::super::brick_delta::Delta::default()).is_err(),
        "missing es_systems.cfg must return Err, not silently pass"
    );
    std::fs::create_dir(st3.join("es_systems.cfg")).unwrap();
    assert!(
        super::super::brick::missing_listed_core(&st3, None, &super::super::brick_delta::Delta::default()).is_err(),
        "unreadable es_systems.cfg (directory) must return Err"
    );
    std::fs::remove_dir(st3.join("es_systems.cfg")).unwrap();
    std::fs::write(st3.join("es_systems.cfg"), "<systemList><unclosed").unwrap();
    assert!(
        super::super::brick::missing_listed_core(&st3, None, &super::super::brick_delta::Delta::default()).is_err(),
        "malformed XML es_systems.cfg must return Err"
    );
}

#[test]
fn baseos_delta_ota_accepts_reused_unchanged_cores_and_still_refuses_genuinely_missing_cores() {
    let same_core = vec![0x5Au8; 80_000];
    let second_core = vec![0xA5u8; 80_000];

    // 1. Whole `cores/` directory byte-identical between running `app/` and new OTA tarball:
    //    `brick_delta` skips the whole `cores` directory so `app.new/cores/` is empty during validation,
    //    then `move_reused` moves `cores` in. The end-to-end BaseOS upgrade MUST succeed.
    let dir = TestDir::new("baseos-delta-whole-cores");
    let p = baseos_card(&dir);
    std::fs::create_dir_all(p.join("app/cores")).unwrap();
    std::fs::write(p.join("app/cores/gpsp_libretro.so"), &same_core).unwrap();
    std::fs::write(p.join("app/cores/mgba_libretro.so"), &second_core).unwrap();
    let rel = baseos_package(&dir, "2", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let rel = repack(&dir, &rel, |src| {
        std::fs::write(src.join("cores/gpsp_libretro.so"), &same_core).unwrap();
        std::fs::write(src.join("cores/mgba_libretro.so"), &second_core).unwrap();
        std::fs::write(
            src.join("es_systems.cfg"),
            "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>\n",
        )
        .unwrap();
    });
    let plan = super::super::brick_delta::plan(&dir.join(&rel.url), &p, &[]);
    assert!(plan.skips("cores/gpsp_libretro.so") && plan.moves.contains(&"cores".to_string()), "delta must skip unchanged cores/: {plan:?}");
    install(&dir, &p, &rel).unwrap();
    assert_eq!(release_of(&p, "app"), "2");
    assert_eq!(std::fs::read(p.join("app/cores/gpsp_libretro.so")).unwrap(), same_core);
    assert_eq!(std::fs::read(p.join("app/cores/mgba_libretro.so")).unwrap(), second_core);

    // 2. Single unchanged >= 64 KiB core skipped while another core changed: MUST also succeed.
    let dir2 = TestDir::new("baseos-delta-single-core");
    let p2 = baseos_card(&dir2);
    std::fs::create_dir_all(p2.join("app/cores")).unwrap();
    std::fs::write(p2.join("app/cores/gpsp_libretro.so"), &same_core).unwrap();
    std::fs::write(p2.join("app/cores/mgba_libretro.so"), &second_core).unwrap();
    let rel2 = baseos_package(&dir2, "3", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let updated_mgba = vec![0xC3u8; 80_000];
    let rel2 = repack(&dir2, &rel2, |src| {
        std::fs::write(src.join("cores/gpsp_libretro.so"), &same_core).unwrap();
        std::fs::write(src.join("cores/mgba_libretro.so"), &updated_mgba).unwrap();
        std::fs::write(
            src.join("es_systems.cfg"),
            "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>\n",
        )
        .unwrap();
    });
    let plan2 = super::super::brick_delta::plan(&dir2.join(&rel2.url), &p2, &[]);
    assert!(plan2.moves.contains(&"cores/gpsp_libretro.so".to_string()), "delta must skip unchanged gpsp core: {plan2:?}");
    install(&dir2, &p2, &rel2).unwrap();
    assert_eq!(release_of(&p2, "app"), "3");
    assert_eq!(std::fs::read(p2.join("app/cores/gpsp_libretro.so")).unwrap(), same_core);
    assert_eq!(std::fs::read(p2.join("app/cores/mgba_libretro.so")).unwrap(), updated_mgba);

    // 3. Whole `cores/` directory matches (`mgba` identical), BUT new `es_systems.cfg` lists `gpsp` which
    //    exists NEITHER in the tarball NOR in `card/app/cores/`: MUST be refused!
    let dir3 = TestDir::new("baseos-delta-missing-under-whole-dir");
    let p3 = baseos_card(&dir3);
    std::fs::create_dir_all(p3.join("app/cores")).unwrap();
    let _ = std::fs::remove_file(p3.join("app/cores/gpsp_libretro.so"));
    std::fs::write(p3.join("app/cores/mgba_libretro.so"), &second_core).unwrap();
    let rel3 = baseos_package(&dir3, "4", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let rel3 = repack(&dir3, &rel3, |src| {
        let _ = std::fs::remove_file(src.join("cores/gpsp_libretro.so"));
        std::fs::write(src.join("cores/mgba_libretro.so"), &second_core).unwrap();
        std::fs::write(
            src.join("es_systems.cfg"),
            "<systemList><system><name>gba</name><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>\n",
        )
        .unwrap();
    });
    let err3 = install(&dir3, &p3, &rel3).unwrap_err();
    assert!(err3.contains("missing the gpsp core") && err3.contains("Nothing was changed"), "{err3}");
    assert_eq!(release_of(&p3, "app"), "1");

    // 4. Running `card/app/cores/` has `gpsp`, but the new tarball omitted `gpsp_libretro.so` while still
    //    listing `<core>gpsp</core>`: MUST be refused (the running card cannot mask a core missing from the package).
    let dir4 = TestDir::new("baseos-delta-missing-from-tarball");
    let p4 = baseos_card(&dir4);
    std::fs::create_dir_all(p4.join("app/cores")).unwrap();
    std::fs::write(p4.join("app/cores/gpsp_libretro.so"), &same_core).unwrap();
    std::fs::write(p4.join("app/cores/mgba_libretro.so"), &second_core).unwrap();
    let rel4 = baseos_package(&dir4, "5", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let rel4 = repack(&dir4, &rel4, |src| {
        let _ = std::fs::remove_file(src.join("cores/gpsp_libretro.so"));
        std::fs::write(src.join("cores/mgba_libretro.so"), &second_core).unwrap();
    });
    let err4 = install(&dir4, &p4, &rel4).unwrap_err();
    assert!(err4.contains("missing the gpsp core") && err4.contains("Nothing was changed"), "{err4}");
    assert_eq!(release_of(&p4, "app"), "1");
}

#[test]
fn baseos_update_swaps_atomically_and_a_version_that_never_confirms_is_rolled_back_by_the_real_boot_script() {
    let dir = TestDir::new("baseos-ota-rollback");
    let p = baseos_card(&dir);
    let before = players_files(&p);
    // The new version's start ends without a first picture (update-pending stays): boot.sh must take version 1 back.
    let rel = baseos_package(&dir, "2", Some("BASEOS-PORT"), "#!/bin/sh\nexit 9\n");
    install(&dir, &p, &rel).unwrap();
    assert_eq!(release_of(&p, "app"), "2");
    assert_eq!(release_of(&p, "app.previous"), "1");
    assert_eq!(std::fs::read_to_string(p.join("storage/pocket-ui/update-pending")).unwrap(), "2");
    assert_eq!(players_files(&p), before, "saves, settings and games stay untouched");
    assert!(Command::new("sh").arg(p.join("start.sh")).env("BRICK_DATA", &p).status().unwrap().success());
    assert_eq!(release_of(&p, "app"), "1", "the unconfirmed version went back");
    assert!(!p.join("storage/pocket-ui/update-pending").exists());
    assert_eq!(std::fs::read_to_string(p.join("storage/pocket-ui/rolled-back")).unwrap().trim(), "2");
    let after: Vec<_> = players_files(&p).into_iter().filter(|(f, _)| !f.ends_with("rolled-back") && !f.starts_with("pocket-ui/logs/")).collect();
    assert_eq!(after, before, "games, saves and settings untouched by the way back (only the log and the rolled-back note are new)");
}

#[test]
fn baseos_update_that_confirms_itself_stays_and_survives_the_next_boot() {
    let dir = TestDir::new("baseos-ota-confirm");
    let p = baseos_card(&dir);
    // The first picture removes update-pending (update::confirm_running); then a normal end.
    let start = "#!/bin/sh\nD=$(cd \"$(dirname \"$0\")/..\" && pwd)\nrm -f \"$D/storage/pocket-ui/update-pending\"\nexit 0\n";
    let rel = baseos_package(&dir, "2", Some("BASEOS-PORT"), start);
    install(&dir, &p, &rel).unwrap();
    for _ in 0..2 {
        assert!(Command::new("sh").arg(p.join("start.sh")).env("BRICK_DATA", &p).status().unwrap().success());
        assert_eq!(release_of(&p, "app"), "2");
    }
    assert!(!p.join("storage/pocket-ui/update-pending").exists());
}

#[test]
fn baseos_refuses_dark_os_and_brick_program_folders_before_anything_moves() {
    let dir = TestDir::new("baseos-wrong-package");
    let p = baseos_card(&dir);
    for (version, marker) in [("2", Some("DARKOS-PORT")), ("3", None)] {
        let rel = baseos_package(&dir, version, marker, "#!/bin/sh\nexit 0\n");
        let error = install(&dir, &p, &rel).unwrap_err();
        assert!(error.contains("BASEOS-PORT"), "{error}");
        assert_eq!(release_of(&p, "app"), "1");
        assert!(!p.join("app.new").exists() && !p.join("storage/pocket-ui/update-pending").exists());
    }
    // A marker that says anything but 1 is refused with the BaseOS words.
    let dir2 = TestDir::new("baseos-bad-marker");
    let p2 = baseos_card(&dir2);
    let rel = baseos_package(&dir2, "4", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let src = dir2.join("app-src-4");
    std::fs::write(src.join("BASEOS-PORT"), "0\n").unwrap();
    let archive = dir2.join(&rel.url);
    assert!(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&src).arg(".").status().unwrap().success());
    let bytes = std::fs::read(&archive).unwrap();
    let rel = Release { size: bytes.len() as u64, sha256: store::sha256_hex(&bytes), ..rel };
    let error = install(&dir2, &p2, &rel).unwrap_err();
    assert!(error.contains("not pocket-ui for BaseOS"), "{error}");
    assert_eq!(release_of(&p2, "app"), "1");
}

#[test]
fn baseos_ota_stages_download_on_sd_card_instead_of_tmpfs_and_enforces_card_space() {
    let dir = TestDir::new("baseos-ota-card-staging");
    let p = baseos_card(&dir);
    let rel = baseos_package(&dir, "0.12.1-beta.5", Some("BASEOS-PORT"), "#!/bin/sh\nexit 0\n");
    let url = format!("file://{}/update.json", dir.display());

    // Too little SD card space is refused before creating /tmp staging or touching app/.
    let tight = |_: &Path| Some(rel.size * 2);
    let err = super::super::brick::install_folder_with(
        &TOOLS, &rel, &url, &p, &Cancel::new(), &|_| {}, &tight,
        &crate::untar::unpack_file_skipping, super::super::brick::Folder::Baseos,
    ).unwrap_err();
    assert!(err.contains("SD card is too full"), "{err}");
    assert!(!super::super::brick_io::download_path(&p, &rel.version).parent().unwrap().exists(),
        "BaseOS OTA must never allocate /tmp tmpfs staging");

    // Failed unpack (full card) keeps the downloaded archive in <card>/.update for resume without touching /tmp.
    let card_dl = super::super::brick_io::card_download_path(&p, &rel.version);
    let full_unpack = |_: &Path, _: &Path, _: u64, _: &dyn Fn(&str) -> bool, _: &dyn Fn(u64)| {
        Err(crate::untar::Refused::Full)
    };
    let err = super::super::brick::install_folder_with(
        &TOOLS, &rel, &url, &p, &Cancel::new(), &|_| {}, &plenty,
        &full_unpack, super::super::brick::Folder::Baseos,
    ).unwrap_err();
    assert!(err.contains("SD card is too full"), "{err}");
    assert!(card_dl.is_file(), "download must be staged on the SD card at {}", card_dl.display());
    assert!(!super::super::brick_io::download_path(&p, &rel.version).exists(), "never in /tmp");

    // Next attempt resumes/uses the SD-card download, installs cleanly, and cleans up <card>/.update.
    install(&dir, &p, &rel).unwrap();
    assert_eq!(release_of(&p, "app"), "0.12.1-beta.5");
    assert!(!card_dl.exists() && !p.join(".update").exists(), "staging folder cleaned after install");
    assert!(!super::super::brick_io::download_path(&p, &rel.version).parent().unwrap().exists(), "never touched /tmp");
}
