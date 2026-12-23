//! End-to-end behavioral regressions for the v0.11.1 Polish Pack 2:
//! 1. Companion awake portraits prewarm off the UI thread after the first frame (and `Off` paints no pet).
//! 2. Empty Home screen D-pad navigation reaches "Add games" (with `A`, `X`, `B`, and touch hit areas).
//! 3. Empty Home and First-Time Setup hint bars grow cleanly in Large text across Retro/Barlow and 640x480..1920x1080.
//! 4. Dual-screen lower-panel pause Continue pill maps touches into logical canvas coordinates on small and native panels.
//!
//! Needs python3 (and, on Linux without a compositor, scripts/wayland-stub.py).

use std::io::Write;
use std::os::unix::io::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

include!("common/root.rs");

struct Stub {
    path: PathBuf,
    child: std::process::Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wl");
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

fn fake_library(dir: &Path) {
    let ok = Command::new("python3")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(ok.success());
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn bin() -> PathBuf {
    std::env::var_os("POCKETUI_TEST_BIN").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from)
}

/// 1. Companion awake portraits start cold in a fresh process: `Pet::Off` schedules no startup decode and
/// caches zero portraits, an active companion prewarms only itself at startup, and `request_awake_prewarm`
/// decodes the remaining portraits off the UI thread and invokes the redraw callback.
#[test]
fn companion_awake_portraits_prewarm_off_ui_thread_and_keep_off_empty() {
    use pocket_ui::room_props::Pet;
    use pocket_ui::startup;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    assert!(Pet::Off.awake_ready(), "Off never requires decoding");
    assert!(Pet::Off.awake_cached().is_none(), "Off never returns a sprite");
    for pet in Pet::ALL {
        assert!(pet.awake_cached().is_none(), "{pet:?} starts cold in a fresh process");
    }

    // Startup with Pet::Off must schedule nothing and leave all 3 portraits uncached.
    assert!(!Pet::Off.prewarm_for_startup(), "Off must not schedule a startup prewarm job");
    startup::first_frame_done();
    std::thread::sleep(Duration::from_millis(50));
    for pet in Pet::ALL {
        assert!(pet.awake_cached().is_none(), "{pet:?} must stay uncached when Companion is Off at startup");
    }

    // Startup with an active pet prewarms only that pet off the UI thread.
    assert!(Pet::Cat.prewarm_for_startup(), "active pet schedules startup prewarm");
    test_clock::wait_for(|| Pet::Cat.awake_cached().is_some(), Duration::from_secs(2), "active Cat portrait prewarmed");
    assert!(Pet::JackRussell.awake_cached().is_none(), "inactive JackRussell stays cold at startup");
    assert!(Pet::Maltese.awake_cached().is_none(), "inactive Maltese stays cold at startup");

    // Non-blocking Cozy extras prewarm decodes remaining portraits off-thread and fires the redraw callback.
    let redrew = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&redrew);
    assert!(Pet::request_awake_prewarm(move || flag.store(true, Ordering::Release)));
    test_clock::wait_for(|| redrew.load(Ordering::Acquire) && Pet::awake_all_ready(), Duration::from_secs(2), "all pet awake portraits prewarmed with redraw callback");

    for pet in Pet::ALL {
        let sp = pet.awake_cached().expect("cached after request_awake_prewarm");
        assert_eq!((sp.w, sp.h), (45, 24), "{pet:?} awake dimensions");
        assert!(sp.px.iter().any(|p| p >> 24 == 255), "{pet:?} awake portrait has opaque pixels");
    }
    assert_eq!(Pet::Off.animal(), None);

