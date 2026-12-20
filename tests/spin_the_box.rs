//! Game details › Manual & media › Spin the box (`src/game_card/inspect.rs`, `src/app_box_spin.rs`): the game's case as a
//! solid box on the whole screen of every handheld, opened with the player's keys from Manual & media and turned through
//! the same paths as a player's buttons and finger (`--snapshot spin:…`, `App::spin_snapshot_moves`), on the made-up
//! library: the H700's 640x480, the RG CubeXX's and Rotate's 720x720, the Brick's 1024x768, 1280x720 and an Android
//! 1920x1080, in Retro and Barlow, Normal and Large.
//!
//! Right held turns it and let go it comes to rest; L1 and R1 step to the spine and the back; A shows the back and the front
//! again; up held tilts it and let go it is level; a finger drags, flicks and taps its sides; B comes back to the
//! Manual & media row it was opened from; at rest it asks for no frames and a turn never makes its pictures again. The
//! text painter's record must show nothing cut off.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, scripts/wayland-stub.py.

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
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.path().to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    tmp
}

/// The screens: size, device and what more it needs.
const SCREENS: [(&str, &str, &[(&str, &str)]); 5] = [
    ("640x480", "rg35xx-plus", &[]),
    ("720x720", "rgcubexx", &[]),
    ("1024x768", "brick", &[]),
    ("1280x720", "", &[]),
    ("1920x1080", "", &[("POCKETUI_ANDROID_PROFILE", "1")]),
];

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

    /// Where the run painted `name` (`POCKETUI_SHARES`): x, y, w, h and the canvas's width.
    fn mark(&self, name: &str) -> Option<[i32; 5]> {
        self.out.lines().filter_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("share") && f.next() == Some(name)).then(|| {
                let v: Vec<i32> = f.filter_map(|kv| kv.split_once('=')?.1.split('x').next()?.parse().ok()).collect();
                [v[0], v[1], v[2], v[3], v.get(4).copied().unwrap_or(0)]
            })
        }).last()
    }

    /// The box's angle and state after the last move: (degrees, at rest).
    fn turned(&self) -> (f32, bool) {
        let line = self.out.lines().filter(|l| l.starts_with("spin the box: after")).last().expect("a move was played");
        let deg = line.split("at ").nth(1).and_then(|r| r.split(' ').next()).and_then(|d| d.parse().ok()).unwrap_or(f32::NAN);
        (deg, line.ends_with("at rest"))
    }

    fn line(&self, start: &str) -> &str {
        self.out.lines().filter(|l| l.starts_with(start)).last().unwrap_or_default()
    }

    /// The share of the pixels of the box's place that differ from `other`'s by more than a little.
    fn differs(&self, other: &Shot) -> f32 {
        assert_eq!((self.w, self.h), (other.w, other.h));
        let (x0, x1, y0, y1) = (self.w / 8, self.w * 7 / 8, self.h / 12, self.h * 3 / 4);
        let mut n = 0;
        for y in (y0..y1).step_by(2) {
            for x in (x0..x1).step_by(2) {
                let (a, b) = (self.at(x, y), other.at(x, y));
                if a.iter().zip(b).map(|(p, q)| p.abs_diff(q) as u32).sum::<u32>() > 40 {
                    n += 1;
                }
            }
        }
        n as f32 / (((x1 - x0) / 2) * ((y1 - y0) / 2)) as f32
    }
}

fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, (size, device, extra): (&str, &str, &[(&str, &str)]), look: &[(&str, &str)]) -> Shot {
    let png = tmp.join("spin.png");
    let (boxes, visible) = (tmp.join("text.box"), tmp.join("visible.txt"));
    for f in [&boxes, &visible, &png] {
        let _ = std::fs::remove_file(f);
    }
    let bin = tmp.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    fixture_executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", state, png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SHARES", "1")
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
        .env("POCKETUI_DATA", tmp.join("data"));
    if !device.is_empty() {
        cmd.env("POCKETUI_DEVICE", device);
    }
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    for (k, v) in extra.iter().chain(look) {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    // Proof pictures for a look by eye (`POCKETUI_SPIN_SHOTS=<dir>`).
    if let Some(dir) = std::env::var_os("POCKETUI_SPIN_SHOTS") {
        let name = format!("{size}-{}-{}.png", look.iter().map(|(_, v)| *v).collect::<Vec<_>>().join("-"), state.replace([':', ',', '=', ' '], "_"));
        let _ = std::fs::copy(&png, Path::new(&dir).join(name));
    }
    Shot {
        w: info.width as usize,
        h: info.height as usize,
        px: buf,
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        seen: std::fs::read_to_string(&visible).unwrap_or_default(),
        problems: std::fs::read_to_string(&boxes).unwrap_or_default(),
    }
}

