//! Lower screen: Game box (`src/box_spin.rs`, `src/app_box_spin.rs`, docs/DUAL-SCREEN.md): below the shelf, the selected
//! game's case as a box a finger turns, played through the same touch path a finger takes (`App::box_spin_touch`) on the
//! made-up library, at the Duo's lower panel (1280x960) and a 16:9 one (1920x1080), in Retro and Barlow, Normal and
//! Large. The front, the spine and the back are different pictures; a drag turns the box by the finger's way and a flick
//! comes to rest; a cancelled drag holds nothing; the next game stands front on; the pictures are made once, not per
//! turn; a system or a row that is no game keeps the console desk. The text painter's record must show nothing cut off.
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

/// A made-up cover for Secret of Mana (`covers/snes/<stem>.png`): a sky, a sun and hills, many colours.
fn write_cover(lib: &Path) {
    let path = lib.join("data/covers/snes/Secret of Mana (USA).png");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (w, h) = (420u32, 300u32);
    let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let hill = 200.0 + 30.0 * (x / 40.0).sin();
            let sun = ((x - 300.0).powi(2) + (y - 90.0).powi(2)).sqrt() < 45.0;
            if sun {
                [250, 210, 90]
            } else if y > hill {
                [40, (120.0 + (y - hill) * 0.4) as u8, 60]
            } else {
                [(60.0 + y * 0.3) as u8, (110.0 + y * 0.3) as u8, (200.0 - y * 0.2) as u8]
            }
        })
        .collect();
    e.write_header().unwrap().write_image_data(&data).unwrap();
}

/// The Duo's lower panel and a 16:9 one, with the densities Android reports for them.
const PANELS: [(&str, &str); 2] = [("1280x960", "355.6,355.6,360"), ("1920x1080", "398.0,398.0,400")];

struct Shot {
    w: usize,
    h: usize,
    px: Vec<u8>,
    /// What the run printed: `share` marks and the box's `box spin:` lines.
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

    /// Where the run painted `name` (`POCKETUI_SHARES`): x, y, w, h in the canvas's units.
    fn mark(&self, name: &str) -> Option<[i32; 4]> {
        self.out.lines().find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("share") && f.next() == Some(name)).then(|| {
                let v: Vec<i32> = f.take(4).filter_map(|kv| kv.split_once('=')?.1.parse().ok()).collect();
                [v[0], v[1], v[2], v[3]]
            })
        })
    }

    /// The box's angle and state the run printed after its last move: (degrees, at rest).
    fn turned(&self) -> (f32, bool) {
        let line = self.out.lines().filter(|l| l.starts_with("box spin: after")).last().expect("a move was played");
        let deg = line.split("at ").nth(1).and_then(|r| r.split(' ').next()).and_then(|d| d.parse().ok()).expect("degrees");
        (deg, line.ends_with("at rest"))
    }

    /// The last line about the box's state (`dragging … moving … makes …`).
    fn state(&self) -> &str {
        self.out.lines().filter(|l| l.starts_with("box spin: dragging")).last().unwrap_or_default()
    }

    /// The share of the pixels of the screen's middle (the box's place) that differ from `other`'s by more than a little.
    fn differs(&self, other: &Shot) -> f32 {
        assert_eq!((self.w, self.h), (other.w, other.h));
        let (x0, x1, y0, y1) = (self.w / 6, self.w * 5 / 6, self.h / 12, self.h * 3 / 4);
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

fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, size: &str, envs: &[(&str, &str)]) -> Shot {
    let png = tmp.join("box.png");
    let (boxes, visible) = (tmp.join("text.box"), tmp.join("visible.txt"));
    let _ = std::fs::remove_file(&boxes);
    let _ = std::fs::remove_file(&visible);
    let _ = std::fs::remove_file(&png);
    let bin = tmp.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    fixture_executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", &format!("{state}:device=rgdsplus"), png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SHARES", "1")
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
    assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    // Proof pictures for a look by eye (`POCKETUI_BOX_SHOTS=<dir>`).
    if let Some(dir) = std::env::var_os("POCKETUI_BOX_SHOTS") {
        let name = format!("{}-{size}-{}.png", state.replace([':', ',', '=', ' '], "_"), envs.iter().map(|(_, v)| v.replace([',', '.'], "")).collect::<Vec<_>>().join("_"));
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

fn android(dpi: &str) -> Vec<(&'static str, String)> {
    vec![("POCKETUI_ANDROID_PROFILE", "1".into()), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi.into())]
}

