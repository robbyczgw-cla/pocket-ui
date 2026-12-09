//! Upgrade the previous public layout, then start the selected installed program twice.
//! Real installer/download/hash/unpack/link path; version-reporting shims delegate painting to
//! this tree's pocket-ui. Layouts come from checksummed public 0.2.5/0.3.0 card artifacts.
//! ARM payloads are represented by marker files; this does not execute the archived ARM code.
#![cfg(target_os = "linux")]
#[path = "common/executable.rs"]
mod fixture_executable;

use std::{fs, os::unix::fs::{symlink, PermissionsExt}, path::Path, process::{Child, Command}, time::Duration};
use pocket_ui::update::{self, Cancel, Release};
include!("common/root.rs");

struct Stub(Child);
impl Drop for Stub {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}
fn program(path: &Path, version: &str, ui: bool) {
    let real = env!("CARGO_BIN_EXE_pocket-ui").replace('\'', "'\\''");
    let name = if ui { "pocket-ui" } else { "pocket-core" };
    let rest = if ui { format!("exec '{real}' \"$@\"\n") } else { "exit 0\n".into() };
    fixture_executable::publish(path, format!("#!/bin/sh\n[ \"$1\" = --version ] && echo '{name} {version}' && exit 0\n{rest}")).unwrap();
}

