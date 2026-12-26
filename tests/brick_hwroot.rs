//! The Brick standalone card's stand-in helpers, run against pocket-ui's own hardware seam (`RealHw` on a fake root, the
//! same one the updater builds in /tmp, docs/TRIMUI-BRICK-STANDALONE.md): volume, mute, brightness, battery, the Wi-Fi switch
//! and power, with a fake `amixer` and fake sysfs files. `cargo test --features brick --test brick_hwroot`.
#![cfg(all(feature = "brick", target_os = "linux"))]

#[path = "common/executable.rs"]
mod fixture_executable;

use std::os::unix::fs::symlink;
use std::path::Path;

use pocket_ui::system_ctl::{Charge, Hw, PowerAction, RealHw};

fn script(path: &Path, body: &str) {
    fixture_executable::publish(path, format!("#!/bin/sh\n{body}\n")).unwrap();
}

/// The tests that set the process environment (PATH, BRICK_*) take turns.
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One test's turn with the process environment, a TrimUI Brick's: none of the `BRICK_*` and `POCKETUI_*` the shell that
/// started the tests has (another handheld's `POCKETUI_DEVICE` sends the stand-ins down that handheld's path, with the
/// host's own `killall` and `wpa_cli`). Dropped, also by a failing test, it puts everything back as it was.
struct BrickEnv {
    before: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl BrickEnv {
    fn new() -> BrickEnv {
        let turn = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let before: Vec<_> = std::env::vars_os().collect();
        for (name, _) in &before {
            if name.to_str().is_some_and(|n| n.starts_with("BRICK_") || n.starts_with("POCKETUI_")) {
                // SAFETY: every test in this binary that touches the environment or starts a program holds ENV.
                unsafe { std::env::remove_var(name) };
            }
        }
        // SAFETY: as above.
        unsafe { std::env::set_var("POCKETUI_DEVICE", "brick") };
        BrickEnv { before, _turn: turn }
    }
}

impl Drop for BrickEnv {
    fn drop(&mut self) {
        for (name, _) in std::env::vars_os() {
            if !self.before.iter().any(|(had, _)| *had == name) {
                // SAFETY: `_turn` is still held here.
                unsafe { std::env::remove_var(name) };
            }
        }
        for (name, value) in &self.before {
            // SAFETY: as above.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

type Vars = std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>;

/// Fails with the names of the variables that differ, never a value: the shell's environment can hold passwords and keys, and
/// a test log is kept and passed on.
fn assert_same_environment(before: &Vars, after: &Vars) {
    let names: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).filter(|name| before.get(*name) != after.get(*name)).collect();
    assert!(names.is_empty(), "the environment is not back as it was: {names:?} (values left out)");
}

#[test]
fn the_stand_ins_answer_pocket_uis_hardware_seam() {
    let _env = BrickEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hw = d.join("hwroot");
    for sub in ["usr/bin", "sys/class/backlight/panel", "run/systemd/system", "sys/class/rfkill/rfkill1"] {
        std::fs::create_dir_all(hw.join(sub)).unwrap();
    }
    // The card's own stand-ins, linked the way the updater links them.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/brick/hwroot/usr/bin");
    for e in std::fs::read_dir(&src).unwrap().flatten() {
        symlink(e.path(), hw.join("usr/bin").join(e.file_name())).unwrap();
    }
    // The Brick's battery and radio as sysfs shows them (axp2202-battery, rfkill1 = wlan).
    let bat = d.join("axp2202-battery");
    std::fs::create_dir_all(&bat).unwrap();
    std::fs::write(bat.join("capacity"), "63\n").unwrap();
    std::fs::write(bat.join("status"), "Charging\n").unwrap();
    std::fs::create_dir_all(hw.join("sys/class/power_supply")).unwrap();
    symlink(&bat, hw.join("sys/class/power_supply/battery")).unwrap();
    let rfk = d.join("rfkill");
    std::fs::create_dir_all(rfk.join("rfkill1")).unwrap();
    for (f, v) in [("type", "wlan"), ("soft", "0"), ("hard", "0")] {
        std::fs::write(rfk.join("rfkill1").join(f), format!("{v}\n")).unwrap();
    }
    std::fs::remove_dir_all(hw.join("sys/class/rfkill")).unwrap();
    symlink(&rfk, hw.join("sys/class/rfkill")).unwrap();
    // The panel: pocket-ui writes this file, brick-hw (not run here) would follow it.
    std::fs::write(hw.join("sys/class/backlight/panel/max_brightness"), "255\n").unwrap();
    std::fs::write(hw.join("sys/class/backlight/panel/brightness"), "178\n").unwrap();
    // A fake amixer with one control, and the stand-ins' environment (as the updater exports it).
    let mixer = d.join("mixer-value");
    std::fs::write(&mixer, "28\n").unwrap();
    let amixer = d.join("amixer");
    script(
        &amixer,
        &format!(
            r#"case " $* " in *" -s "*) while IFS= read -r line; do eval '"$0" -c 0 -q '"$line" || exit 1; done; exit ;; esac
case "$*" in
  *cget*"BT Volume"*) exit 1 ;;
  *cget*) echo "numid=4,iface=MIXER,name='digital volume'"; echo "  ; type=INTEGER"; echo "  : values=$(cat {m})" ;;
  *cset*"digital volume"*) for a; do v=$a; done; echo "$v" >{m} ;;
esac"#,
            m = mixer.display()
        ),
    );
    let state = d.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let speaker = d.join("mute");
    std::fs::write(&speaker, "0\n").unwrap();
    let power = d.join("power-state");
    let calls = d.join("calls");
    script(&d.join("poweroff"), &format!("echo poweroff >>{}", calls.display()));
    script(&d.join("ifconfig"), &format!("echo ifconfig $* >>{}", calls.display()));
    let hwtool = d.join("brick-hw");
    script(&hwtool, &format!("case \"$1\" in bl-get) echo 178 ;; *) echo brick-hw $* >>{} ;; esac", calls.display()));
    // The firmware's network tools: a supplicant that runs, no Bluetooth. The Wi-Fi switch below calls them as Sleep does.
    script(&d.join("pidof"), "[ \"$1\" = wpa_supplicant ] && echo 1");
    script(&d.join("bluetooth"), "exit 1");
    for tool in ["ubus", "wpa", "killall", "wpa_cli"] {
        script(&d.join(tool), &format!("echo {tool} $* >>{}", calls.display()));
    }
    // SAFETY: the tests in this binary that read these hold ENV.
    unsafe {
        std::env::set_var("PATH", format!("{}:{}", hw.join("usr/bin").display(), std::env::var("PATH").unwrap()));
        std::env::set_var("BRICK_AMIXER", &amixer);
        std::env::set_var("BRICK_STATE", &state);
        std::env::set_var("BRICK_SPEAKER", &speaker);
        std::env::set_var("BRICK_RFKILL", &rfk);
        std::env::set_var("BRICK_POWER_STATE", &power);
        std::env::set_var("BRICK_POWEROFF", d.join("poweroff"));
        std::env::set_var("BRICK_IFCONFIG", d.join("ifconfig"));
        std::env::set_var("BRICK_UDHCPC", "true");
        std::env::set_var("BRICK_HW", &hwtool);
        std::env::set_var("BRICK_LED_ANIM", d.join("led_anim"));
        std::env::set_var("BRICK_REBOOT", "false");
        std::env::set_var("BRICK_SYNC", "true");
        std::env::set_var("BRICK_PIDOF", d.join("pidof"));
        std::env::set_var("BRICK_BT", d.join("bluetooth"));
        std::env::set_var("BRICK_UBUS", d.join("ubus"));
        std::env::set_var("BRICK_WPA_INIT", d.join("wpa"));
        std::env::set_var("BRICK_KILLALL", d.join("killall"));
        std::env::set_var("BRICK_WPA_CLI", d.join("wpa_cli"));
    }

