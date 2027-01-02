//! One test on every host of the `brick` build: the running test binary again, once per host, with that host's environment.

use std::{env, process::Command};

/// `brick-card` is a TrimUI Brick on pocket-ui's own card; `linux` names no host.
pub const HOSTS: [&str; 5] = ["paperplane", "baseos", "darkos", "brick-card", "linux"];

const CASE: &str = "PAPERPLANE_TEST_CASE";
/// The process that set [`CASE`]. A case left in the environment by anyone else is not ours, and neither are the folders
/// beside it (`POCKETUI_CORES` may be a card's own): the test then starts its children as always.
const PARENT: &str = "PAPERPLANE_TEST_PARENT";

fn case() -> Option<String> {
    let ours = env::var(PARENT).is_ok_and(|p| p == std::os::unix::process::parent_id().to_string());
    env::var(CASE).ok().filter(|_| ours)
}

#[allow(dead_code)]
pub fn check_hosts(check: impl Fn(&str)) {
    check_hosts_with(|_, _| {}, check);
}

/// [`check_hosts`] with these cores (and no others) in the card's core folder.
#[allow(dead_code)]
pub fn check_hosts_with_cores(cores: &[&str], check: impl Fn(&str)) {
    let bundle = tempfile::Builder::new().prefix("pocketui-card-cores-").tempdir().unwrap();
    for core in cores {
        std::fs::write(bundle.path().join(format!("{core}_libretro.so")), b"fixture").unwrap();
    }
    check_hosts_with(|cmd, _| { cmd.env("POCKETUI_CORES", bundle.path()); }, check);
}

/// [`check_hosts`] with more in the environment: `prepare` gets the command and the host. The failures of all hosts
/// are reported together.
pub fn check_hosts_with(prepare: impl Fn(&mut Command, &str), check: impl Fn(&str)) {
    if let Some(case) = case() {
        check(&case);
        return;
    }
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    let mut failed = Vec::new();
    for case in HOSTS {
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args(["--exact", test, "--nocapture"])
            .env(CASE, case)
            .env(PARENT, std::process::id().to_string())
            .env("POCKETUI_CORES", "/nonexistent/cores")
            .env("POCKETUI_DEVICE", if case == "brick-card" { "brick" } else { "rg35xx-sp" })
            .env("SWAYSOCK", "/nonexistent/paperplane-test.sock");
        for key in ["POCKETUI_HOST", "POCKETUI_BRICK_CARD", "POCKETUI_BRICK_STANDALONE", "POCKETUI_HW_ROOT", "POCKETUI_SWAY_IPC",
                    "POCKETUI_ANDROID_PROFILE", "POCKETUI_POCKET_GRAB", "POCKETUI_GBA_CORE", "POCKETUI_MOCK", "POCKETUI_UPDATE_URL",
                    "POCKETUI_DARKOS_UPDATE_URL", "POCKETUI_BASEOS_UPDATE_URL"] {
            cmd.env_remove(key);
        }
        match case {
            "brick-card" => { cmd.env("POCKETUI_BRICK_STANDALONE", "1").env("POCKETUI_BRICK_CARD", "/nonexistent/card"); }
            "linux" => {}
            host => { cmd.env("POCKETUI_HOST", host); }
        }
        prepare(&mut cmd, case);
        let out = cmd.output().unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() || !log.contains("1 passed") {
            failed.push(format!("{test} on {case}: {log} {}", String::from_utf8_lossy(&out.stderr)));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
