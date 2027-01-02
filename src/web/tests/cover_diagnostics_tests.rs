use super::*;
use crate::covers::custom;

#[test]
fn cover_empty_state_and_edit_round_trip_with_backups() {
    let r = rig("cover-change", false);
    let (cookie, csrf) = r.pair();
    let get = |path: &str| r.req("GET", path, &[("Cookie", &cookie)], b"");
    let rom = r.root.join("roms/gba/Advance Wars (USA).gba");
    let id = api::game_id(&rom);
    let game = format!("/api/game?id={id}");
    let art = format!("/api/cover?id={id}");
    let change = format!("/api/cover/change?id={id}&name=../../evil.png&system=wrong");
    let reset = format!("/api/cover/reset?id={id}");
    let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str()), ("Content-Type", "image/png")];
    let post = |path: &str, png: &[u8]| r.req("POST", path, &headers, png);

    let empty = get(&game).json();
    assert_eq!(empty["cover"], false);
    assert_eq!(empty["coverCustom"], false);
    assert_eq!(get(&art).status, 404);
    assert!(super::super::assets::COVER_DIAGNOSTICS_JS.contains("No cover yet."));

    // The stand-in App applies the requested edit to the real cover store.
    let data = r.shared.data_dir.clone();
    let edits = r.edits.clone();
    *r.shared.edits.lock().unwrap() = Some(Box::new(move |edit, tx| {
        let Edit::Cover { system, rom, png } = &edit else { panic!("unexpected edit") };
        assert_eq!(system, "gba");
        let result = custom::apply(&data, system, rom, png.as_deref()).map_err(|e| e.to_string());
        edits.lock().unwrap().push(edit);
        tx.send(result).is_ok()
    }));

    let png = |rgb: u32| api::shrink_png(&crate::image::Image { w: 4, h: 4, px: vec![rgb; 16] }).unwrap();
    let auto = png(0x0000ff);
    let first = png(0xff0000);
    let second = png(0x00ff00);
    let automatic = crate::covers::cover_path(&r.shared.data_dir, "gba", &rom);
    std::fs::create_dir_all(automatic.parent().unwrap()).unwrap();
    std::fs::write(&automatic, &auto).unwrap();
    assert_eq!(get(&art).body, auto);

    assert_eq!(r.req("POST", &change, &[("Cookie", &cookie), ("Content-Type", "image/png")], &first).status, 403);
    assert_eq!(r.req("POST", &change, &[], &first).status, 401);
    assert_eq!(post("/api/cover/change?id=../../evil.png", &first).status, 404);
    assert_eq!(r.req("POST", &change, &[headers[0], headers[1], headers[2], ("Sec-Fetch-Site", "cross-site")], &first).status, 403);
    assert_eq!(post(&change, b"not a png").status, 400);
    let mut broken = first.clone();
    broken[33] ^= 0xff;
    let mut huge = first.clone();
    huge[16..20].copy_from_slice(&(custom::MAX_SIDE + 1).to_be_bytes());
    assert_eq!(post(&change, &huge).status, 400);
    assert_eq!(post(&change, &broken).status, 400);
    let oversized = format!("POST {change} HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\nX-CSRF-Token: {csrf}\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n", r.addr, custom::MAX_BYTES + 1);
    assert_eq!(r.raw(oversized.as_bytes()).status, 413);
    r.shared.game_running.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(post(&change, &first).status, 503);
    assert_eq!(post(&reset, b"").status, 503);
    assert!(r.edits.lock().unwrap().is_empty());
    r.shared.game_running.store(false, std::sync::atomic::Ordering::Relaxed);

    let saved = post(&change, &first);
    assert_eq!(saved.status, 200);
    assert_eq!(saved.json()["coverCustom"], true);
    assert_eq!(get(&game).json()["coverCustom"], true);
    assert_eq!(get(&art).body, first);
    assert_eq!(get(&art).header("cache-control").as_deref(), Some("no-store"));
    assert_eq!(std::fs::read(&automatic).unwrap(), auto);
    assert_eq!(post(&change, &second).status, 200);
    assert_eq!(get(&art).body, second);

    let reset_answer = post(&reset, b"");
    assert_eq!(reset_answer.status, 200);
    assert_eq!(reset_answer.json()["coverCustom"], false);
    assert_eq!(get(&art).body, auto);
    let custom_path = custom::path(&r.shared.data_dir, "gba", &rom);
    assert!(!custom_path.exists());
    let backups = custom_path.parent().unwrap().join("backups");
    let mut retained: Vec<_> = std::fs::read_dir(backups).unwrap().map(|e| std::fs::read(e.unwrap().path()).unwrap()).collect();
    retained.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(retained, expected);
}