    let real = RealHw::with_root(&hw);
    // What the machine has: each control must be found, or pocket-ui would put a mock in its place.
    assert!(real.has_backlight() && real.has_volume() && real.has_wifi() && real.has_battery() && real.systemd());

    // Battery from the AXP chip's own sysfs.
    let b = real.battery().expect("battery");
    assert_eq!(b.percent, 63);
    assert_eq!(b.charge, Charge::Charging);

    // Backlight: 178 of 255 is 70 %; setting 40 % writes 102.
    assert_eq!(real.brightness(), Some(70));
    real.set_brightness(40);
    assert_eq!(std::fs::read_to_string(hw.join("sys/class/backlight/panel/brightness")).unwrap().trim(), "102");
    real.persist_brightness(40);
    assert_eq!(std::fs::read_to_string(state.join("brick-brightness")).unwrap().trim(), "40");

    // With no exact target yet, raw 28 is represented by 19% on the gentler lower curve.
    // Normal restore writes the exact target before the UI starts.
    assert_eq!(real.volume(), Some(19));
    real.set_volume(50);
    assert_eq!(std::fs::read_to_string(&mixer).unwrap().trim(), "20");
    assert_eq!(real.volume(), Some(50), "the remembered percentage is given back");
    real.set_volume(44);
    assert_eq!(real.volume(), Some(44), "show the exact new target, not the curve-2 rollback percentage");
    assert_ne!(std::fs::read_to_string(state.join("brick-volume-curve2")).unwrap().trim(), "44");
    // Polls must not expose intermediate hardware ramp ticks or require a process per held key.
    std::fs::write(&mixer, "60\n").unwrap();
    assert_eq!(real.volume(), Some(44), "the player's target survives an in-flight fade");
    std::fs::write(state.join("brick-muted"), "").unwrap();
    assert_eq!(real.muted(), Some(true), "the slider marker, not unrelated sysfs, owns mute");
    std::fs::remove_file(state.join("brick-muted")).unwrap();
    real.set_volume(0);
    assert_eq!(std::fs::read_to_string(&mixer).unwrap().trim(), "63");
    real.set_volume(100);
    assert_eq!(std::fs::read_to_string(&mixer).unwrap().trim(), "0");
    assert_eq!(real.muted(), Some(false));
    std::fs::write(&speaker, "1\n").unwrap();
    assert_eq!(real.muted(), Some(false), "a muted speaker amplifier must not freeze headphone/Bluetooth keys");
    real.set_volume(95);
    assert_eq!(real.volume(), Some(95));
    assert_eq!(std::fs::read_to_string(&mixer).unwrap().trim(), "2");
    // The menu sounds' mute check reads the state files in-process (`system_ctl::brick_sink`) and must give what the
    // `pactl` stand-in gives (`sleep::sink_volume` without the Brick's own path): 15.11.2026 it ran the stand-in twice per
    // move, about 90 processes per 20 moves.
    let same = |what: &str| assert_eq!(pocket_ui::system_ctl::brick_sink(&state), pocket_ui::sleep::sink_volume(), "{what}");
    same("95 %");
    std::fs::write(state.join("brick-muted"), "").unwrap();
    same("muted at 95 %");
    std::fs::remove_file(state.join("brick-muted")).unwrap();
    for pct in [30, 1, 0, 50] {
        real.set_volume(pct);
        same(&format!("{pct} %"));
    }
    real.set_volume(95);

