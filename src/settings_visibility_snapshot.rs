//! Snapshot the ordered Settings categories and rows through the same functions
//! the player navigates. Each device gets its own process because hardware and
//! platform detection cache their first answers.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::process::Command;

#[cfg(not(feature = "brick"))]
use pocket_ui::device;

use super::{advanced_rows, row_name, rows, shown_groups, SETTINGS_GROUPS};

const CHILD: &str = "POCKETUI_TEST_SETTINGS_VISIBILITY_CHILD";
const NO_MOTOR: &str = "POCKETUI_TEST_SETTINGS_NO_MOTOR";
const PREFIX: &str = "settings-visibility: ";
const TEST: &str = "app_settings_groups::visibility_snapshot::settings_visibility_by_profile";

#[test]
fn settings_visibility_by_profile() {
    if std::env::var_os(CHILD).is_some() {
        #[cfg(feature = "brick")]
        if std::env::var_os("SWAYSOCK").is_some() {
            start_gpu_fixture();
        }
        if std::env::var_os(NO_MOTOR).is_some() {
            let start = std::time::Instant::now();
            pocket_ui::rumble::look_for_motor();
            while pocket_ui::rumble::motor_found().is_none() && start.elapsed().as_secs() < 2 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(pocket_ui::rumble::motor_found(), Some(false));
        }
        let mut actual: Vec<_> = shown_groups().into_iter().map(|group| {
            let category = SETTINGS_GROUPS[group].0.trim_end_matches('\u{200b}');
            let names: Vec<_> = rows(group).into_iter().map(row_name).collect();
            format!("{category} | {}", names.join(" | "))
        }).collect();
        let adv: Vec<_> = advanced_rows().into_iter().map(row_name).collect();
        if !adv.is_empty() {
            actual.push(format!("System › Advanced | {}", adv.join(" | ")));
        }
        for line in actual {
            println!("{PREFIX}{line}");
        }
        return;
    }

    let sandbox = tempfile::tempdir().unwrap();
    let mut layouts: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
    for (board, mode) in profiles() {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([TEST, "--exact", "--nocapture"])
            .env(CHILD, "1")
            .env("POCKETUI_DEVICE", board)
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_NET_CLASS", sandbox.path())
            .env_remove("POCKETUI_ANDROID_PROFILE")
            .env_remove("POCKETUI_BRICK_STANDALONE")
            .env_remove("POCKETUI_HOST")
            .env_remove(NO_MOTOR)
            .env_remove("SWAYSOCK")
            .env_remove("POCKETUI_SWAY_IPC")
            .envs(match mode {
                "android" => Some(("POCKETUI_ANDROID_PROFILE", "1")),
                "card" | "card-gpu" => Some(("POCKETUI_BRICK_STANDALONE", "1")),
                "darkos" | "darkos-no-motor" => Some(("POCKETUI_HOST", "darkos")),
                _ => None,
            });
        if mode.ends_with("-gpu") {
            child.env("SWAYSOCK", sandbox.path().join(format!("{mode}-{board}")));
        }
        if mode == "darkos-no-motor" {
            child.env(NO_MOTOR, "1").env("POCKET_RUMBLE_DEVICE", sandbox.path().join("no-motor"));
        }
        let output = child.output().unwrap();
        let profile = format!("{mode}/{board}");
        assert!(output.status.success(), "{profile}: {}", String::from_utf8_lossy(&output.stderr));
        let stdout = String::from_utf8(output.stdout).unwrap();
        let layout: Vec<_> = stdout.lines().filter_map(|line| line.strip_prefix(PREFIX).map(str::to_owned)).collect();
        assert!(!layout.is_empty(), "{profile}: {stdout}");
        layouts.entry(layout).or_default().push(profile);
    }

    let mut snapshot = String::new();
    for (layout, mut profiles) in layouts {
        profiles.sort_unstable();
        writeln!(snapshot, "[{}]", profiles.join(", ")).unwrap();
        for row in layout {
            writeln!(snapshot, "{row}").unwrap();
        }
        snapshot.push('\n');
    }

    snapshot.pop(); // No blank line after the last profile.
    #[cfg(not(feature = "brick"))]
    let expected = include_str!("../tests/fixtures/settings-visibility.txt");
    #[cfg(feature = "brick")]
    let expected = include_str!("../tests/fixtures/settings-visibility-brick.txt");
    if snapshot != expected {
        println!("--- actual Settings visibility ---\n{snapshot}--- end Settings visibility ---");
        panic!("Settings rows changed. Review the affected profiles and update the fixture for intentional changes.");
    }
}

#[cfg(not(feature = "brick"))]
fn profiles() -> Vec<(&'static str, &'static str)> {
    let mut profiles = vec![("unknown", "linux")];
    for board in [
        "mini", "miniv2", "rp5", "rp-classic", "flip2", "rp6", "nova", "odin2",
        "odin2mini", "odin2portal", "rgdsplus", "rgrotate", "rg556",
    ] {
        assert!(device::from_override(board).model.is_some(), "unknown board {board}");
        profiles.extend([(board, "linux"), (board, "android")]);
    }
    profiles.extend([("rp5-visionox", "linux"), ("flip2-visionox", "linux"), ("unknown", "android")]);
    for board in device::H700_BOARDS.iter().chain(device::RK3566_BOARDS).chain(device::RK3326_BOARDS) {
        profiles.push((board.key, "linux"));
    }
    profiles
}

#[cfg(feature = "brick")]
fn profiles() -> Vec<(&'static str, &'static str)> {
    let mut profiles = Vec::new();
    for board in pocket_ui::brick_profile::Board::ALL {
        for mode in ["card", "card-gpu", "nextui", "nextui-gpu"] {
            profiles.push((board.key(), mode));
        }
    }
    for board in pocket_ui::darkos::BOARDS.iter().filter(|board| !pocket_ui::darkos::not_yet(board)) {
        profiles.extend([(board.key, "darkos"), (board.key, "darkos-no-motor")]);
    }
    profiles
}


#[cfg(feature = "brick")]
fn start_gpu_fixture() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    let path = pocket_ui::control::ipc::socket().unwrap();
    let listener = UnixListener::bind(path).unwrap();
    let worker = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut request = [0; 14 + b"pocket_shaders".len()];
        socket.read_exact(&mut request).unwrap();
        assert_eq!(&request[14..], b"pocket_shaders");
        let answer = br#"[{"success":true}]"#;
        socket.write_all(pocket_ui::control::ipc::MAGIC).unwrap();
        socket.write_all(&(answer.len() as u32).to_ne_bytes()).unwrap();
        socket.write_all(&0u32.to_ne_bytes()).unwrap();
        socket.write_all(answer).unwrap();
    });
    assert!(pocket_ui::brick_picture::shaders_available(), "the bridge should report GPU support");
    worker.join().unwrap();
}