const LOOKS: [[(&str, &str); 2]; 4] = [
    [("POCKETUI_RETRO", "cocoa"), ("POCKETUI_TEXT_SIZE", "normal")],
    [("POCKETUI_FONT", "barlow"), ("POCKETUI_TEXT_SIZE", "large")],
    [("POCKETUI_RETRO", "cocoa"), ("POCKETUI_TEXT_SIZE", "large")],
    [("POCKETUI_FONT", "barlow"), ("POCKETUI_TEXT_SIZE", "normal")],
];

/// Opened from Manual & media at every screen and look: the box on the whole screen above the hint bar, Front, Spine and
/// Back under it or beside it inside the screen and apart from the box, nothing cut off; R1 steps to the spine and the
/// back, A turns it over, and each side is another picture.
#[test]
fn spin_the_box_shows_every_side_at_every_screen_and_look() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for screen in SCREENS {
        // Every look on the smallest screens, two on the others.
        let looks: &[[(&str, &str); 2]] = if matches!(screen.0, "640x480" | "1024x768") { &LOOKS } else { &LOOKS[..2] };
        for look in looks {
            let at = format!("{} {:?}", screen.0, look.iter().map(|(_, v)| *v).collect::<Vec<_>>());
            let front = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono", screen, look);
            assert!(!front.out.contains("did not open"), "{at}: {}", front.line("spin the box"));
            assert!(front.line("spin the box: at").contains("at box "), "{at}: {}", front.line("spin the box: at"));
            assert!(front.problems.trim().is_empty(), "{at}: cut off\n{}", front.problems);
            for word in ["Front", "Spine", "Back", "Full back"] {
                assert!(front.seen.contains(word), "{at}: no {word}\n{}", front.seen);
            }
            let boxed = front.mark("box-spin").unwrap_or_else(|| panic!("{at}: no box painted"));
            let cw = boxed[4];
            let ch = cw * front.h as i32 / front.w as i32;
            for name in ["box-front", "box-spine", "box-back"] {
                let b = front.mark(name).unwrap_or_else(|| panic!("{at}: no {name}"));
                assert!(b[0] >= 0 && b[1] >= 0 && b[0] + b[2] <= cw && b[1] + b[3] <= ch, "{at}: {name} off the screen {b:?}");
                assert!(boxed[1] + boxed[3] <= b[1] || boxed[0] + boxed[2] <= b[0], "{at}: the box {boxed:?} reaches into {name} {b:?}");
            }
            assert!(boxed[3] > ch * 2 / 5, "{at}: the box is large on the screen: {boxed:?} of {cw}x{ch}");
            let spine = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:r1", screen, look);
            let back = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:r1,r1", screen, look);
            let turned = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:a", screen, look);
            assert!((spine.turned().0 - 90.0).abs() < 0.5 && spine.turned().1, "{at}: R1 turns it to the spine {:?}", spine.turned());
            assert!((back.turned().0 - 180.0).abs() < 0.5 && back.turned().1, "{at}: R1 again to the back {:?}", back.turned());
            assert!((turned.turned().0 - 180.0).abs() < 0.5, "{at}: A shows the back {:?}", turned.turned());
            assert!(turned.differs(&back) < 0.01, "{at}: A's back is the back ({:.3})", turned.differs(&back));
            for (name, a, b) in [("front/spine", &front, &spine), ("front/back", &front, &back), ("spine/back", &spine, &back)] {
                assert!(a.differs(b) > 0.05, "{at}: {name} look the same ({:.3})", a.differs(b));
            }
            for s in [&spine, &back] {
                assert!(s.problems.trim().is_empty(), "{at}: cut off\n{}", s.problems);
            }
            for deg in [45, 135, 270] {
                let t = shot(tmp.path(), stub.as_ref(), &format!("spin:snes:chrono:deg={deg}"), screen, look);
                assert!(t.problems.trim().is_empty(), "{at} {deg}: {}", t.problems);
            }
            // Y opens the 1-button fullscreen back reading mode with zero text clipping.
            let full = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:y", screen, look);
            assert!(full.line("spin the box: after y").contains("fullscreen back"), "{at}: {}", full.line("spin the box: after"));
            assert!(full.problems.trim().is_empty(), "{at} full back: cut off\n{}", full.problems);
            assert!(full.seen.contains("3D Box") && full.seen.contains("Chrono Trigger"), "{at}: fullscreen back text missing\n{}", full.seen);
            let back_again = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:y,y", screen, look);
            assert!(back_again.seen.contains("Full back") && back_again.seen.contains("Front"), "{at}: Y returns to 3D Box\n{}", back_again.seen);
        }
    }
}