    // The Wi-Fi switch: the soft block follows, and the interface.
    real.set_wifi(false).unwrap();
    assert_eq!(std::fs::read_to_string(rfk.join("rfkill1/soft")).unwrap().trim(), "1");
    assert_eq!(real.wifi(), Some(false));
    real.set_wifi(true).unwrap();
    assert_eq!(real.wifi(), Some(true));

    // Power: Sleep goes through the stand-in to brick-suspend, here on a kernel of its own (its power states, its count of
    // successful suspends) with a network client that runs. The kernel takes "mem" only with the screen dark, the input
    // daemon paused and Wi-Fi down.
    let board = d.join("board");
    let stats = board.join("sys/kernel/debug/suspend_stats");
    for sub in ["sys/kernel/debug", "tmp"] {
        std::fs::create_dir_all(board.join(sub)).unwrap();
    }
    std::fs::write(&stats, "success: 0\nfail: 0\n").unwrap();
    std::fs::write(&power, "freeze mem\n").unwrap();
    std::fs::write(&calls, "").unwrap();
    script(&d.join("enter"), &format!(
        "grep -q 'bl-set 0' {c} && grep -q 'wlan0 down' {c} && test -e {b}/tmp/system_suspend || exit 4\necho enter >>{c}\necho mem >{p}\necho 'success: 1' >{s}",
        c = calls.display(), b = board.display(), p = power.display(), s = stats.display()
    ));
    // SAFETY: the tests in this binary that read these hold ENV.
    unsafe {
        std::env::set_var("BRICK_SUSPEND_ROOT", &board);
        std::env::set_var("BRICK_SUSPEND_ENTER", d.join("enter"));
        std::env::set_var("BRICK_SUSPEND_SETTLE", "0");
    }
    real.power(PowerAction::Sleep).unwrap();
    assert_eq!(std::fs::read_to_string(&power).unwrap().trim(), "mem");
    // The radios come back in the background; the transition's lock goes when they are.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while board.join("tmp/brick-suspend.lock").exists() {
        assert!(std::time::Instant::now() < deadline, "the radios never came back: {}", std::fs::read_to_string(&calls).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let slept = std::fs::read_to_string(&calls).unwrap();
    let mut rest = slept.as_str();
    for step in ["brick-hw bl-set 0", "ubus call service delete", "ifconfig wlan0 down", "enter", "brick-hw bl-set 178", "ifconfig wlan0 up", "wpa start"] {
        let at = rest.find(step).unwrap_or_else(|| panic!("{step} is missing or out of turn: {slept}"));
        rest = &rest[at + step.len()..];
    }
    for other in ["killall ", "wpa_cli "] {
        assert!(!slept.contains(other), "the Brick's Wi-Fi stops through ubus, never {other}: {slept}");
    }
    assert!(!board.join("tmp/system_suspend").exists(), "the input daemon goes on");
    // (poweroff and reboot go through RealHw::power's shutdown log under /storage; the stand-in itself is called here)
    assert!(std::process::Command::new(hw.join("usr/bin/systemctl")).arg("poweroff").status().unwrap().success());
    let log = std::fs::read_to_string(&calls).unwrap();
    assert!(log.contains("poweroff"), "{log}");
}

/// The stand-ins' test again, started from a shell set up for another TrimUI handheld: it still tests the Brick, and no tool
/// of the machine it runs on is called (the Smart Pro S path ends the network programs with `killall`).
#[test]
fn a_shell_set_up_for_another_handheld_changes_nothing() {
    let _env = BrickEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let host = d.join("host-calls");
    // The machine's own tools, in front of the real ones, and what such a shell exports in their place.
    for tool in ["killall", "pidof", "wpa_cli", "wpa_supplicant", "udhcpc", "ubus", "ifconfig", "rfkill", "modprobe", "poweroff", "reboot", "inherited"] {
        script(&d.join(tool), &format!("echo \"{tool} $*\" >>{}", host.display()));
    }
    let path = format!("{}:{}", d.display(), std::env::var("PATH").unwrap());
    for (device, exported) in [("brick", false), ("smartpros", false), ("smartpros", true), ("brickpro", true)] {
        let mut test = std::process::Command::new(std::env::current_exe().unwrap());
        test.args(["--exact", "the_stand_ins_answer_pocket_uis_hardware_seam", "--test-threads=1"]).env("PATH", &path).env("POCKETUI_DEVICE", device);
        if exported {
            for name in ["BRICK_KILLALL", "BRICK_WPA_CLI", "BRICK_VOLUME", "BRICK_WPA_SUPPLICANT", "BRICK_REBOOT"] {
                test.env(name, d.join("inherited"));
            }
        }
        let out = test.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let called = std::fs::read_to_string(&host).unwrap_or_default();
        assert!(called.is_empty(), "{device}, exported {exported}: the machine's own tools ran:\n{called}\n{said}");
        assert!(out.status.success() && said.contains("1 passed"), "{device}, exported {exported}: {said}");
    }
}

/// A test's changes to the environment end with it, also when it fails.
#[test]
fn the_environment_is_back_after_a_test() {
    let before = {
        let _turn = ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::vars_os().collect::<Vars>()
    };
    let failed = std::panic::catch_unwind(|| {
        let _env = BrickEnv::new();
        assert_eq!(std::env::var("POCKETUI_DEVICE").as_deref(), Ok("brick"));
        // SAFETY: `_env` holds ENV.
        unsafe {
            std::env::set_var("BRICK_ONLY_IN_THIS_TEST", "1");
            std::env::set_var("PATH", "/nowhere");
        }
        panic!("on purpose");
    });
    assert!(failed.is_err());
    let _turn = ENV.lock().unwrap_or_else(|e| e.into_inner());
    assert_same_environment(&before, &std::env::vars_os().collect());
}

/// What a changed environment leaves in the log: the names concerned, no value and no other name.
#[test]
fn a_changed_environment_is_reported_by_name_only() {
    let vars = |list: &[(&str, &str)]| list.iter().map(|(name, value)| (name.into(), value.into())).collect::<Vars>();
    let before = vars(&[("CHANGED", "value-1"), ("GONE", "value-2"), ("KEPT", "value-3")]);
    let after = vars(&[("CHANGED", "value-4"), ("KEPT", "value-3"), ("NEW", "value-5")]);
    assert_same_environment(&before, &before);
    let failed = std::panic::catch_unwind(|| assert_same_environment(&before, &after)).expect_err("a difference fails");
    let said = failed.downcast_ref::<String>().expect("a message");
    for name in ["CHANGED", "GONE", "NEW"] {
        assert!(said.contains(name), "{name} is missing: {said}");
    }
    assert!(!said.contains("value-") && !said.contains("KEPT"), "{said}");
}

#[test]
fn linked_brick_battery_and_its_usb_input_agree_in_quick_settings_and_the_guard() {
    let _env = BrickEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hw = d.join("hwroot");
    let supplies = hw.join("sys/class/power_supply");
    let bat = d.join("axp2202-battery");
    std::fs::create_dir_all(&supplies).unwrap();
    std::fs::create_dir(&bat).unwrap();
    std::fs::write(bat.join("capacity"), "63\n").unwrap();
    std::fs::write(bat.join("status"), "Charging\n").unwrap();
    symlink(&bat, supplies.join("battery")).unwrap();

    let real = RealHw::with_root(&hw);
    assert_eq!(real.battery().unwrap().label(), "63%, charging");

    // Quick settings can see the real input beside the battery linked from the stand-in.
    let usb = d.join("axp2202-usb");
    std::fs::create_dir(&usb).unwrap();
    std::fs::write(usb.join("type"), "USB\n").unwrap();
    std::fs::write(usb.join("online"), "0\n").unwrap();
    let old_root = std::env::var_os("POCKETUI_HW_ROOT");
    // SAFETY: the tests in this binary that use the hardware root hold ENV.
    unsafe { std::env::set_var("POCKETUI_HW_ROOT", &hw) };
    let offline = real.battery();
    let offline_power = pocket_ui::low_battery::read(&bat).unwrap().external_power;
    std::fs::write(usb.join("online"), "1\n").unwrap();
    let online = real.battery();
    let online_power = pocket_ui::low_battery::read(&bat).unwrap().external_power;
    unsafe {
        match old_root {
            Some(root) => std::env::set_var("POCKETUI_HW_ROOT", root),
            None => std::env::remove_var("POCKETUI_HW_ROOT"),
        }
    }
    assert_eq!(offline.unwrap().label(), "63%");
    assert!(!offline_power);
    assert_eq!(online.unwrap().label(), "63%, charging");
    assert!(online_power);
}

/// The clock page on the card: zone data and the `etc/localtime` link the start script builds in the stand-in root, the
/// zone's name kept on the card, and network time through the two stand-ins (`timedatectl`, `systemctl restart
/// systemd-timesyncd` over a fake ntpd).
#[test]
fn the_cards_clock_answers_the_time_page() {
    let _env = BrickEnv::new();
    use pocket_ui::system_ctl::NtpState;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hw = d.join("hwroot");
    // The card's zone data, linked into the root the way the start script links it; the start script's own link
    // building is scripts/test-brick-card.sh's job.
    let zones = d.join("zoneinfo");
    for z in ["Europe/Berlin", "Europe/London", "America/New_York", "UTC"] {
        let f = zones.join(z);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, b"TZif2 fake").unwrap();
    }
    std::fs::create_dir_all(hw.join("usr/share")).unwrap();
    std::fs::create_dir_all(hw.join("etc")).unwrap();
    std::fs::create_dir_all(hw.join("usr/bin")).unwrap();
    symlink(&zones, hw.join("usr/share/zoneinfo")).unwrap();
    symlink("../usr/share/zoneinfo/Europe/London", hw.join("etc/localtime")).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/brick/hwroot/usr/bin");
    for f in ["systemctl", "timedatectl"] {
        symlink(src.join(f), hw.join("usr/bin").join(f)).unwrap();
    }
    let state = d.join("state");
    std::fs::create_dir_all(&state).unwrap();
    script(&d.join("ntpd-ok"), "exit 0");
    // SAFETY: the tests of this binary that read the environment use their own roots; a foreign HW_ROOT never matches them.
    unsafe {
        std::env::set_var("POCKETUI_HW_ROOT", &hw);
        std::env::set_var("PATH", format!("{}:{}", hw.join("usr/bin").display(), std::env::var("PATH").unwrap()));
        std::env::set_var("BRICK_STATE", &state);
        std::env::set_var("BRICK_NTPD", d.join("ntpd-ok"));
    }
    let real = RealHw::with_root(&hw);
    assert_eq!(real.timezone().as_deref(), Some("Europe/London"), "the link the start script built");
    assert!(!real.timezone_chosen(), "nobody chose it yet");
    let listed = real.zones();
    assert!(listed.iter().any(|z| z == "Europe/Berlin") && listed.iter().any(|z| z == "UTC"), "{listed:?}");