#[test]
fn the_diagnosis_zip_only_contains_version_model_and_safe_events() {
    let r = rig("diagnosis", false);
    let (cookie, _) = r.pair();
    let get = |path: &str| r.req("GET", path, &[("Cookie", &cookie)], b"");
    assert_eq!(r.req("GET", "/api/diagnostics", &[], b"").status, 401);

    let file = r.shared.data_dir.join("logs/pocket-ui.log");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, concat!(
        "[    1.234] first frame after 900ms\n",
        "wifi: connected with password=fictional-wifi-password\n",
        "Authorization: Bearer fictional-bearer-token\n",
        "web: pairing code 246810 with fictional-paired-browser\n",
        "web: a browser was paired (fictional-paired-browser)\n",
        "library: /home", "/fictional-user/secret-folder/Mario.gba\n",
        "launch: game process started fictional-unlabeled-token\n",
        "audio: the stream failed; password=fictional-audio-secret\n",
        "thread 'fictional-user' panicked at '/Users", "/fictional-user/file.rs'\n",
        "fictional-multiline-secret\n",
    )).unwrap();

    let status = get("/api/diagnostics/status").json();
    assert_eq!(status["version"], crate::update::app_version());
    assert_eq!(status["hasLog"], true);
    assert!(status.as_object().unwrap().contains_key("device"));
    let answer = get("/api/diagnostics");
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("content-disposition").as_deref(), Some("attachment; filename=\"pocket-diagnostics.zip\""));
    assert_eq!(answer.header("cache-control").as_deref(), Some("no-store"));
    let files = crate::report::unzip(&answer.body);
    assert_eq!(files.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["system.txt", "pocket-ui.log"]);
    let system = std::str::from_utf8(&files[0].1).unwrap();
    assert!(system.contains(crate::update::app_version()));
    if let Some(model) = crate::device::current().model {
        assert!(system.contains(model.name()));
    } else {
        assert!(system.contains("Not available"));
    }
    assert!(system.lines().any(|line| line.starts_with("System: ")));
    assert!(system.lines().any(|line| line.starts_with("Kernel: ")));
    assert!(system.lines().any(|line| line.starts_with("Filesystem: ")));
    let log = std::str::from_utf8(&files[1].1).unwrap();
    assert_eq!(log, "ui.first_frame\nlibrary.read\ngame.started\naudio.stream_failed\nprocess.panic\n");
    for forbidden in ["fictional-", "246810", "/home/", "/Users/", &cookie] {
        assert!(!system.contains(forbidden) && !log.contains(forbidden));
    }
}

#[test]
fn diagnostic_empty_states_include_explanations_instead_of_blank_files() {
    let root = tmp("empty-diagnosis");
    assert!(super::super::diagnostics::log_events(&root, &root.join("not-present.log")).is_empty());
    let facts = super::super::diagnostics::SystemFacts {
        version: "0.7.0",
        device: None,
        system: None,
        kernel: None,
        filesystem: None,
    };
    let entries = super::super::diagnostics::entries(&facts, &[], crate::i18n::Lang::De);
    assert_eq!(
        entries[0].1,
        "App-Version: 0.7.0\nGerätemodell: Nicht verfügbar\nSystem: Nicht verfügbar\nKernel: Nicht verfügbar\nDateisystem: Nicht verfügbar\n".as_bytes()
    );
    assert_eq!(entries[1].1, "Noch keine Logeinträge zum Teilen.\n".as_bytes());
    assert!(super::super::assets::COVER_DIAGNOSTICS_JS.contains("No shareable log entries yet."));
}