fn envs<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    v.iter().map(|(k, s)| (*k, s.as_str())).collect()
}

/// The box's front, spine and back are different pictures on screen, the buttons turn it there, and every look keeps the
/// buttons inside the screen, apart from the box and readable: at both panels, Retro and Barlow, Normal and Large.
#[test]
fn the_box_below_shows_its_front_spine_and_back_at_every_size_and_look() {
    let tmp = library();
    write_cover(tmp.path());
    let stub = wayland(tmp.path());
    for (size, dpi) in PANELS {
        for (style, text) in [("retro", "normal"), ("barlow", "large"), ("retro", "large"), ("barlow", "normal")] {
            let at = format!("{size} {style} {text}");
            let mut e = android(dpi);
            e.push(if style == "retro" { ("POCKETUI_RETRO", "cocoa".into()) } else { ("POCKETUI_FONT", "barlow".into()) });
            e.push(("POCKETUI_TEXT_SIZE", text.into()));
            let e = envs(&e);
            let front = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono", size, &e);
            let (w, h): (usize, usize) = (size.split_once('x').unwrap().0.parse().unwrap(), size.split_once('x').unwrap().1.parse().unwrap());
            assert_eq!((front.w, front.h), (w, h), "{at}: the panel's picture");
            assert!(front.problems.trim().is_empty(), "{at}: {}", front.problems);
            for word in ["Front", "Spine", "Back"] {
                assert!(front.seen.contains(word), "{at}: no {word} button\n{}", front.seen);
            }
            let boxed = front.mark("box-spin").unwrap_or_else(|| panic!("{at}: no box painted"));
            let buttons: Vec<[i32; 4]> = ["box-front", "box-spine", "box-back"].iter().map(|n| front.mark(n).unwrap_or_else(|| panic!("{at}: no {n}"))).collect();
            let (cw, ch) = (w as i32, h as i32);
            for b in &buttons {
                assert!(b[0] >= 0 && b[1] >= 0 && b[0] + b[2] <= cw && b[1] + b[3] <= ch, "{at}: a button off the screen {b:?}");
                assert!(boxed[1] + boxed[3] <= b[1] || boxed[0] + boxed[2] <= b[0], "{at}: the box {boxed:?} reaches into the buttons {b:?}");
            }
            assert!(boxed[3] > ch * 11 / 20, "{at}: the box is large on the screen: {boxed:?}");
            // The sides are different pictures: the slant shows some of the front, the spine and the back none of it.
            let slant = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:deg=45", size, &e);
            let spine = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:tap=spine", size, &e);
            let back = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:tap=back", size, &e);
            assert!(back.problems.trim().is_empty() && spine.problems.trim().is_empty(), "{at}: {} {}", back.problems, spine.problems);
            assert!((spine.turned().0 - 90.0).abs() < 0.5 && spine.turned().1, "{at}: Spine turns it to 90 degrees: {:?}", spine.turned());
            assert!((back.turned().0 - 180.0).abs() < 0.5 && back.turned().1, "{at}: Back turns it to 180 degrees: {:?}", back.turned());
            for (name, a, b) in [("front/45", &front, &slant), ("front/spine", &front, &spine), ("front/back", &front, &back), ("spine/back", &spine, &back), ("45/spine", &slant, &spine)] {
                assert!(a.differs(b) > 0.08, "{at}: {name} look the same ({:.3})", a.differs(b));
            }
            // Tapping Front from the back turns it home.
            let home = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:tap=back,tap=front", size, &e);
            assert!(home.turned().0.abs() < 0.5 || (home.turned().0 - 360.0).abs() < 0.5, "{at}: Front turns it home {:?}", home.turned());
            assert!(home.differs(&front) < 0.01, "{at}: home looks as the front ({:.3})", home.differs(&front));
            // A game with its cover: the cover's colours on the front, the back laid out as the card's.
            let covered = shot(tmp.path(), stub.as_ref(), "second:box:snes:mana", size, &e);
            let covered_back = shot(tmp.path(), stub.as_ref(), "second:box:snes:mana:tap=back", size, &e);
            let sky = (0..covered.h).flat_map(|y| (0..covered.w).map(move |x| (x, y))).filter(|&(x, y)| {
                let [r, g, b] = covered.at(x, y);
                let (r, g, b) = (r as u32, g as u32, b as u32);
                b > 150 && b > r + 60 && g > 90
            }).count();
            assert!(sky > covered.w * covered.h / 50, "{at}: the cover's sky on the front ({sky} pixels)");
            assert!(covered_back.problems.trim().is_empty() && covered.differs(&covered_back) > 0.08, "{at}: the covered back: {}", covered_back.problems);
            for deg in [45, 90, 135, 225, 300] {
                let turned = shot(tmp.path(), stub.as_ref(), &format!("second:box:snes:mana:deg={deg},tilt=8"), size, &e);
                assert!(turned.problems.trim().is_empty(), "{at} {deg}: {}", turned.problems);
            }
        }
    }
}