    real.set_timezone("Europe/Berlin").expect("the card takes the zone");
    assert_eq!(real.timezone().as_deref(), Some("Europe/Berlin"));
    assert!(real.timezone_chosen());
    assert_eq!(
        std::fs::read_to_string(hw.join("storage/.config/pocket-ui/timezone")).unwrap().trim(),
        "Europe/Berlin",
        "the name is kept on the card (a FAT card takes no symlink); the start script rebuilds the link from it"
    );
    assert!(real.set_timezone("Europe/Nowhere").is_err(), "a zone the card has no file for is refused");
    assert_eq!(real.timezone().as_deref(), Some("Europe/Berlin"), "and the old zone stays");

    // Network time: offered (an ntpd answers), not synced until the one-shot set the clock.
    assert_eq!(real.ntp(), NtpState::Waiting);
    real.sync_time();
    assert_eq!(real.ntp(), NtpState::Synced);
    // Without an ntpd the page must be told plainly, never a made-up sync.
    unsafe { std::env::set_var("BRICK_NTPD", d.join("no-ntpd-here")) }
    std::fs::remove_file(state.join("ntp-synced")).unwrap();
    assert_eq!(real.ntp(), NtpState::Off);
    real.sync_time();
    assert_eq!(real.ntp(), NtpState::Off, "a failed sync writes no note");
    unsafe { std::env::remove_var("POCKETUI_HW_ROOT") }
}