#[test]
fn diagnostics_system_kernel_and_filesystem_detection_are_privacy_safe() {
    use super::super::diagnostics::{filesystem_of, fs_type_name, kernel_at, os_info_at};

    // BaseOS release takes precedence; 3-group version stays, 4-group numbers (including IPv4) are dropped.
    let baseos = tmp("diag-baseos");
    std::fs::create_dir_all(baseos.join("etc")).unwrap();
    std::fs::write(
        baseos.join("etc/baseos-release"),
        "BASEOS_PLATFORM=h700\nBASEOS_TARGET=rg40xxv\nBASEOS_VERSION=1.7.2\nBASEOS_BUILD=v1.7.2-pocket.1\n",
    ).unwrap();
    std::fs::write(baseos.join("etc/os-release"), "OS_NAME=\"ROCKNIX\"\nOS_VERSION=\"20261001\"\n").unwrap();
    assert_eq!(os_info_at(&baseos).as_deref(), Some("BaseOS 1.7.2"));

    for four_part in ["1.7.2.1", "8.8.8.8", "192.168.1.42"] {
        std::fs::write(
            baseos.join("etc/baseos-release"),
            format!("BASEOS_PLATFORM=h700\nBASEOS_TARGET=rg40xxv\nBASEOS_VERSION={four_part}\nBASEOS_BUILD=v1.7.2-pocket.1\n"),
        ).unwrap();
        assert_eq!(os_info_at(&baseos).as_deref(), Some("BaseOS"));
    }
    std::fs::remove_file(baseos.join("etc/baseos-release")).unwrap();
    assert_eq!(os_info_at(&baseos).as_deref(), Some("ROCKNIX 20261001"));

    // Allowlisted OS names + safe version forms (X.Y, X.Y.Z, YYYYMMDD); free text, host.local, 8.8.8.8 and secrets never pass.
    let dirty = tmp("diag-dirty-os");
    std::fs::create_dir_all(dirty.join("etc")).unwrap();
    for (content, want) in [
        ("NAME=\"Ubuntu\"\nVERSION=\"24.04.4 LTS (Noble Numbat)\"\n", Some("Ubuntu 24.04.4")),
        ("NAME=\"Debian GNU/Linux\"\nVERSION=\"12 (bookworm)\"\n", Some("Debian")),
        ("NAME=\"dArkOS\"\nVERSION=\"2.0 (04242024)\"\n", Some("dArkOS 2.0")),
        ("NAME=\"PaperPlane OS\"\nVERSION=\"20261001-host.local-secret\"\n", Some("PaperPlaneOS 20261001")),
        ("NAME=\"Tina Linux\"\nVERSION=\"1.2.3-secret-token\"\n", Some("TinaLinux 1.2.3")),
        ("NAME=\"ROCKNIX host.local super-secret-canary\"\nOS_VERSION=\"8.8.8.8\"\n", Some("ROCKNIX")),
        ("NAME=\"TrimUI super-secret-canary\"\nVERSION=\"host.local\"\n", Some("TrimUI")),
        ("NAME=\"CustomHost host.local super-secret-canary\"\nVERSION=\"2026.1\"\n", None),
        (concat!("NAME=\"/home", "/fictional-user/os\"\nVERSION=\"8.8.8.8\"\n"), None),
        ("NAME=\"my-archival-host.local\"\nVERSION=\"1.2.3\"\n", None),
    ] {
        std::fs::write(dirty.join("etc/os-release"), content).unwrap();
        let got = os_info_at(&dirty);
        assert_eq!(got.as_deref(), want, "for os-release:\n{content}");
        if let Some(ref value) = got {
            for forbidden in ["host.local", "8.8.8.8", "secret", "canary", "/home", "fictional-user"] {
                assert!(!value.contains(forbidden), "{value} leaked {forbidden}");
            }
        }
    }

    // Missing os-release yields None.
    let empty = tmp("diag-empty");
    assert_eq!(os_info_at(&empty), None);

    // Kernel: only numeric head <major>.<minor>[.<patch>]; suffixes like -host.local or secrets are stripped, 8.8.8.8 rejected.
    std::fs::create_dir_all(empty.join("proc/sys/kernel")).unwrap();
    for (raw, want) in [
        ("4.9.170-sun50iw9\n", Some("4.9.170")),
        ("6.12.14-rockchip #1 SMP\n", Some("6.12.14")),
        ("6.12-host.local-super-secret\n", Some("6.12")),
        ("5.15.148+host.local-secret-canary\n", Some("5.15.148")),
        (concat!("6.12.5-fictional", "@host.local #1 SMP /home", "/fictional-user\n"), Some("6.12.5")),
        ("8.8.8.8\n", None),
        ("8.8.8.8-rockchip\n", None),
        ("192.168.1.42\n", None),
        ("host.local\n", None),
        ("super-secret-canary\n", None),
        ("/boot/vmlinuz-6.8.0\n", None),
        (concat!("6.8.0/home", "/fictional-user\n"), None),
        ("../etc/passwd\n", None),
        ("  \n", None),
    ] {
        std::fs::write(empty.join("proc/sys/kernel/osrelease"), raw).unwrap();
        let got = kernel_at(&empty);
        assert_eq!(got.as_deref(), want, "kernel parsed {raw:?} unexpectedly");
        if let Some(ref value) = got {
            for forbidden in ["host.local", "8.8.8.8", "secret", "canary", "sun50iw9", "rockchip", "/home"] {
                assert!(!value.contains(forbidden), "{value} leaked {forbidden}");
            }
        }
    }

    // Filesystem type mapping covers all named filesystems, 32-bit sign-extended magics, and fallback.
    for (magic, want) in [
        (0x0000_ef53_u64, "ext4"),
        (0x0000_4d44_u64, "vfat"),
        (0x2011_bab0_u64, "exfat"),
        (0xf2f5_2010_u64, "f2fs"),
        (0xffff_ffff_f2f5_2010_u64, "f2fs"),
        (0x9123_683e_u64, "btrfs"),
        (0xffff_ffff_9123_683e_u64, "btrfs"),
        (0x6573_5546_u64, "fuse"),
        (0x0102_1994_u64, "tmpfs"),
        (0x5346_544e_u64, "ntfs"),
        (0x7366_746e_u64, "ntfs"),
        (0x794c_7630_u64, "overlay"),
        (0x1234_5678_u64, "other"),
    ] {
        assert_eq!(fs_type_name(magic), want);
    }
    let known = ["ext4", "vfat", "exfat", "f2fs", "btrfs", "fuse", "tmpfs", "ntfs", "overlay", "other"];
    let live_fs = filesystem_of(&empty).expect("existing directory should report filesystem type");
    assert!(known.contains(&live_fs), "unexpected filesystem name {live_fs}");
    assert_eq!(filesystem_of(&empty.join("does-not-exist")), None);
}