/// A drag turns the box by the finger's way and it rests where the finger put it (on the spine when it stops near it); a
/// flick turns on after the lift and comes to rest, asking for no more frames; a cancelled drag (Android's ACTION_CANCEL)
/// holds no drag and no flick; a double tap turns it home; the next game stands front on; the pictures are made once.
#[test]
fn the_finger_turns_the_box_and_it_comes_to_rest() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let (size, dpi) = PANELS[0];
    let e = android(dpi);
    let e = envs(&e);
    // A drag across 22.5 % of the width: half of a half turn, 90 degrees: the spine, as Spine shows it.
    let dragged = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:drag=0.3-0.525", size, &e);
    let (deg, rest) = dragged.turned();
    assert!((deg - 90.0).abs() < 1.0 && rest, "a drag of 22.5 % turns it a quarter: {deg} {rest}");
    let spine = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:tap=spine", size, &e);
    assert!(dragged.differs(&spine) < 0.01, "the dragged box looks as Spine shows it ({:.3})", dragged.differs(&spine));
    // A slower drag that stops between sides: it stays where the finger left it (no snap from far away).
    let between = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:drag=0.3-0.4", size, &e);
    let (deg, rest) = between.turned();
    assert!((deg - 40.0).abs() < 1.0 && rest, "a drag of 10 % rests at 40 degrees: {deg}");
    // A flick: it keeps turning past where the finger let go, slows down and rests; the screen then sleeps.
    let flicked = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:flick=0.3-0.4", size, &e);
    let (deg, rest) = flicked.turned();
    assert!(rest && deg > 60.0, "a flick turns on past 40 degrees and rests: {deg} {rest}");
    assert!(flicked.state().contains("dragging false moving false"), "at rest nothing more is painted: {}", flicked.state());
    assert!(flicked.state().ends_with("makes 1"), "a turn maps the pictures, it never makes them again: {}", flicked.state());
    // A cancelled drag: no drag held, no flick, no tap; the box stays where the finger was.
    let cancelled = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:cancel=0.3-0.4", size, &e);
    let (deg, rest) = cancelled.turned();
    assert!((deg - 40.0).abs() < 1.0 && rest, "after a cancel it rests where it was, no flick: {deg}");
    assert!(cancelled.state().contains("dragging false"), "a cancel holds no drag: {}", cancelled.state());
    // A double tap turns it home.
    let home = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:deg=150,double", size, &e);
    assert!(home.turned().0.abs() < 0.5 || (home.turned().0 - 360.0).abs() < 0.5, "a double tap turns it home: {:?}", home.turned());
    // A drag down tips its top toward you; let go, it comes back level.
    let tipped = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:tilt=12", size, &e);
    let level = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono", size, &e);
    assert!(tipped.differs(&level) > 0.02, "a tilt shows the box's top ({:.3})", tipped.differs(&level));
    let dropped = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:drag=0.5-0.5-0.8", size, &e);
    assert!(dropped.out.contains("tilt 0.0, at rest"), "let go, it comes back level:\n{}", dropped.out.lines().filter(|l| l.contains("box spin")).collect::<Vec<_>>().join("\n"));
    // The shelf moves on: the next game's box stands front on, its own pictures, not the last game's turn.
    let other = shot(tmp.path(), stub.as_ref(), "second:box:snes:metroid", size, &e);
    let moved_on = shot(tmp.path(), stub.as_ref(), "second:box:snes:chrono:deg=135,game=metroid", size, &e);
    assert!(moved_on.turned().0.abs() < 0.5, "the next game stands front on: {:?}", moved_on.turned());
    assert!(moved_on.differs(&other) < 0.01, "and shows its own box ({:.3})", moved_on.differs(&other));
    assert!(other.differs(&level) > 0.05, "another game, another box ({:.3})", other.differs(&level));
}