/// Selecting a time zone on the Brick standalone card through `AutoHw::detect()` must write the card's
/// timezone file and survive both an in-place pocket-ui restart and a fresh boot instead of falling back
/// to the firmware default (Asia/Shanghai).
#[test]
fn brick_timezone_persists_through_autohw_and_restarts() {
    let _env = BrickEnv::new();
    use pocket_ui::system_ctl::AutoHw;

    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hw = d.join("hwroot");
    let zones = d.join("zoneinfo");
    for z in ["Asia/Shanghai", "Europe/Berlin", "America/New_York", "UTC"] {
        let f = zones.join(z);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, b"TZif2 fake").unwrap();
    }
    let storage_cfg = d.join("storage/.config/pocket-ui");
    std::fs::create_dir_all(&storage_cfg).unwrap();
    std::fs::create_dir_all(hw.join("usr/share")).unwrap();
    std::fs::create_dir_all(hw.join("etc")).unwrap();
    std::fs::create_dir_all(hw.join("storage")).unwrap();
    std::fs::create_dir_all(hw.join("run/systemd/system")).unwrap();
    symlink(&zones, hw.join("usr/share/zoneinfo")).unwrap();
    symlink("../usr/share/zoneinfo/Asia/Shanghai", hw.join("etc/localtime")).unwrap();
    symlink(d.join("storage/.config"), hw.join("storage/.config")).unwrap();

    let old_root = std::env::var_os("POCKETUI_HW_ROOT");
    let old_mock = std::env::var_os("POCKETUI_MOCK");
    let old_tz = std::env::var_os("TZ");
    // SAFETY: ENV mutex serialises environment mutations in this test binary.
    unsafe {
        std::env::set_var("POCKETUI_HW_ROOT", &hw);
        std::env::remove_var("POCKETUI_MOCK");
        std::env::set_var("TZ", zones.join("Asia/Shanghai"));
    }

    let first = AutoHw::detect();
    assert!(first.caps.time, "Brick hwroot with card zoneinfo must enable real time handling");
    assert_eq!(first.timezone().as_deref(), Some("Asia/Shanghai"));
    assert!(!first.timezone_chosen(), "firmware default is not a player choice yet");

    first.set_timezone("Europe/Berlin").expect("Brick AutoHw must persist the chosen zone");
    assert_eq!(first.timezone().as_deref(), Some("Europe/Berlin"));
    assert!(first.timezone_chosen());
    assert_eq!(std::fs::read_to_string(storage_cfg.join("timezone")).unwrap().trim(), "Europe/Berlin");
    assert_eq!(
        std::env::var_os("TZ").map(std::path::PathBuf::from),
        Some(std::fs::canonicalize(zones.join("Europe/Berlin")).unwrap())
    );

    // Simulate an in-place restart where the launcher environment still carries the boot-time TZ.
    unsafe { std::env::set_var("TZ", zones.join("Asia/Shanghai")) };
    let restarted = AutoHw::detect();
    assert!(restarted.caps.time);
    assert_eq!(restarted.timezone().as_deref(), Some("Europe/Berlin"));
    assert_eq!(
        std::env::var_os("TZ").map(std::path::PathBuf::from),
        Some(std::fs::canonicalize(zones.join("Europe/Berlin")).unwrap()),
        "startup must align process TZ with the saved Brick zone"
    );

    unsafe {
        match old_root {
            Some(v) => std::env::set_var("POCKETUI_HW_ROOT", v),
            None => std::env::remove_var("POCKETUI_HW_ROOT"),
        }
        match old_mock {
            Some(v) => std::env::set_var("POCKETUI_MOCK", v),
            None => std::env::remove_var("POCKETUI_MOCK"),
        }
        match old_tz {
            Some(v) => std::env::set_var("TZ", v),
            None => std::env::remove_var("TZ"),
        }
    }
}