#[test]
fn diagnostics_events_classify_real_error_lines_without_leaking_raw_text() {
    let root = tmp("diag-events");
    let log_path = root.join("logs/pocket-ui.log");
    std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();
    std::fs::write(&log_path, concat!(
        "[   10.500] fsutil: /storage/.config/pocket-ui/secret-file.json not saved: No space left on device\n",
        "[   11.000] fsutil: /storage/.config/pocket-ui/secret-file.json is damaged; kept as /storage/secret.bad\n",
        "fsutil: the SD card refused a save of pocket-ui's own files, told on the shelf\n",
        "settings: can't save settings.json: Read-only file system (secret-canary)\n",
        "library: status not saved: permission denied for secret-canary\n",
        "battery save: not on the card as written (another file there): EIO secret-canary\n",
        "exit save not confirmed (Missing): the game stays\n",
        "not saved /storage/roms/gba/SecretGame.state: ENOSPC\n",
        "web: upload in pieces refused at the end (413)\n",
        "web: upload in pieces stopped at 4096 of 8192 bytes (507)\n",
        "web: upload in pieces cancelled\n",
        "phone upload: refused (403)\n",
        "web: saves can't be restored here: /storage/secret-canary is read-only\n",
        "web: can't listen on wlan0: address in use 192.168.1.42\n",
        "update: source 1/2 failed: https://secret-canary.example/release.tar\n",
        "update: system 1.8.0 refused: secret-canary\n",
        "update: no frame within 15s, exiting so that the previous version comes back\n",
        "update hint: curl failed for https://secret-canary.example\n",
        "sync: can't save sync.json: secret-canary\n",
        "sync: could not resume folders after restore: secret-canary\n",
        "library sync: not saved: /storage/secret-canary\n",
        "pocket-sync: record not written: secret-canary\n",
        "launch: no process: /storage/roms/gba/SecretGame.gba\n",
        "sleep: not suspended, the screen bridge didn't confirm that it stopped drawing; secret-canary\n",
        "wifi: connection failed: HomeSecretSSID\n",
        "unrelated line with secret-canary and /home", "/fictional-user\n",
    )).unwrap();

    let got = super::super::diagnostics::log_events(&root, &root.join("missing.log"));
    assert_eq!(got, vec![
        "storage.write_failed",
        "storage.file_damaged",
        "storage.write_failed",
        "storage.write_failed",
        "storage.write_failed",
        "save.battery_failed",
        "save.exit_unconfirmed",
        "save.state_failed",
        "upload.refused",
        "upload.failed",
        "upload.cancelled",
        "upload.refused",
        "web.restore_failed",
        "web.listen_failed",
        "update.source_failed",
        "update.system_refused",
        "update.rollback",
        "update.check_failed",
        "sync.save_failed",
        "sync.resume_failed",
        "sync.library_save_failed",
        "sync.write_failed",
        "game.launch_failed",
        "sleep.suspend_failed",
        "wifi.connect_failed",
    ]);
    let joined = got.join("\n");
    for forbidden in ["secret", "SecretGame", "/storage", "/home", "192.168.1.42", "HomeSecretSSID", "wlan0"] {
        assert!(!joined.contains(forbidden), "event list leaked {forbidden}");
    }
}