    // Real binary check: Companion row renders with Cat and renders without sprite + shows Off line with Off.
    let tmp = tempfile::Builder::new().prefix("pui-p2-pet-").tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());

    let shoot_cozy = |companion: &str| -> (pocket_ui::image::Image, String) {
        let data = tmp.path().join(format!("data-{companion}"));
        copy_dir(&tmp.path().join("data"), &data);
        let settings_path = data.join("settings.json");
        let mut json: serde_json::Value = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| serde_json::json!({}));
        json["onboarded"] = serde_json::json!(true);
        json["companion"] = serde_json::json!(companion);
        std::fs::write(&settings_path, json.to_string()).unwrap();
        let png = tmp.path().join(format!("cozy-{companion}.png"));
        let words = tmp.path().join(format!("cozy-{companion}.tsv"));
        let mut cmd = Command::new(bin());
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd
            .args(["--snapshot", "cozy:0::uu", png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .output()
            .expect("run pocket-ui");
        assert!(out.status.success() && png.exists(), "cozy {companion}: {}", String::from_utf8_lossy(&out.stderr));
        let img = pocket_ui::image::load_image(&png).expect("load cozy snapshot");
        let text = std::fs::read_to_string(&words).unwrap_or_default();
        (img, text)
    };

    let (cat_img, cat_words) = shoot_cozy("cat");
    let (off_img, off_words) = shoot_cozy("off");
    assert!(cat_words.contains("Companion") && cat_words.contains("Cat"), "cat row text: {cat_words}");
    assert!(off_words.contains("Companion") && off_words.contains("Off") && off_words.contains("No pet on your shelves"), "off row text: {off_words}");
    assert_ne!(cat_img.px, off_img.px, "Cat portrait vs Off must change rendered pixels");
}