#[test]
fn ota_from_public_layouts_keeps_settings_progress_and_games_across_two_starts() {
    let layouts: serde_json::Value = serde_json::from_str(include_str!("fixtures/updates/public-layouts.json")).unwrap();
    for layout in layouts.as_array().unwrap() {
        let previous = layout["version"].as_str().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pocket-ui");
        let old = root.join("releases").join(previous);
        let data = root.join("data");
        let games = tmp.path().join("roms/gb");
        for dir in [&old, &data, &games, &root.join("states/gb"), &tmp.path().join("saves/gb")] {
            fs::create_dir_all(dir).unwrap();
        }
        // Replay the actual paths, modes and links from the published seed, retaining no large binaries.
        for entry in layout["entries"].as_array().unwrap() {
            let path = root.join(entry["path"].as_str().unwrap());
            match entry["kind"].as_str().unwrap() {
                "directory" => fs::create_dir_all(path).unwrap(),
                "link" => symlink(entry["target"].as_str().unwrap(), path).unwrap(),
                "file" => {
                    fs::write(&path, b"previous release asset").unwrap();
                    fs::set_permissions(path, fs::Permissions::from_mode(entry["mode"].as_u64().unwrap() as u32)).unwrap();
                }
                _ => panic!("unknown public artifact entry"),
            }
        }
        // A card whose old release has already shown a frame has this additional health link.
        symlink(format!("releases/{previous}"), root.join("known-good")).unwrap();
        for (name, ui) in [("pocket-ui", true), ("pocket-core", false)] { program(&old.join(name), previous, ui); }
        let protected = [
            (old.join("cores/gpsp_libretro.so"), b"previous release asset".to_vec()),
            (data.join("settings.json"), format!(r#"{{"onboarded":true,"seen_version":"{previous}","language":"de","theme":"minimal","appearance":"light","text_size":"large"}}"#).into_bytes()),
            (root.join("states/gb/Clock Demo.pstate.auto"), b"continue from last night".to_vec()),
            (root.join("states/gb/Clock Demo.pstate3"), b"slot four".to_vec()),
            (tmp.path().join("saves/gb/Clock Demo.srm"), b"battery progress".to_vec()),
            (tmp.path().join("saves/gb/Clock Demo.rtc"), b"cartridge clock".to_vec()),
            (games.join("Clock Demo.gb"), vec![0; 32768]),
        ];
        for (path, bytes) in &protected { fs::write(path, bytes).unwrap(); }
        let cfg = tmp.path().join("es_systems.cfg");
        fs::write(&cfg, format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", games.display())).unwrap();
        let src = tmp.path().join("offered"); fs::create_dir(&src).unwrap();
        for (name, ui) in [("pocket-ui", true), ("pocket-core", false)] { program(&src.join(name), "0.3.1", ui); }
        let tar = tmp.path().join("app.tar.gz");
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).args(["pocket-ui", "pocket-core"]).status().unwrap().success());
        let bytes = fs::read(&tar).unwrap();
        let rel = Release { version: "0.3.1".into(), url: "app.tar.gz".into(), preferred_sources: Vec::new(), mirrors: vec![],
            sha256: pocket_ui::store::sha256_hex(&bytes), size: bytes.len() as u64, notes: String::new() };
        update::install_app(&rel, &format!("file://{}/update.json", tmp.path().display()), &root, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(fs::read_link(root.join("previous")).unwrap(), Path::new(&format!("releases/{previous}")));
        assert_eq!(fs::read_link(root.join("current")).unwrap(), Path::new("releases/0.3.1"));
        let socket = tmp.path().join("wl");
        let _stub = Stub(Command::new("python3").arg("-I").arg(format!("{ROOT}/scripts/wayland-stub.py")).arg(&socket).spawn().unwrap());
        test_clock::wait_for(|| socket.exists(), Duration::from_secs(2), "Wayland ready");
        for n in 0..2 {
            let record = tmp.path().join("painted.tsv");
            let out = Command::new(root.join("pocket-ui"))
                .args(["--snapshot", "shelf:gb:split"]).arg(tmp.path().join(format!("restart-{n}.png")))
                .env("WAYLAND_DISPLAY", &socket).env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "de")
                .env("POCKETUI_ES_SYSTEMS", &cfg).env("POCKETUI_DATA", &data).env("POCKETUI_STATES", root.join("states"))
                .env("POCKETUI_I18N_MISSES", &record).output().unwrap();
            assert!(out.status.success(), "installed app restart {n}: {}", String::from_utf8_lossy(&out.stderr));
            assert!(fs::read_to_string(&record).unwrap().contains("Game Boy"), "the game library is still visible");
            for (path, bytes) in &protected { assert_eq!(&fs::read(path).unwrap(), bytes, "restart {n}: {} changed", path.display()); }
            assert_eq!(fs::read_link(root.join("current")).unwrap(), Path::new("releases/0.3.1"));
        }
    }
}

/// A program and everything it started (its own session: the launcher's `timeout` helpers make process groups of their
/// own in it): ended with the test, also when an assertion fails.
struct Group(Child);
impl Drop for Group {
    fn drop(&mut self) {
        let session = self.0.id() as i32;
        for _ in 0..3 {
            for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
                let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
                // /proc/<pid>/stat: "pid (comm) state ppid pgrp session ...", comm may hold spaces: count after the ')'.
                let stat = fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
                let sid = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(3)?.parse::<i32>().ok());
                if sid == Some(session) {
                    unsafe { libc::kill(pid, libc::SIGKILL); }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `cmd` in a process group of its own.
fn group(cmd: &mut Command) -> Group {
    use std::os::unix::process::CommandExt;
    unsafe { cmd.pre_exec(|| if libc::setsid() >= 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }); }
    Group(cmd.spawn().unwrap())
}

/// The words of the frame the running pocket-ui shows (its `--test-driver` folder `driver`) once they contain `words`;
/// `context` says what else happened when they never come.
fn shows(driver: &Path, words: &str, context: &dyn Fn() -> String) -> String {
    let fifo = std::ffi::CString::new(driver.join("ui.in").to_str().unwrap()).unwrap();
    let mut seen = String::new();
    let deadline = std::time::Instant::now() + test_clock::timeout(Duration::from_secs(60));
    while std::time::Instant::now() < deadline {
        // Nonblocking: no reader yet (the program is still starting, or crashed) is no hang.
        let fd = unsafe { libc::open(fifo.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd >= 0 {
            unsafe {
                libc::write(fd, b"frame\n".as_ptr().cast(), 6);
                libc::close(fd);
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        seen = fs::read_to_string(driver.join("frame.txt")).unwrap_or_default();
        if seen.contains(words) {
            return seen;
        }
    }
    panic!("{words:?} never shown; last frame:\n{seen}\n{}", context());
}

/// The player's things on a card, with what they hold: none may change when an update fails and is taken back.
fn players_things(card: &Path, data: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let things = vec![
        (data.join("settings.json"), br#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#.to_vec()),
        (card.join("states/gb/Clock Demo.pstate.auto"), b"continue from last night".to_vec()),
        (card.join("saves/gb/Clock Demo.srm"), b"battery progress".to_vec()),
        (card.join("roms/gb/Clock Demo.gb"), vec![1; 32768]),
    ];
    for (path, bytes) in &things {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let cfg = card.join("es_systems.cfg");
    fs::write(&cfg, format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", card.join("roms/gb").display())).unwrap();
    things
}

/// What a pocket-ui needs to show a card headless in a journey (`--test-driver`): the mock helpers, the card's library.
fn shelf_env(cmd: &mut Command, card: &Path, data: &Path) {
    // pocket-core's restore at the start: a stand-in that does nothing, never a program of the machine running the test.
    let host = card.join("pocket-core-stand-in");
    fixture_executable::publish(&host, "#!/bin/sh\nexit 0\n").unwrap();
    // What the machine running the test may have set for its own launcher or Brick card stays out.
    cmd.env_remove("POCKETUI_AS_ESSWAY").env_remove("BRICK_DATA").env("POCKETUI_HOST_BIN", host);
    cmd.env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "en").env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_DATA", data).env("POCKETUI_ES_SYSTEMS", card.join("es_systems.cfg")).env("POCKETUI_STATES", card.join("states"))
        .env("POCKETUI_SUSPEND_CMD", "false").env("POCKETUI_POWEROFF_CMD", "true").env("POCKETUI_NO_AUTOSUSPEND", "1")
        .env("POCKETUI_NO_HISTORY", "1").env_remove("SWAYSOCK");
}

/// The release a broken update offers: its programs say their version (the installer's check passes), but pocket-ui
/// crashes before its first picture, as one missing a library or reading a setting it can't handle would (it ends with
/// 139, as the launcher sees a segmentation fault, without leaving a core dump on the test machine).
fn broken_release(dir: &Path, version: &str) {
    fs::create_dir_all(dir).unwrap();
    fixture_executable::publish(&dir.join("pocket-ui"), format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'pocket-ui {version}' && exit 0\necho \"broken {version} ran\" >> \"$0.ran\"\nexit 139\n")).unwrap();
    fixture_executable::publish(&dir.join("pocket-core"), format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 'pocket-core {version}'\nexit 0\n")).unwrap();
}

/// A broken update on a ROCKNIX card: the real installer puts 0.9.1 in place (`update-pending`), the real launcher
/// (deploy/run-pocket-ui.sh) starts it, it crashes before its first picture, and the launcher takes the previous version
/// back: that version's real pocket-ui shows the player's shelf, says the update didn't start, and the player's settings,
/// saves and games are as they were. Without `update-pending` (the new version had confirmed itself, then crashed every
/// start) the launcher gets there through its restarts and the known good version.
#[test]
fn a_broken_update_goes_back_to_the_version_that_worked_and_its_shelf_comes_up() {
    for pending in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let card = tmp.path();
        let root = card.join("pocket-ui");
        let data = card.join("data");
        let driver = card.join("driver");
        for dir in [&root, &data, &driver, &card.join("bin")] { fs::create_dir_all(dir).unwrap(); }
        let things = players_things(card, &data);
        let socket = card.join("wl");
        let _stub = Stub(Command::new("python3").arg("-I").arg(format!("{ROOT}/scripts/wayland-stub.py")).arg(&socket).spawn().unwrap());
        test_clock::wait_for(|| socket.exists(), Duration::from_secs(2), "Wayland ready");
        // 0.9.0, the version that worked: this tree's pocket-ui, started as the launcher starts it (no arguments), on the
        // journey's display and command folder (the launcher sets the device's own).
        let old = root.join("releases/0.9.0");
        fs::create_dir_all(&old).unwrap();
        let real = env!("CARGO_BIN_EXE_pocket-ui").replace('\'', "'\\''");
        fixture_executable::publish(&old.join("pocket-ui"), format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 'pocket-ui 0.9.0' && exit 0\n[ \"$1\" = --restore-second-screen ] && exit 0\n\
             echo \"0.9.0 ran $*\" >> \"$0.ran\"\nWAYLAND_DISPLAY='{}' exec '{real}' --test-driver '{}' \"$@\"\n", socket.display(), driver.display())).unwrap();
        fixture_executable::publish(&old.join("pocket-core"), "#!/bin/sh\n[ \"$1\" = --version ] && echo 'pocket-core 0.9.0'\nexit 0\n").unwrap();
        symlink("releases/0.9.0", root.join("current")).unwrap();
        symlink("releases/0.9.0", root.join("known-good")).unwrap();
        symlink("current/pocket-ui", root.join("pocket-ui")).unwrap();
        symlink("current/pocket-core", root.join("pocket-core")).unwrap();
        // The update, through the real installer.
        let src = card.join("offered");
        broken_release(&src, "0.9.1");
        let tar = card.join("app.tar.gz");
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).args(["pocket-ui", "pocket-core"]).status().unwrap().success());
        let bytes = fs::read(&tar).unwrap();
        let rel = Release { version: "0.9.1".into(), url: "app.tar.gz".into(), preferred_sources: Vec::new(), mirrors: vec![],
            sha256: pocket_ui::store::sha256_hex(&bytes), size: bytes.len() as u64, notes: String::new() };
        update::install_app(&rel, &format!("file://{}/update.json", card.display()), &root, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(fs::read_link(root.join("current")).unwrap(), Path::new("releases/0.9.1"));
        assert_eq!(fs::read_to_string(root.join("update-pending")).unwrap().trim(), "0.9.1");
        if !pending {
            fs::remove_file(root.join("update-pending")).unwrap();
        }
        // The device's helpers the launcher calls (systemd, sway, the CPU governor): they only note the call.
        let calls = card.join("calls");
        for name in ["systemctl", "swaymsg", "quantum"] {
            fixture_executable::publish(&card.join("bin").join(name), format!("#!/bin/sh\necho \"{name} $*\" >> '{}'\n[ \"$1\" != is-active ]\n", calls.display())).unwrap();
        }
        let log = card.join("launcher.log");
        let mut launcher = Command::new("sh");
        launcher.arg(format!("{ROOT}/deploy/run-pocket-ui.sh")).current_dir(card)
            .env("PATH", format!("{}:{}", card.join("bin").display(), std::env::var("PATH").unwrap_or_default()))
            .env("POCKETUI_ROOT", &root).env("POCKETUI_LOG", &log).env("POCKETUI_RESTART_DELAY", "0").env("POCKETUI_RESTARTS", "1")
            .env("POCKETUI_FRAME_FILE", card.join("frame")).env("POCKETUI_UI_PID_FILE", card.join("ui.pid"))
            .env("POCKETUI_DARK_FILE", card.join("dark")).env("POCKETUI_GAME_FILE", card.join("game")).env("POCKETUI_QUANTUM", card.join("bin/quantum"))
            .env("POCKETUI_ROCKNIX_PROFILE", card.join("none")).env("POCKETUI_ROCKNIX_FUNCTIONS", card.join("none"))
            .env("POCKETUI_ES_SETTINGS", card.join("none")).env("POCKETUI_SYSTEM_CFG", card.join("system.cfg"))
            .env("POCKETUI_TZ_CACHE", card.join("cache")).env("POCKETUI_LOCALE_DIR", card.join("locale"))
            .env("POCKETUI_FAN_ROOT", card.join("fan")).env("POCKETUI_FAN_NOTE", card.join("fan.restore")).env("POCKETUI_FAN_BEAT", card.join("fan.beat"))
            .env("POCKETUI_BACKLIGHT", card.join("backlight")).env("POCKETUI_SECOND_RESTORE_FILE", card.join("second.restore"))
            .env("POCKETUI_VISIBLE_TEXT", driver.join("frame.txt"))
            // The black screen guard waits for a picture of the device's own display; the journey reads the frames itself.
            .env("POCKETUI_FIRST_FRAME_SECS", "3600").env("POCKETUI_ES_ONLY_FILE", card.join("es-only"))
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        shelf_env(&mut launcher, card, &data);
        let _running = group(&mut launcher);
        let what_happened = || format!("launcher log:\n{}\ncalls:\n{}", fs::read_to_string(&log).unwrap_or_default(), fs::read_to_string(&calls).unwrap_or_default());
        let case = if pending { "with update-pending" } else { "after its restarts" };
        // The shelf of the version that worked comes up and says why it is back.
        shows(&driver, "Game Boy", &what_happened);
        shows(&driver, "Version 0.9.1 didn't start properly", &what_happened);
        assert!(!root.join("rolled-back").exists(), "{case}: said once, the note is taken");
        assert_eq!(fs::read_link(root.join("current")).unwrap(), Path::new("releases/0.9.0"), "{case}");
        // Both programs note their runs beside the launcher's link (`./pocket-ui`).
        // With update-pending one failed start is enough; without it the launcher restarts it once (POCKETUI_RESTARTS=1)
        // before the known good version.
        let ran = fs::read_to_string(root.join("pocket-ui.ran")).unwrap_or_default();
        let failed = ran.matches("broken 0.9.1 ran").count();
        assert!(failed == if pending { 1 } else { 2 } && ran.trim_end().ends_with("0.9.0 ran"), "{case}: the update's starts, then the old version: {ran}");
        assert!(!root.join("update-pending").exists(), "{case}: nothing left to take back at the next start");
        for (path, bytes) in &things {
            assert_eq!(&fs::read(path).unwrap(), bytes, "{case}: {} changed", path.display());
        }
    }
}

/// The same on the Brick's own card: the card as the Brick's installer leaves it (`update::install_brick`, a Brick build's;
/// its steps have their tests in src/update.rs): 0.9.1 as `app/`, 0.9.0 kept as `app.previous/`, `update-pending`. The
/// card's real start script (deploy/brick/boot.sh) starts 0.9.1, it crashes before its first picture, and the start script
/// puts 0.9.0 back and starts it: its pocket-ui shows the player's shelf, `rolled-back` names 0.9.1 for it to say, and the
/// player's things are as they were. (The program folder's own start script, with the Brick's screen, pad and power, has
/// its tests in scripts/test-brick-card.sh; here each release's is the plain one that runs its pocket-ui.)
#[test]
fn a_broken_update_on_the_brick_s_card_goes_back_and_its_shelf_comes_up() {
    let tmp = tempfile::tempdir().unwrap();
    let card = tmp.path();
    let pocket = card.join("pocket-ui");
    let data = pocket.join("storage/.config/pocket-ui");
    let driver = card.join("driver");
    for dir in [&data, &driver, &pocket.join("storage/pocket-ui")] { fs::create_dir_all(dir).unwrap(); }
    let things = players_things(card, &data);
    let socket = card.join("wl");
    let _stub = Stub(Command::new("python3").arg("-I").arg(format!("{ROOT}/scripts/wayland-stub.py")).arg(&socket).spawn().unwrap());
    test_clock::wait_for(|| socket.exists(), Duration::from_secs(2), "Wayland ready");
    // 0.9.0, the version that worked: its start script runs this tree's pocket-ui on the journey's display.
    let real = env!("CARGO_BIN_EXE_pocket-ui").replace('\'', "'\\''");
    let app = pocket.join("app.previous");
    fs::create_dir_all(app.join("bin")).unwrap();
    fs::create_dir_all(app.join("msg")).unwrap();
    fs::write(app.join("RELEASE"), "0.9.0\n").unwrap();
    fs::write(app.join("msg/starting.png"), b"png").unwrap();
    fixture_executable::publish(&app.join("start.sh"), format!(
        "#!/bin/sh\necho \"0.9.0 ran\" >> '{}'\nWAYLAND_DISPLAY='{}' exec '{real}' --test-driver '{}'\n", card.join("ran").display(), socket.display(), driver.display())).unwrap();
    for (bin, body) in [("pocket-ui", "echo pocket-ui 0.9.0"), ("pocket-core", "echo pocket-core 0.9.0"), ("pocket-fb", "exit 0"), ("brick-hw", "exit 0")] {
        fixture_executable::publish(&app.join("bin").join(bin), format!("#!/bin/sh\n{body}\n")).unwrap();
    }
    fs::write(pocket.join("start.sh"), fs::read(format!("{ROOT}/deploy/brick/boot.sh")).unwrap()).unwrap();
    // The update: 0.9.1, whose pocket-ui says its version and crashes before its first picture.
    let src = pocket.join("app");
    for d in ["bin", "msg"] { fs::create_dir_all(src.join(d)).unwrap(); }
    broken_release(&src.join("bin"), "0.9.1");
    for bin in ["pocket-fb", "brick-hw"] { fixture_executable::publish(&src.join("bin").join(bin), "#!/bin/sh\nexit 0\n").unwrap(); }
    fixture_executable::publish(&src.join("start.sh"), format!("#!/bin/sh\necho \"0.9.1 ran\" >> '{}'\n\"$(dirname \"$0\")/bin/pocket-ui\"\n", card.join("ran").display())).unwrap();
    fs::write(src.join("RELEASE"), "0.9.1\n").unwrap();
    fs::write(src.join("msg/starting.png"), b"png").unwrap();
    fs::write(src.join(".ready"), b"").unwrap();
    fs::write(pocket.join("storage/pocket-ui/update-pending"), "0.9.1").unwrap();
    // The next start, as the Brick's entry runs it.
    let mut boot = Command::new("sh");
    boot.arg(pocket.join("start.sh")).arg("direct").current_dir(card).env_remove("POCKETUI_ROOT")
        .env("POCKETUI_VISIBLE_TEXT", driver.join("frame.txt")).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    shelf_env(&mut boot, card, &data);
    let _running = group(&mut boot);
    let what_happened = || format!("boot.log:\n{}\nran:\n{}", fs::read_to_string(pocket.join("logs/boot.log")).unwrap_or_default(), fs::read_to_string(card.join("ran")).unwrap_or_default());
    shows(&driver, "Game Boy", &what_happened);
    assert_eq!(fs::read_to_string(pocket.join("app/RELEASE")).unwrap().trim(), "0.9.0", "{}", what_happened());
    let ran = fs::read_to_string(card.join("ran")).unwrap();
    assert!(ran.starts_with("0.9.1 ran\n0.9.0 ran"), "the update started, then the version that worked: {ran}");
    assert_eq!(fs::read_to_string(pocket.join("storage/pocket-ui/rolled-back")).unwrap_or_default().trim(), "0.9.1", "{}", what_happened());
    assert!(!pocket.join("storage/pocket-ui/update-pending").exists(), "nothing left to take back at the next start");
    for (path, bytes) in &things {
        assert_eq!(&fs::read(path).unwrap(), bytes, "{} changed", path.display());
    }
}
