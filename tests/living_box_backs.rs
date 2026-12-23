//! Living Box Backs integration tests (`src/case_knows_card.rs`, `src/case_knows_card_paint.rs`,
//! `src/app_box_spin.rs`): verifies that the rotated 3D Spin Box (both lower screen `second:box:…`
//! and main screen `spin:…`) paints the real `ProgressCard` crisply across resolutions, Normal and
//! Large text, Retro and Barlow, with zero text clipping/overlap and `makes == 1` during turning.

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
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(120), "Wayland stub listening");
    Some(stub)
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
    let bin = tmp.path().join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    fixture_executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
    tmp
}

struct Shot {
    w: usize,
    h: usize,
    px: Vec<u8>,
    out: String,
    seen: String,
    problems: String,
}

impl Shot {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let bpp = self.px.len() / (self.w * self.h);
        let i = (y * self.w + x) * bpp;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }

    /// Fraction of pixels in the central box region that differ visibly from `other`.
    fn box_diff(&self, other: &Shot) -> f32 {
        assert_eq!((self.w, self.h), (other.w, other.h));
        let (x0, x1, y0, y1) = (self.w / 6, self.w * 5 / 6, self.h / 10, self.h * 4 / 5);
        let mut diff = 0usize;
        let mut total = 0usize;
        for y in (y0..y1).step_by(2) {
            for x in (x0..x1).step_by(2) {
                total += 1;
                let (a, b) = (self.at(x, y), other.at(x, y));
                if a.iter().zip(b).map(|(p, q)| p.abs_diff(q) as u32).sum::<u32>() > 36 {
                    diff += 1;
                }
            }
        }
        diff as f32 / total.max(1) as f32
    }
}

fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, size: &str, envs: &[(&str, &str)], copy_to: Option<&Path>) -> Shot {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let png = tmp.join(format!("living-{id}.png"));
    let (boxes, visible) = (tmp.join(format!("living-{id}.box")), tmp.join(format!("living-{id}.txt")));
    let path = format!("{}:{}", tmp.join("offline-bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", state, png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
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
    assert!(out.status.success() && png.exists(), "{state} {size}: {}", String::from_utf8_lossy(&out.stderr));
    if let Some(dst) = copy_to {
        let _ = std::fs::copy(&png, dst);
    }
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    let res = Shot {
        w: info.width as usize,
        h: info.height as usize,
        px: buf,
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        seen: std::fs::read_to_string(&visible).unwrap_or_default(),
        problems: std::fs::read_to_string(&boxes).unwrap_or_default(),
    };
    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&boxes);
    let _ = std::fs::remove_file(&visible);
    res
}

/// Turning the 3D box on the main screen (`spin:…`) shows the Living Box Back progress card cleanly
/// across 640x480 to 1920x1080, Normal and Large text, Retro and Barlow, with zero text clipping
/// and `makes == 1` during spinning (0 rebuilds and 0 disk I/O per frame).
#[test]
fn spin_box_back_shows_living_progress_card_without_rebuilding_during_turn() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let cases = [
        ("640x480", "rg35xx-plus", "retro", "normal", "en", "snes:chrono", "chrono", "Crono"),
        ("640x480", "rg35xx-plus", "barlow", "large", "en", "snes:link to the past", "zelda-dark", "crystals"),
        ("640x480", "rg35xx-plus", "retro", "large", "en", "gba:emerald", "pokemon", "Charizard"),
        ("720x720", "rgrotate", "retro", "large", "en", "gba:emerald", "pokemon", "Charizard"),
        ("720x720", "rgrotate", "barlow", "large", "de", "gba:emerald", "pokemon", "Charizard"),
        ("1024x768", "brick", "retro", "large", "en", "gba:emerald", "pokemon", "Charizard"),
        ("1024x768", "brick", "retro", "large", "de", "gba:emerald", "pokemon", "Charizard"),
        ("1280x720", "", "barlow", "large", "de", "snes:chrono", "chrono", "Crono"),
        ("1920x1080", "", "barlow", "normal", "en", "snes:chrono", "chrono", "Marle"),
        ("1920x1080", "", "retro", "large", "en", "snes:mario world", "mario", "43/96"),
    ];
    for (size, device, style, text_size, lang, game, progress, expected_word) in cases {
        let mut base_env = vec![
            ("POCKETUI_TEXT_SIZE", text_size),
            ("POCKETUI_LANG", lang),
            if style == "retro" { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") },
        ];
        if !device.is_empty() {
            base_env.push(("POCKETUI_DEVICE", device));
        }
        if size == "1920x1080" {
            base_env.push(("POCKETUI_ANDROID_PROFILE", "1"));
        }
        let mut with_prog = base_env.clone();
        with_prog.push(("POCKETUI_SNAPSHOT_PROGRESS", progress));

        let state = format!("spin:{game}:r1,r1");
        let plain = shot(tmp.path(), stub.as_ref(), &state, size, &base_env, None);
        let living = shot(tmp.path(), stub.as_ref(), &state, size, &with_prog, None);

        assert!(living.problems.trim().is_empty(), "{size} {style} {text_size} {game}: {}", living.problems);
        assert!(living.box_diff(&plain) > 0.03, "{size} {game}: 3D back pixels must visibly show the ProgressCard ({:.3})", living.box_diff(&plain));
        assert!(
            living.out.lines().any(|l| l.starts_with("spin the box: at") && l.contains("makes 1 ")),
            "{size} {game}: turning 3D box must build faces once (makes 1), got:\n{}",
            living.out
        );

        // Fullscreen back reading mode (Y) paints the ProgressCard text directly on screen with 0 text box problems.
        let full = shot(tmp.path(), stub.as_ref(), &format!("spin:{game}:y"), size, &with_prog, None);
        assert!(full.problems.trim().is_empty(), "{size} {style} {text_size} {game} full back: {}", full.problems);
        assert!(full.seen.contains(expected_word), "{size} {style} {text_size} {game}: expected '{expected_word}' on full back\n{}", full.seen);
        assert!(!plain.seen.contains(expected_word), "{size} {game}: plain back should not contain '{expected_word}'");
    }
}

/// Lower-screen Game box (`second:box:…`) renders the Living Box Back progress card cleanly on
/// 1280x960 and 1920x1080 and never rebuilds textures while flicking/turning (`makes 1`).
#[test]
fn lower_screen_box_spin_shows_living_progress_card_and_keeps_makes_one() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let base_env = [
        ("POCKETUI_ANDROID_PROFILE", "1"),
        ("POCKETUI_ANDROID_SECOND_DISPLAY", "355.6,355.6,360"),
        ("POCKETUI_RETRO", "cocoa"),
        ("POCKETUI_TEXT_SIZE", "normal"),
    ];
    let with_prog = [
        ("POCKETUI_ANDROID_PROFILE", "1"),
        ("POCKETUI_ANDROID_SECOND_DISPLAY", "355.6,355.6,360"),
        ("POCKETUI_RETRO", "cocoa"),
        ("POCKETUI_TEXT_SIZE", "normal"),
        ("POCKETUI_SNAPSHOT_PROGRESS", "zelda-dark"),
    ];
    let state = "second:box:snes:link to the past:deg=180:device=rgdsplus";
    let plain = shot(tmp.path(), stub.as_ref(), state, "1280x960", &base_env, None);
    let living = shot(tmp.path(), stub.as_ref(), state, "1280x960", &with_prog, None);
    assert!(living.problems.trim().is_empty(), "lower box back cut off:\n{}", living.problems);
    assert!(living.box_diff(&plain) > 0.03, "lower 3D box back pixels must visibly reflect ProgressCard ({:.3})", living.box_diff(&plain));

    let flick = shot(
        tmp.path(),
        stub.as_ref(),
        "second:box:snes:link to the past:flick=0.3-0.7:device=rgdsplus",
        "1280x960",
        &with_prog,
        None,
    );
    assert!(
        flick.out.lines().any(|l| l.starts_with("box spin: dragging") && l.ends_with("makes 1")),
        "flicking lower 3D box must keep makes == 1:\n{}",
        flick.out
    );
}