/// 2. Empty Home screen D-pad navigation reaches "Add games", updates the visual focus and hint bar,
/// activates Add games with A, returns to Starter pack with Left + A, and preserves X and B.
#[test]
fn empty_home_dpad_focuses_add_games_and_preserves_x_and_b() {
    let tmp = tempfile::Builder::new().prefix("pui-p2-home-").tempdir().unwrap();
    let stub = wayland(tmp.path());

    // Empty library: valid es_systems.cfg pointing to an empty ROM directory.
    let empty_roms = tmp.path().join("empty-roms/gb");
    std::fs::create_dir_all(&empty_roms).unwrap();
    let es_cfg = tmp.path().join("es_systems.cfg");
    std::fs::write(
        &es_cfg,
        format!(
            "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>x</command></system></systemList>\n",
            empty_roms.display()
        ),
    )
    .unwrap();

    let run = tmp.path().join("run");
    let data = run.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("settings.json"),
        r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","font":"barlow"}"#,
    )
    .unwrap();
    std::fs::write(run.join("wakealarm"), "+3600").unwrap();
    let log = std::fs::File::create(run.join("ui.log")).unwrap();

    let mut cmd = Command::new(bin());
    cmd.args(["--test-driver", run.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env_remove("POCKETUI_LANG")
        .env("LANG", "en_US.UTF-8")
        .env("POCKETUI_DEVICE", "rg35xx-plus")
        .env("POCKETUI_NAV_PROBE", run.join("nav.txt"))
        .env("POCKETUI_DATA", &data)
        .env("POCKETUI_ES_SYSTEMS", &es_cfg)
        .env("POCKETUI_RTC_ALARM", run.join("wakealarm"))
        .env("POCKETUI_SUSPEND_CMD", "false")
        .env("POCKETUI_POWEROFF_CMD", "true")
        .env("POCKETUI_NO_AUTOSUSPEND", "1")
        .env("POCKETUI_NO_HISTORY", "1")
        .env_remove("SWAYSOCK")
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    if let Some(s) = &stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    let child = cmd.spawn().expect("spawn pocket-ui");
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut guard = KillOnDrop(child);

    let fifo = run.join("ui.in");
    let nav = run.join("nav.txt");
    test_clock::wait_for(|| fifo.exists(), Duration::from_secs(10), "command FIFO created");

    let send_and_read = |guard: &mut KillOnDrop, command: &str| -> String {
        let _ = std::fs::remove_file(&nav);
        let cpath = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        let mut fd = -1;
        test_clock::wait_for(
            || {
                assert!(guard.0.try_wait().unwrap().is_none(), "pocket-ui exited early");
                fd = unsafe { libc::open(cpath.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
                fd >= 0
            },
            Duration::from_secs(5),
            "FIFO reader",
        );
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        writeln!(f, "{command}").unwrap();
        drop(f);
        let mut text = String::new();
        test_clock::wait_for(
            || {
                assert!(guard.0.try_wait().unwrap().is_none(), "pocket-ui exited early");
                text = std::fs::read_to_string(&nav).unwrap_or_default();
                text.ends_with("@end\n")
            },
            Duration::from_secs(10),
            "nav frame record",
        );
        text
    };

    let focus_x = |record: &str| -> Option<i32> {
        record.lines().find_map(|l| {
            let mut p = l.splitn(5, '\t');
            let (x0, _, _, _, label) = (p.next()?, p.next()?, p.next()?, p.next()?, p.next()?);
            (label == "‹nav:focus›").then(|| x0.parse::<i32>().ok()).flatten()
        })
    };
    let where_line = |record: &str| -> String {
        record.lines().find_map(|l| l.strip_prefix("@where\t")).unwrap_or("").to_string()
    };

    // 1. Initial empty Home screen: focus is on the left primary button.
    let f0 = send_and_read(&mut guard, "nav");
    assert!(where_line(&f0).starts_with("shelf:Home"), "expected shelf:Home, got:\n{f0}");
    let x_primary = focus_x(&f0).expect("primary pill focus rect recorded");

    // 2. D-pad Right moves focus onto "Add games" (strictly further right than primary pill).
    let f_right = send_and_read(&mut guard, "nav-after right");
    assert!(where_line(&f_right).starts_with("shelf:Home"), "stay on Home after Right:\n{f_right}");
    let x_add = focus_x(&f_right).expect("Add games pill focus rect recorded");
    assert!(x_add > x_primary, "Right must move focus from primary (x={x_primary}) to Add games (x={x_add}):\n{f_right}");
    assert!(f_right.contains("‹nav:hint›A\tAdd games"), "hint bar must reflect focused Add games button:\n{f_right}");

    // 3. Pressing A while focused on Add games opens the Add games setup page.
    let f_add = send_and_read(&mut guard, "nav-after a");
    assert!(where_line(&f_add).eq_ignore_ascii_case("setup:games"), "A on focused Add games must open setup:games, got:\n{f_add}");

    // 4. B returns to empty Home; Left moves focus back to primary; A opens Starter pack (or Wi-Fi if offline).
    let f_back = send_and_read(&mut guard, "nav-after b");
    assert!(where_line(&f_back).starts_with("shelf:Home"), "B returns to empty Home:\n{f_back}");
    let f_left = send_and_read(&mut guard, "nav-after left");
    assert_eq!(focus_x(&f_left), Some(x_primary), "Left returns focus to primary pill:\n{f_left}");
    let f_primary = send_and_read(&mut guard, "nav-after a");
    let w_primary = where_line(&f_primary).to_ascii_lowercase();
    assert!(
        w_primary.contains("settings:starter") || w_primary.contains("setup:wifi"),
        "A on primary pill must open Starter pack or Wi-Fi, got:\n{f_primary}"
    );

    // 5. B returns to empty Home; X shortcut still opens Add games directly even while primary is focused.
    let _ = send_and_read(&mut guard, "nav-after b");
    let f_x = send_and_read(&mut guard, "nav-after x");
    assert!(where_line(&f_x).eq_ignore_ascii_case("setup:games"), "X shortcut must still open Add games:\n{f_x}");

    // 6. B returns to empty Home; B still enters "looking around" empty shelf.
    let _ = send_and_read(&mut guard, "nav-after b");
    let f_around = send_and_read(&mut guard, "nav-after b");
    assert!(f_around.contains("‹nav:hint›A\tShow the starter pack"), "B must still enter look-around empty shelf:\n{f_around}");
}

/// 2b. Empty Home in Big (Easy) look with PC streaming enabled keeps the starter screen in charge of D-pad,
/// A, X, and B and never launches Moonlight.
#[test]
fn empty_home_big_look_with_streaming_keeps_starter_screen_controls() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::Builder::new().prefix("pui-p2-big-home-").tempdir().unwrap();
    let stub = wayland(tmp.path());

    let empty_roms = tmp.path().join("empty-roms/gb");
    std::fs::create_dir_all(&empty_roms).unwrap();
    let es_cfg = tmp.path().join("es_systems.cfg");
    std::fs::write(
        &es_cfg,
        format!(
            "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>x</command></system></systemList>\n",
            empty_roms.display()
        ),
    )
    .unwrap();

    let moonlight_ran = tmp.path().join("moonlight.ran");
    let fake_moonlight = tmp.path().join("fake-moonlight.sh");
    std::fs::write(&fake_moonlight, format!("#!/bin/sh\necho ran > {}\nexit 0\n", moonlight_ran.display())).unwrap();
    std::fs::set_permissions(&fake_moonlight, std::fs::Permissions::from_mode(0o755)).unwrap();

    let run = tmp.path().join("run");
    let data = run.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("settings.json"),
        r#"{"onboarded":true,"seen_version":"9.9.9","theme":"big","streaming_on_home":true,"font":"barlow"}"#,
    )
    .unwrap();
    std::fs::write(run.join("wakealarm"), "+3600").unwrap();
    let log = std::fs::File::create(run.join("ui.log")).unwrap();

    let mut cmd = Command::new(bin());
    cmd.args(["--test-driver", run.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_MOONLIGHT", &fake_moonlight)
        .env_remove("POCKETUI_LANG")
        .env("LANG", "en_US.UTF-8")
        .env("POCKETUI_DEVICE", "rg35xx-plus")
        .env("POCKETUI_NAV_PROBE", run.join("nav.txt"))
        .env("POCKETUI_DATA", &data)
        .env("POCKETUI_ES_SYSTEMS", &es_cfg)
        .env("POCKETUI_RTC_ALARM", run.join("wakealarm"))
        .env("POCKETUI_SUSPEND_CMD", "false")
        .env("POCKETUI_POWEROFF_CMD", "true")
        .env("POCKETUI_NO_AUTOSUSPEND", "1")
        .env("POCKETUI_NO_HISTORY", "1")
        .env_remove("SWAYSOCK")
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    if let Some(s) = &stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    let child = cmd.spawn().expect("spawn pocket-ui");
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut guard = KillOnDrop(child);

    let fifo = run.join("ui.in");
    let nav = run.join("nav.txt");
    test_clock::wait_for(|| fifo.exists(), Duration::from_secs(10), "command FIFO created");

    let send_and_read = |guard: &mut KillOnDrop, command: &str| -> String {
        let _ = std::fs::remove_file(&nav);
        let cpath = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        let mut fd = -1;
        test_clock::wait_for(
            || {
                assert!(guard.0.try_wait().unwrap().is_none(), "pocket-ui exited early");
                fd = unsafe { libc::open(cpath.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
                fd >= 0
            },
            Duration::from_secs(5),
            "FIFO reader",
        );
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        writeln!(f, "{command}").unwrap();
        drop(f);
        let mut text = String::new();
        test_clock::wait_for(
            || {
                assert!(guard.0.try_wait().unwrap().is_none(), "pocket-ui exited early");
                text = std::fs::read_to_string(&nav).unwrap_or_default();
                text.ends_with("@end\n")
            },
            Duration::from_secs(10),
            "nav frame record",
        );
        text
    };
    let focus_x = |record: &str| -> Option<i32> {
        record.lines().find_map(|l| {
            let mut p = l.splitn(5, '\t');
            let (x0, _, _, _, label) = (p.next()?, p.next()?, p.next()?, p.next()?, p.next()?);
            (label == "‹nav:focus›").then(|| x0.parse::<i32>().ok()).flatten()
        })
    };
    let where_line = |record: &str| -> String {
        record.lines().find_map(|l| l.strip_prefix("@where\t")).unwrap_or("").to_string()
    };

    let f0 = send_and_read(&mut guard, "nav");
    assert!(where_line(&f0).starts_with("shelf:Home"), "expected shelf:Home, got:\n{f0}");
    let x_primary = focus_x(&f0).expect("primary pill focus rect recorded");

    let f_right = send_and_read(&mut guard, "nav-after right");
    let x_add = focus_x(&f_right).expect("Add games pill focus rect recorded");
    assert!(x_add > x_primary, "Right in Big look must move starter focus to Add games:\n{f_right}");

    let f_add = send_and_read(&mut guard, "nav-after a");
    assert!(where_line(&f_add).eq_ignore_ascii_case("setup:games"), "A on Add games in Big look must open setup:games, got:\n{f_add}");
    assert!(!moonlight_ran.exists(), "A on starter screen must never start PC streaming");

    let _ = send_and_read(&mut guard, "nav-after b");
    let f_left = send_and_read(&mut guard, "nav-after left");
    assert_eq!(focus_x(&f_left), Some(x_primary), "Left returns focus to primary pill in Big look:\n{f_left}");
    let f_primary = send_and_read(&mut guard, "nav-after a");
    let w_primary = where_line(&f_primary).to_ascii_lowercase();
    assert!(
        w_primary.contains("settings:starter") || w_primary.contains("setup:wifi"),
        "A on primary pill in Big look must open Starter pack or Wi-Fi, got:\n{f_primary}"
    );
    assert!(!moonlight_ran.exists(), "A on primary starter pill must never start PC streaming");
}

/// 3. Real binary snapshots of empty Home and First-Time Setup must strictly grow hint-bar labels in Large text
/// without overlaps or edge clipping across Barlow & Retro and 640x480..1920x1080.
#[test]
fn empty_home_and_setup_hint_bar_grows_in_large_text() {
    let tmp = tempfile::Builder::new().prefix("pui-p2-hints-").tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());

    let parse_findings = |path: &Path| -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(['O', 'E', 'V']) && line.as_bytes().get(1) == Some(&b'\t'))
            .map(str::to_string)
            .collect()
    };
    let parse_nav_rects = |path: &Path| -> Vec<(i32, i32, i32, i32, String)> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut p = line.splitn(5, '\t');
                let (x0, y0, x1, y1, s) = (p.next()?, p.next()?, p.next()?, p.next()?, p.next()?);
                Some((x0.parse().ok()?, y0.parse().ok()?, x1.parse().ok()?, y1.parse().ok()?, s.to_string()))
            })
            .collect()
    };

    let hint_labels = |rects: &[(i32, i32, i32, i32, String)]| -> Vec<(String, i32)> {
        let band = rects.iter().find(|r| r.4.starts_with("‹hints")).expect("‹hints› band missing");
        rects
            .iter()
            .filter(|r| !r.4.starts_with('‹') && r.4.chars().filter(|c| c.is_alphabetic()).count() >= 2 && r.1 >= band.1 && r.3 <= band.3)
            .map(|r| (r.4.clone(), r.3 - r.1))
            .collect()
    };

    let configs = [
        ("barlow", "departure", "640x480"),
        ("retro", "departure", "640x480"),
        ("retro", "pixelify", "640x480"),
        ("barlow", "departure", "1024x768"),
        ("retro", "departure", "1024x768"),
        ("retro", "pixelify", "1024x768"),
        ("barlow", "departure", "1920x1080"),
        ("retro", "departure", "1920x1080"),
        ("retro", "pixelify", "1920x1080"),
    ];
    let states = ["starter-home", "starter-home:wifi-off", "starter-home:around", "setup:first", "setup:first-games"];
    let mut faults = Vec::new();

    for (ci, (font, letters, res)) in configs.iter().enumerate() {
        for (si, state) in states.iter().enumerate() {
            let mut results = Vec::new();
            for text_size in ["normal", "large"] {
                let data = tmp.path().join(format!("d-{ci}-{si}-{text_size}"));
                copy_dir(&tmp.path().join("data"), &data);
                let sp = data.join("settings.json");
                let mut json: serde_json::Value = std::fs::read_to_string(&sp).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}));
                json["onboarded"] = serde_json::json!(true);
                json["font"] = serde_json::json!(font);
                json["retro_letters"] = serde_json::json!(letters);
                json["text_size"] = serde_json::json!(text_size);
                std::fs::write(&sp, json.to_string()).unwrap();

                let png = tmp.path().join(format!("s-{ci}-{si}-{text_size}.png"));
                let boxes = tmp.path().join(format!("b-{ci}-{si}-{text_size}.tsv"));
                let nav = tmp.path().join(format!("n-{ci}-{si}-{text_size}.tsv"));
                let mut cmd = Command::new(bin());
                if let Some(s) = &stub {
                    cmd.env("WAYLAND_DISPLAY", &s.path);
                }
                let out = cmd
                    .args(["--snapshot", state, png.to_str().unwrap()])
                    .env("POCKETUI_MOCK", "1")
                    .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                    .env("POCKETUI_LANG", "en")
                    .env("POCKETUI_RETRO_LETTERS", letters)
                    .env("POCKETUI_SNAPSHOT_SIZE", res)
                    .env("POCKETUI_TEXT_BOXES", &boxes)
                    .env("POCKETUI_NAV_PROBE", &nav)
                    .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                    .env("POCKETUI_DATA", &data)
                    .output()
                    .expect("run pocket-ui");
                assert!(out.status.success() && png.exists(), "{font}/{letters} {res} {state} {text_size}: {}", String::from_utf8_lossy(&out.stderr));
                let findings = parse_findings(&boxes);
                if !findings.is_empty() {
                    faults.push(format!("{font}/{letters} {res} {state} {text_size}: layout findings {findings:?}"));
                }
                let rects = parse_nav_rects(&nav);
                results.push(hint_labels(&rects));
            }
            let (norm, large) = (&results[0], &results[1]);
            let matched: Vec<(&str, i32, i32)> = norm
                .iter()
                .filter_map(|(s, nh)| large.iter().find(|(ls, _)| ls == s).map(|(_, lh)| (s.as_str(), *nh, *lh)))
                .collect();
            if matched.is_empty() {
                faults.push(format!("{font}/{letters} {res} {state}: no matched hint labels between Normal {norm:?} and Large {large:?}"));
            } else if !matched.iter().all(|&(_, nh, lh)| lh > nh) {
                faults.push(format!("{font}/{letters} {res} {state}: hint labels did not strictly grow in Large: {matched:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{} empty-home/setup Large hint-bar faults:\n{}", faults.len(), faults.join("\n"));
}

/// 4. Real binary pause deck snapshots on 720x540 (scaled to 1280x960 logical) and 1920x1080 (native) confirm
/// that the painted Continue pill lives in logical canvas coordinates, which panel-pixel touch math cannot hit on 720x540.
#[test]
fn dual_screen_second_pause_continue_pill_maps_from_small_and_large_panels() {
    let tmp = tempfile::Builder::new().prefix("pui-p2-dual-").tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());

    for panel in [(720u32, 540u32), (1920u32, 1080u32)] {
        let png = tmp.path().join(format!("second-{}x{}.png", panel.0, panel.1));
        let mut cmd = Command::new(bin());
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd
            .args(["--snapshot", "second:pause:snes:chrono", png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", panel.0, panel.1))
            .env("POCKETUI_SHARES", "1")
            .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
            .env("POCKETUI_DATA", tmp.path().join("data"))
            .output()
            .expect("run pocket-ui");
        assert!(out.status.success() && png.exists(), "second:pause {panel:?}: {}", String::from_utf8_lossy(&out.stderr));

        let stdout = String::from_utf8_lossy(&out.stdout);
        let pill = stdout
            .lines()
            .find_map(|line| {
                let rest = line.strip_prefix("share pause-continue ")?;
                let field = |k: &str| -> Option<i32> {
                    rest.split_whitespace().find_map(|tok| tok.strip_prefix(k)?.parse().ok())
                };
                Some((field("x=")?, field("y=")?, field("w=")?, field("h=")?))
            })
            .unwrap_or_else(|| panic!("pause-continue share missing in stdout:\n{stdout}"));

        let logical = pocket_ui::scaled_layout::logical_size(panel);
        let norm = ((pill.0 as f32 + pill.2 as f32 * 0.5) / logical.0 as f32, (pill.1 as f32 + pill.3 as f32 * 0.5) / logical.1 as f32);
        let (lx, ly) = pocket_ui::touch::to_px(norm, logical.0, logical.1);
        assert!(
            (lx as i32) >= pill.0 && (lx as i32) < pill.0 + pill.2 && (ly as i32) >= pill.1 && (ly as i32) < pill.1 + pill.3,
            "panel {panel:?} logical {logical:?}: logical touch ({lx},{ly}) must hit pill {pill:?}"
        );
        if panel == (720, 540) {
            let (px, py) = pocket_ui::touch::to_px(norm, panel.0, panel.1);
            assert!(
                !((px as i32) >= pill.0 && (px as i32) < pill.0 + pill.2 && (py as i32) >= pill.1 && (py as i32) < pill.1 + pill.3),
                "720x540 regression guard: raw panel-pixel touch ({px},{py}) would miss logical pill {pill:?}"
            );
        }
    }
}