/// What is no game keeps the console desk below, never an empty screen: a system shows its console, a row that is no
/// game the line for it; no Front, Spine or Back there.
#[test]
fn a_system_or_no_game_keeps_the_desk_below() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let (size, dpi) = PANELS[0];
    let e = android(dpi);
    let e = envs(&e);
    let system = shot(tmp.path(), stub.as_ref(), "second:box:snes", size, &e);
    assert!(system.seen.contains("Super Nintendo") && !system.seen.contains("Spine"), "a system: its desk\n{}", system.seen);
    assert!(system.mark("box-spin").is_none());
    let none = shot(tmp.path(), stub.as_ref(), "second:box:none", size, &e);
    assert!(none.seen.contains("Choose a game: its console shows here."), "no game: the line\n{}", none.seen);
}

/// A game nothing on the card tells of: RomM's description and the account's achievements are all its back can say. With
/// `achievements`, the account and the game's tally are there too.
fn quiet_harbor(tmp: &Path, achievements: bool) {
    use pocket_ui::achievements::{account::Account, snapshot::Summary};
    let data = tmp.join("data");
    let rom = tmp.join("roms/snes/Quiet Harbor (World).sfc");
    std::fs::write(&rom, "x").unwrap();
    let romm = data.join("romm");
    std::fs::create_dir_all(&romm).unwrap();
    std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
    std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
    std::fs::write(
        romm.join("catalog.json"),
        r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"snes","file":"Quiet Harbor (World).sfc","name":"Quiet Harbor","size":1,"summary":"A lighthouse keeper counts the boats that come home before the storm."}]}"#,
    )
    .unwrap();
    if achievements {
        Account { username: "sam".into(), token: "sample".into(), ..Account::default() }.save(&data).unwrap();
        Summary { game_id: 9, title: "Quiet Harbor".into(), hash: String::new(), total: 40, unlocked: 12, updated: FIXTURE_NOW.parse().unwrap() }
            .save_for(&data, Some("sam"), "snes", &rom);
    }
}

