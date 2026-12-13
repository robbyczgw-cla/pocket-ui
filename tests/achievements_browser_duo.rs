//! End-to-end visual, text-box, and dual-screen integration tests for the per-game RetroAchievements browser
//! (`src/trophy_browser.rs`, `src/app_achievements.rs`) and the optional dual-screen lower trophy panel
//! (`src/app_console_deck.rs`, `src/app_second_screen.rs`).

#[path = "common/executable.rs"]
mod fixture_executable;

use std::path::{Path, PathBuf};
use std::process::Command;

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
    let path = tmp.join("wayland-stub");
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let mut stub = Stub { path, child };
    let until = std::time::Instant::now() + test_clock::timeout(std::time::Duration::from_secs(120));
    while std::time::Instant::now() < until {
        if stub.path.exists() {
            return Some(stub);
        }
        assert!(stub.child.try_wait().unwrap().is_none(), "scripts/wayland-stub.py exited at start-up");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("scripts/wayland-stub.py didn't start");
}

fn library() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let status = Command::new("python3")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.path().to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    tmp
}

struct Shot {
    visible: String,
    problems: String,
    stdout: String,
    w: usize,
    h: usize,
    px: Vec<u8>,
    png_bytes: Vec<u8>,
}

fn dump_proof(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("POCKETUI_DUMP_PROOFS") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(name), bytes);
    }
}

fn render(tmp: &Path, stub: Option<&Stub>, state: &str, lang: &str, size: &str, envs: &[(&str, &str)]) -> Shot {
    let png = tmp.join("shot.png");
    let boxes = tmp.join("text.box");
    let visible = tmp.join("visible.txt");
    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&boxes);
    let _ = std::fs::remove_file(&visible);

    let bin = tmp.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let curl = bin.join("curl");
    fixture_executable::publish(&curl, "#!/bin/sh\nexit 7\n").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", state, png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
        .env("POCKETUI_DATA", tmp.join("data"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success() && png.exists(),
        "{state} ({size}): {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let png_bytes = std::fs::read(&png).unwrap();
    let mut reader = png::Decoder::new(&png_bytes[..]).read_info().unwrap();
    let mut px = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut px).unwrap();
    Shot {
        visible: std::fs::read_to_string(&visible).unwrap_or_default(),
        problems: std::fs::read_to_string(&boxes).unwrap_or_default(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        w: info.width as usize,
        h: info.height as usize,
        px,
        png_bytes,
    }
}

/// Per-game trophy browser renders with zero text overlaps or clipping across all target screens,
/// both Normal & Large text sizes, and both Barlow & Retro fonts.
#[test]
fn trophy_browser_renders_cleanly_across_resolutions_sizes_and_fonts() {
    let tmp = library();
    let stub = wayland(tmp.path());

    let cases = [
        ("trophies:ready", "en", "1920x1080", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], Some("trophies-1920x1080-normal.png")),
        ("trophies:ready", "en", "720x720", &[("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_FONT", "retro")][..], Some("trophies-720x720-large-retro.png")),
        ("trophies:ready", "en", "640x480", &[("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_FONT", "barlow")][..], Some("trophies-640x480-large-barlow.png")),
        ("trophies:ready", "de", "1280x720", &[("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_FONT", "retro")][..], None),
        ("trophies:mastered", "en", "1920x1080", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], None),
        ("trophies:offline", "en", "1280x720", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], None),
        ("trophies:loading", "en", "1280x720", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], None),
        ("trophies:empty", "en", "1280x720", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], None),
        ("trophies:signed-out", "en", "1280x720", &[("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], None),
    ];

    for (state, lang, size, envs, proof_name) in cases {
        let shot = render(tmp.path(), stub.as_ref(), state, lang, size, envs);
        if let Some(name) = proof_name {
            dump_proof(name, &shot.png_bytes);
        }
        assert!(
            shot.problems.trim().is_empty(),
            "{state} {lang} {size} {envs:?}: text-box problems:\n{}",
            shot.problems
        );
        match state {
            "trophies:ready" => {
                assert!(shot.visible.contains("Chrono Lantern"), "{state}: missing title\n{}", shot.visible);
                assert!(shot.visible.contains("Forest Temple Explorer"), "{state}: missing locked trophy\n{}", shot.visible);
            }
            "trophies:mastered" => {
                assert!(shot.visible.contains("Mastered"), "{state}: missing Mastered badge\n{}", shot.visible);
            }
            "trophies:offline" => {
                assert!(shot.visible.contains("Offline, showing cached list"), "{state}: missing offline notice\n{}", shot.visible);
            }
            "trophies:loading" => {
                assert!(shot.visible.contains("Loading achievements"), "{state}: missing loading state\n{}", shot.visible);
            }
            "trophies:empty" => {
                assert!(shot.visible.contains("No achievements for this game"), "{state}: missing empty state\n{}", shot.visible);
            }
            "trophies:signed-out" => {
                assert!(shot.visible.contains("Not signed in"), "{state}: missing signed-out state\n{}", shot.visible);
            }
            _ => {}
        }
    }
}

/// Dual-screen lower achievements panel renders trophies cleanly on 1920x1080 and 1280x960, and falls back
/// automatically to the 3D console desk (never a blank screen) when the selected game has no achievements.
#[test]
fn dual_screen_lower_achievements_panel_and_console_desk_fallback() {
    let tmp = library();
    let stub = wayland(tmp.path());

    for (size, envs, proof_name) in [
        ("1920x1080", &[("POCKETUI_SHARES", "1"), ("POCKETUI_TEXT_SIZE", "normal"), ("POCKETUI_FONT", "barlow")][..], Some("duo-lower-trophies-1920x1080.png")),
        ("1280x960", &[("POCKETUI_SHARES", "1"), ("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_FONT", "retro")][..], None),
    ] {
        let trophies = render(tmp.path(), stub.as_ref(), "second:trophies:gba:advance wars:device=rgdsplus", "en", size, envs);
        if let Some(name) = proof_name {
            dump_proof(name, &trophies.png_bytes);
        }
        assert!(
            trophies.problems.trim().is_empty(),
            "lower trophies {size}: text problems:\n{}",
            trophies.problems
        );
        assert!(
            trophies.stdout.contains("share deck-trophies "),
            "lower trophies {size}: expected deck-trophies share marker\n{}",
            trophies.stdout
        );
        assert!(
            trophies.visible.contains("Advance Wars") && trophies.visible.contains("Forest Temple Explorer"),
            "lower trophies {size}: missing expected trophy content\n{}",
            trophies.visible
        );

        let fallback = render(tmp.path(), stub.as_ref(), "second:trophies-empty:gba:advance wars:device=rgdsplus", "en", size, envs);
        assert!(
            fallback.problems.trim().is_empty(),
            "lower fallback {size}: text problems:\n{}",
            fallback.problems
        );
        assert!(
            !fallback.stdout.contains("share deck-trophies "),
            "lower fallback {size}: must not paint trophy panel for 0-achievement game\n{}",
            fallback.stdout
        );
        assert!(
            fallback.stdout.contains("share deck-console ") && fallback.stdout.contains("share deck-card "),
            "lower fallback {size}: must fall back to 3D console desk\n{}",
            fallback.stdout
        );
        assert_eq!((trophies.w, trophies.h), (fallback.w, fallback.h));
        let diff_bytes = trophies.px.iter().zip(fallback.px.iter()).filter(|(a, b)| a != b).count();
        assert!(
            diff_bytes > 50_000,
            "lower trophies and console desk fallback must render visibly distinct frames ({diff_bytes} bytes differed)"
        );
    }
}