/// What the `nmcli` stand-in prints must be what pocket-ui's own parsers read (`wifi::parse_*`), checked with a fake `wpa_cli`
/// that prints the real one's formats.
#[test]
fn the_nmcli_stand_in_speaks_what_pocket_uis_wifi_parsers_read() {
    let _env = BrickEnv::new();
    use pocket_ui::wifi::{parse_active_ssid, parse_profiles, parse_scan, parse_ssid_hidden};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(d.join("networks"), "0\tCafe\tany\t\n1\tHome Net\tany\t\n").unwrap();
    std::fs::write(d.join("current"), "1\n").unwrap();
    std::fs::write(
        d.join("scan"),
        "aa:01\t2422\t-65\t[WPA2-PSK-CCMP][ESS]\tHome Net\naa:02\t2437\t-85\t[WPA2-PSK-CCMP][ESS]\tCafe\naa:03\t2437\t-50\t[ESS]\tOpen: Net\n",
    )
    .unwrap();
    std::fs::create_dir_all(d.join("rf/rfkill1")).unwrap();
    for (f, v) in [("type", "wlan"), ("soft", "0"), ("hard", "0")] {
        std::fs::write(d.join("rf/rfkill1").join(f), format!("{v}\n")).unwrap();
    }
    let nmcli = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/brick/hwroot/usr/bin/nmcli");
    let run = |args: &[&str]| -> String {
        let out = std::process::Command::new(&nmcli)
            .args(args)
            .env("FAKE_WPA", d)
            .env("BRICK_WPA_CLI", Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/brick-fake-wpa-cli.sh"))
            .env("BRICK_RFKILL", d.join("rf"))
            .env("BRICK_SCAN_WAIT", "0")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    };
    // The Wi-Fi page's scan (wifi.rs `scan_until`): in-use first, then by signal; the open network is not secure.
    let nets = parse_scan(&run(&["-t", "-f", "SSID,SIGNAL,SECURITY,IN-USE", "dev", "wifi", "list", "--rescan", "yes"]));
    let names: Vec<&str> = nets.iter().map(|n| n.ssid.as_str()).collect();
    assert_eq!(names, ["Home Net", "Open: Net", "Cafe"]);
    assert!(nets[0].active && nets[0].secure && nets[0].signal == 70);
    assert!(!nets[1].secure && nets[1].signal == 100);
    assert_eq!(parse_active_ssid(&run(&["-t", "-f", "ACTIVE,SSID", "device", "wifi", "list", "--rescan", "no"])).as_deref(), Some("Home Net"));
    // Saved networks and their real names.
    let saved = parse_profiles(&run(&["-t", "-f", "NAME,UUID,TYPE,ACTIVE,STATE", "connection", "show"]));
    assert_eq!(saved.len(), 2);
    let home = saved.iter().find(|s| s.ssid == "Home Net").unwrap();
    assert!(home.active && !home.connecting && home.uuid == "brick-net-1");
    assert_eq!(parse_ssid_hidden(&run(&["-g", "802-11-wireless.ssid,802-11-wireless.hidden", "connection", "show", "uuid", &home.uuid])), Some(("Home Net".into(), false)));
}