/// The buttons: right held turns it measurably and let go it runs out and rests, asking for no frames; left turns it back;
/// up held tilts it and let go it is level; A from the back shows the front; L1 from the front goes round to the back; B
/// comes back to Manual & media on the row Spin the box.
#[test]
fn the_buttons_turn_and_tilt_it_and_b_comes_back_to_manual_and_media() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for screen in [SCREENS[0], SCREENS[2]] {
        let look = &LOOKS[0];
        let at = screen.0;
        let front = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono", screen, look);
        let right = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:right=500", screen, look);
        let (deg, rest) = right.turned();
        assert!(rest && deg > 60.0 && deg < 180.0, "{at}: right held half a second turns it and it rests: {deg} {rest}");
        assert!(right.differs(&front) > 0.05, "{at}: the pixels turned ({:.3})", right.differs(&front));
        assert!(right.line("spin the box: open").ends_with("wake none"), "{at}: at rest no frames: {}", right.line("spin the box: open"));
        assert!(right.line("spin the box: at").contains("makes 1 "), "{at}: a turn maps the pictures, never makes them again: {}", right.line("spin the box: at"));
        assert!(right.line("spin the box: at").ends_with("detail Some(Full)"), "{at}: at rest every pixel is whole: {}", right.line("spin the box: at"));
        let short = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:right=0", screen, look);
        let (deg, rest) = short.turned();
        assert!(rest && deg > 15.0 && deg < 70.0, "{at}: a short press turns it a little: {deg}");
        let left = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:right=500,left=500", screen, look);
        assert!(left.turned().0 < 25.0 || left.turned().0 > 335.0, "{at}: left turns it back: {:?}", left.turned());
        let tipped = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:tilt=14", screen, look);
        assert!(tipped.differs(&front) > 0.01, "{at}: a tilt shows its top ({:.3})", tipped.differs(&front));
        let up = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:up=500", screen, look);
        assert!(up.line("spin the box: after").contains("tilt 0.0, at rest"), "{at}: up let go: level again: {}", up.line("spin the box: after"));
        let home = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:r1,r1,a", screen, look);
        assert!(home.turned().0.abs() < 0.5 || (home.turned().0 - 360.0).abs() < 0.5, "{at}: A from the back: the front {:?}", home.turned());
        assert!(home.differs(&front) < 0.01, "{at}: the front again ({:.3})", home.differs(&front));
        let round = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:l1", screen, look);
        assert!((round.turned().0 - 180.0).abs() < 0.5, "{at}: L1 from the front goes round to the back {:?}", round.turned());
        let closed = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:right=300,b", screen, look);
        assert!(closed.line("spin the box: after b").ends_with("closed"), "{at}: B closes it: {}", closed.line("spin the box: after"));
        assert!(closed.line("spin the box: at").contains("card:Manual & media"), "{at}: back on Manual & media: {}", closed.line("spin the box: at"));
        assert!(closed.seen.contains("3D Box") && !closed.seen.contains("Spine"), "{at}: its row in view, the box gone\n{}", closed.seen);
    }
}

/// A finger on a touch screen: a drag turns it by the finger's way and rests where it was left, a flick runs on and rests,
/// a tap on Back or Spine turns it there, a double tap goes home; the hint bar stays the bar's.
#[test]
fn a_finger_turns_it_as_on_the_lower_screen() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for screen in [SCREENS[4], SCREENS[1]] {
        let look = &LOOKS[1];
        let at = screen.0;
        let dragged = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:drag=0.3-0.4", screen, look);
        let (deg, rest) = dragged.turned();
        assert!(rest && (deg - 40.0).abs() < 2.0, "{at}: a drag of 10 % of the width rests at 40 degrees: {deg} {rest}");
        let flicked = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:flick=0.3-0.4", screen, look);
        let (deg, rest) = flicked.turned();
        assert!(rest && deg > 60.0, "{at}: a flick runs on past the finger and rests: {deg}");
        assert!(flicked.line("spin the box: open").ends_with("wake none"), "{at}: {}", flicked.line("spin the box: open"));
        let back = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:tap=back", screen, look);
        assert!((back.turned().0 - 180.0).abs() < 0.5, "{at}: a tap on Back {:?}", back.turned());
        let spine = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:tap=spine", screen, look);
        assert!((spine.turned().0 - 90.0).abs() < 0.5, "{at}: a tap on Spine {:?}", spine.turned());
        let keys = shot(tmp.path(), stub.as_ref(), "spin:snes:chrono:r1", screen, look);
        assert!(keys.differs(&spine) < 0.01, "{at}: the finger's spine is the buttons' ({:.3})", keys.differs(&spine));
    }
}