#[test]
fn covers_are_per_game_and_refuse_links_out_of_the_cover_folder() {
    use std::os::unix::fs::symlink;
    let root = tmp("cover-links");
    let data = root.join("data");
    let outside = root.join("outside");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let a = Path::new("/roms/gba/a/Game.gba");
    let b = Path::new("/roms/gba/b/Game.gba");
    let cover = api::shrink_png(&crate::image::Image { w: 4, h: 4, px: vec![0xff00; 16] }).unwrap();
    symlink(&outside, data.join("covers")).unwrap();
    assert!(custom::apply(&data, "gba", a, Some(&cover)).is_err());
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    std::fs::remove_file(data.join("covers")).unwrap();

    custom::apply(&data, "gba", a, Some(&cover)).unwrap();
    assert_ne!(custom::path(&data, "gba", a), custom::path(&data, "gba", b));
    assert!(custom::existing(&data, "gba", b).is_none());
    let other = custom::path(&data, "gba", b);
    symlink(&outside, &other).unwrap();
    assert!(custom::apply(&data, "gba", b, Some(&cover)).is_err());
    assert!(custom::existing(&data, "gba", b).is_none());
    let first = custom::path(&data, "gba", a);
    symlink(&outside, first.parent().unwrap().join("backups")).unwrap();
    assert!(custom::apply(&data, "gba", a, None).is_err(), "the original must stay if the backup cannot be made");
    assert_eq!(std::fs::read(first).unwrap(), cover);
    assert!(std::fs::read_dir(outside).unwrap().next().is_none());
}
