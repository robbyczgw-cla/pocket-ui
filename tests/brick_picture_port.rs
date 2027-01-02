//! A native port takes the GPU from the bridge until it ends. A game that asks for shaders in between hears "not now" and gets them
//! after the port, from the real `pocket-fb` on Mesa's software GPU. Only one test asks through `SWAYSOCK`, which is the process's.
#![cfg(feature = "brick")]

use pocket_ui::brick_picture::{send, shaders_answer, Answer, Request, ASK_AGAIN};
use pocket_ui::control::ipc;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(5);

struct Bridge(Child);

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The bridge on a software GPU with its files in `dir`; None where there is no such GPU.
fn bridge(dir: &Path) -> Option<Bridge> {
    let path = |name: &str| dir.join(name);
    std::fs::write(path("fb"), vec![0u8; 64 * 48 * 4]).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .arg("--wayland").arg(path("w")).arg("--ipc").arg(path("i")).arg("--fb").arg(path("fb"))
        .args(["--mode", "64x48x32", "--gl", "--gl-window", "pbuffer"])
        .env("EGL_PLATFORM", "surfaceless")
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .stderr(std::fs::File::create(path("log")).unwrap())
        .spawn()
        .unwrap();
    let bridge = Bridge(child);
    let start = Instant::now();
    while !path("i").exists() {
        assert!(start.elapsed() < Duration::from_secs(10), "no bridge: {}", std::fs::read_to_string(path("log")).unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
    if std::fs::read_to_string(path("log")).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return None;
    }
    Some(bridge)
}

fn phosphor(dir: &Path) -> Request {
    Request {
        system: "gb".into(),
        aspect: 1.1,
        turns: 0,
        frames_dirs: vec![dir.join("frames")],
        values: [("effect".to_string(), "phosphor".to_string())].into(),
    }
}

#[test]
fn shaders_asked_for_during_a_native_port_come_when_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let Some(_bridge) = bridge(dir.path()) else { return };
    std::env::set_var("SWAYSOCK", path("i"));
    let command = |line: &str| ipc::all_succeeded(&ipc::request_at(&path("i"), ipc::RUN_COMMAND, line, WAIT).unwrap());
    let request = phosphor(dir.path());

    let port = std::process::id();
    assert!(command(&format!("pocket_port begin {port}")));
    assert_eq!(shaders_answer(), None, "no word about the GPU while the port has it");
    assert_eq!(send(&request, WAIT), Answer::Late, "nor about the settings");
    std::thread::sleep(ASK_AGAIN);
    assert_eq!(shaders_answer(), None, "asked again, the port still runs");

    assert!(command(&format!("pocket_port end {port}")));
    assert_eq!(send(&request, WAIT), Answer::Yes, "the settings are taken: {}", std::fs::read_to_string(path("log")).unwrap());
    std::thread::sleep(ASK_AGAIN);
    assert_eq!(shaders_answer(), Some(true), "and the shaders are there");
}

/// Asleep, one port ends and the next begins: settings sent after that are not taken for the wake, where the second port has the GPU.
#[test]
fn settings_sent_asleep_between_two_ports_are_refused_until_the_second_ends() {
    let dir = tempfile::tempdir().unwrap();
    let Some(_bridge) = bridge(dir.path()) else { return };
    let said = |line: &str| -> serde_json::Value {
        let answer = ipc::request_at(&dir.path().join("i"), ipc::RUN_COMMAND, line, WAIT).unwrap();
        serde_json::from_slice(answer.as_ref()).unwrap()
    };
    let yes = serde_json::json!([{"success": true}]);
    let not_now = serde_json::json!([{"success": false, "error": "Not now."}]);
    let settings = phosphor(dir.path()).command();
    let mut second = Command::new("sleep").arg("60").spawn().unwrap();
    let (a, b) = (std::process::id(), second.id());

    for line in [format!("pocket_port begin {a}"), "pocket_quiet on".into(), format!("pocket_port end {a}"), format!("pocket_port begin {b}")] {
        assert_eq!(said(&line), yes, "{line}");
    }
    assert_eq!(said(&settings), not_now, "asleep, the second port waits for the GPU");
    assert_eq!(said("pocket_quiet off"), yes);
    assert_eq!(said(&settings), not_now, "awake, the second port has it");
    assert_eq!(said(&format!("pocket_port end {b}")), yes);
    let log = || std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert_eq!(said(&settings), yes, "sent again: {}", log());
    assert_eq!(log().matches("pocket-fb: picture for gb: effect=phosphor").count(), 1, "in use once, from the retry: {}", log());
    second.kill().unwrap();
    second.wait().unwrap();
}

/// Asleep, the starts of two ports overlap and the first of them ends by itself before the wake: the other one has the GPU then. The
/// settings get no yes before it ends, and are in use after it.
#[test]
fn settings_sent_asleep_while_ports_overlap_are_refused_until_the_last_ends() {
    let dir = tempfile::tempdir().unwrap();
    let Some(_bridge) = bridge(dir.path()) else { return };
    let said = |line: &str| -> serde_json::Value {
        let answer = ipc::request_at(&dir.path().join("i"), ipc::RUN_COMMAND, line, WAIT).unwrap();
        serde_json::from_slice(answer.as_ref()).unwrap()
    };
    let yes = serde_json::json!([{"success": true}]);
    let not_now = serde_json::json!([{"success": false, "error": "Not now."}]);
    let settings = phosphor(dir.path()).command();
    let sleeper = || Command::new("sleep").arg("60").spawn().unwrap();
    let (mut second, mut third) = (sleeper(), sleeper());
    let (a, b, c) = (std::process::id(), second.id(), third.id());

    for line in [format!("pocket_port begin {a}"), "pocket_quiet on".into(), format!("pocket_port end {a}"), format!("pocket_port begin {b}"), format!("pocket_port begin {c}"), format!("pocket_port end {b}")] {
        assert_eq!(said(&line), yes, "{line}");
    }
    let asleep = said(&settings);
    second.kill().unwrap();
    second.wait().unwrap();
    assert_eq!(said("pocket_quiet off"), yes);
    let log = || std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert_eq!(said(&settings), not_now, "awake, the third port has the GPU: {}", log());
    assert_eq!(asleep, not_now, "asleep, that a yes would be lost couldn't be known: {}", log());
    assert_eq!(said(&format!("pocket_port end {c}")), yes);
    assert_eq!(said(&settings), yes, "sent again: {}", log());
    assert_eq!(log().matches("pocket-fb: picture for gb: effect=phosphor").count(), 1, "in use once, from the retry: {}", log());
    third.kill().unwrap();
    third.wait().unwrap();
}