/// How often the box's pictures were made after `step` (`box late: <step> makes <n>`).
fn made(shot: &Shot, step: &str) -> u32 {
    let line = shot.out.lines().find_map(|l| l.strip_prefix(&format!("box late: {step} makes ")));
    line.unwrap_or_else(|| panic!("no step {step}:\n{}", shot.out)).trim().parse().unwrap()
}

/// The box's back when the achievements and RomM's description are read later than it is painted (`startup::Later`): it
/// is there at once without them, and once they come it says them by itself, exactly as if they had been there from the
/// start. Its pictures are made once more for that, never during a turn, and not at all where a scan is the back. The same
/// for the box below and for Spin the box.
#[test]
fn late_facts_reach_the_back_below() {
    let (size, dpi) = PANELS[0];
    let below = android(dpi);
    let below = envs(&below);
    for (state, base) in [("second:box-late", below), ("spin-late", vec![])] {
        for achievements in [false, true] {
            let tmp = library();
            quiet_harbor(tmp.path(), achievements);
            let stub = wayland(tmp.path());
            let at = format!("{state}, achievements {achievements}");
            let run = |how: &str, held: bool| {
                let go = tempfile::tempdir().unwrap();
                let (until, trace) = (format!("until:{}", go.path().display()), go.path().join("trace").display().to_string());
                let mut e = base.clone();
                if held {
                    e.push(("POCKETUI_TEST_LATER", &until));
                    e.push(("POCKETUI_TRACE", &trace));
                }
                let s = shot(tmp.path(), stub.as_ref(), &format!("{state}:snes:quiet harbor{how}"), size, &e);
                (s, std::fs::read_to_string(go.path().join("trace")).unwrap_or_default())
            };
            // All there from the start: what the back must say in the end.
            let (all, _) = run("", false);
            let (bare, _) = run(":held", true);
            assert!(all.differs(&bare) > 0.002, "{at}: the back says more with the facts ({:.4})\nwith: {}\nwithout: {}", all.differs(&bare), all.seen, bare.seen);
            let (late, trace) = run("", true);
            assert_eq!(late.differs(&all), 0.0, "{at}: the facts that came late stand on the back as if they had been there");
            assert_eq!((made(&late, "before"), made(&late, "after")), (1, 2), "{at}: made again once\n{}", late.out);
            if state.starts_with("second") {
                assert!(trace.contains("second-ask"), "{at}: the lower screen is asked for its frame\n{trace}");
            }
            // While a finger turns it the pictures stay; at rest it says the new facts.
            let (turned, _) = run(":turning", true);
            assert_eq!((made(&turned, "before"), made(&turned, "turning"), made(&turned, "after")), (1, 1, 2), "{at}: never made during a turn\n{}", turned.out);
            assert_eq!(turned.differs(&all), 0.0, "{at}: at rest it says what came during the turn");
        }
        // A scanned back says nothing of ours: its pictures stay.
        let tmp = library();
        quiet_harbor(tmp.path(), true);
        let settings = tmp.path().join("data/settings.json");
        let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        json["screenscraper"] = true.into();
        json["screenscraper_backs"] = true.into();
        std::fs::write(&settings, json.to_string()).unwrap();
        write_cover(tmp.path());
        let scan = tmp.path().join("data/boxbacks/snes/Quiet Harbor (World).png");
        std::fs::create_dir_all(scan.parent().unwrap()).unwrap();
        std::fs::copy(tmp.path().join("data/covers/snes/Secret of Mana (USA).png"), &scan).unwrap();
        let stub = wayland(tmp.path());
        let go = tempfile::tempdir().unwrap();
        let until = format!("until:{}", go.path().display());
        let mut e = base.clone();
        e.push(("POCKETUI_TEST_LATER", &until));
        let scanned = shot(tmp.path(), stub.as_ref(), &format!("{state}:snes:quiet harbor"), size, &e);
        assert_eq!((made(&scanned, "before"), made(&scanned, "after")), (1, 1), "{state}: a scan stays as it is\n{}", scanned.out);
    }
}
