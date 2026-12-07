//! The second screen (`src/app_second_screen.rs`, `app_console_deck.rs`, docs/DUAL-SCREEN.md): the console deck the
//! RG DS Plus's lower panel shows below the shelf, at its 1024x768 and at the first RG DS's 640x480, in English and
//! German. Every case shows something readable, never an empty screen: a game (its console, its medium on the table, its
//! strip), a system, a row that is no game, the start below as the medium goes in and the screen fades, the game in its
//! console under the pause menu, and the eject when it ends. The text
//! painter's record (`POCKETUI_TEXT_BOXES`, as tests/info_page.rs) must show nothing cut off or overlapping.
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

/// Renders `state` on the RG DS Plus at `size`; returns the visible text, the text painter's problems and the picture.
fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, lang: &str, size: &str) -> (String, String, Picture) {
    let png = tmp.join("shot.png");
    let (boxes, visible) = (tmp.join("text.box"), tmp.join("visible.txt"));
    let _ = std::fs::remove_file(&boxes);
    let _ = std::fs::remove_file(&visible);
    // No network: the card's Wikipedia worker gets a curl that can't connect, so the page is the same every time.
    let bin = tmp.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let curl = bin.join("curl");
    fixture_executable::publish(&curl, "#!/bin/sh\nexit 7\n").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", &format!("{state}:device=rgdsplus"), png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
        .env("POCKETUI_DATA", tmp.join("data"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let bpp = info.color_type.samples();
    let picture = Picture { w: info.width as usize, h: info.height as usize, bpp, px: buf };
    (std::fs::read_to_string(&visible).unwrap_or_default(), std::fs::read_to_string(&boxes).unwrap_or_default(), picture)
}

struct Picture {
    w: usize,
    h: usize,
    bpp: usize,
    px: Vec<u8>,
}

impl Picture {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * self.bpp;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }

    /// How many different colours (to 4 bits a channel) the band of rows `from`..`to` (shares of the height) holds in
    /// the columns `left`..`right` (shares of the width): a console or a cartridge has many, a plain table few.
    fn colours(&self, (left, right): (f32, f32), (from, to): (f32, f32)) -> usize {
        let mut seen = std::collections::HashSet::new();
        for y in (self.h as f32 * from) as usize..(self.h as f32 * to) as usize {
            for x in (self.w as f32 * left) as usize..(self.w as f32 * right) as usize {
                let [r, g, b] = self.at(x, y);
                seen.insert((r >> 4, g >> 4, b >> 4));
            }
        }
        seen.len()
    }

    /// How dark the whole picture is on average (0-255).
    fn mean(&self) -> u32 {
        let n = (self.w * self.h) as u64;
        let sum: u64 = (0..self.h).flat_map(|y| (0..self.w).map(move |x| (x, y))).map(|(x, y)| self.at(x, y).iter().map(|v| *v as u64).sum::<u64>() / 3).sum();
        (sum / n.max(1)) as u32
    }
}

/// The deck at both two-screen sizes, in English and German: the game's name and its play line on the strip (the
/// device capture of 05.11. showed the lower screen's line in English on a German setup), its console and its medium
/// on the table, a DS game's DS and card, a disc game's disc, a system's console and count, and a row that is no game.
#[test]
fn the_lower_screen_always_shows_something_readable() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for size in ["1024x768", "640x480"] {
        for lang in ["en", "de"] {
            let de = lang == "de";
            for (game, title) in [("snes:chrono", "Chrono Trigger"), ("nds:chrono", "Chrono Trigger"), ("psx:castlevania", "Castlevania"), ("gba:advance wars", "Advance Wars")] {
                let (seen, problems, pic) = shot(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), lang, size);
                assert!(seen.contains(title), "{size} {lang} {game}: no title\n{seen}");
                let played = if de { ["Zuletzt gespielt", "Noch nicht gespielt"] } else { ["Last played", "Not played yet"] };
                assert!(played.iter().any(|p| seen.contains(p)), "{size} {lang} {game}: no play line in the language\n{seen}");
                assert!(problems.trim().is_empty(), "{size} {lang} {game}: {problems}");
                // The console on the right of the table and the medium on the left: pictures, not an empty table.
                assert!(pic.colours((0.40, 0.95), (0.25, 0.75)) > 24, "{size} {lang} {game}: no console on the table");
                assert!(pic.colours((0.05, 0.40), (0.30, 0.75)) > 24, "{size} {lang} {game}: no medium on the table");
                assert!(!seen.contains("Press") && !seen.contains("Drück"), "{size} {lang} {game}: the lower screen tells no key to press\n{seen}");
            }
            let (seen, problems, pic) = shot(tmp.path(), stub.as_ref(), "second:system:snes", lang, size);
            assert!(seen.contains("Super Nintendo") && seen.contains(if de { "Spiele" } else { "games" }), "{size} {lang} system\n{seen}");
            assert!(problems.trim().is_empty() && pic.colours((0.40, 0.95), (0.25, 0.75)) > 24, "{size} {lang} system: {problems}");
            let (seen, _, _) = shot(tmp.path(), stub.as_ref(), "second:none", lang, size);
            let line = if de { "Wähle ein Spiel: Hier erscheint seine Konsole." } else { "Choose a game: its console shows here." };
            assert!(seen.contains(line), "{size} {lang} none\n{seen}");
        }
    }
}

/// A: the cartridge leaves the table and goes into the console on the same screen (no other picture between), the slot
/// lights, and the screen is black at the end; the strip stays readable while it goes.
#[test]
fn a_puts_the_cartridge_into_the_console_below() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let (_, _, rest) = shot(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1024x768");
    let (seen, _, going) = shot(tmp.path(), stub.as_ref(), "second:start:snes:chrono:500", "en", "1024x768");
    let (_, _, done) = shot(tmp.path(), stub.as_ref(), "second:start:snes:chrono:3000", "en", "1024x768");
    assert!(seen.contains("Chrono Trigger"), "the strip stays while it goes in\n{seen}");
    // Half way the table's left is empty where the cartridge stood, and the console's side holds it.
    assert!(going.colours((0.05, 0.30), (0.45, 0.70)) < rest.colours((0.05, 0.30), (0.45, 0.70)), "the cartridge left its place");
    assert!(done.mean() < 3, "black at the end: {}", done.mean());
    assert!(rest.mean() > 10, "a lit deck at rest: {}", rest.mean());
}

/// HOME in a one-screen game: the screen below shows the game in its console (its medium no longer on the table's left),
/// the strip with its name and a Continue button, in English and German; quitting brings the medium back out: black at
/// first, at rest on the table at the end, as the deck shows it.
#[test]
fn the_pause_shows_the_game_in_its_console_and_the_quit_takes_it_out() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let (_, _, rest) = shot(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1024x768");
    for lang in ["en", "de"] {
        let (seen, problems, paused) = shot(tmp.path(), stub.as_ref(), "second:pause:snes:chrono", lang, "1024x768");
        assert!(seen.contains("Chrono Trigger"), "{lang}: the strip names the game\n{seen}");
        assert!(seen.contains(if lang == "de" { "Fortsetzen" } else { "Continue" }), "{lang}: a Continue button\n{seen}");
        assert!(problems.trim().is_empty(), "{lang}: {problems}");
        assert!(paused.colours((0.05, 0.30), (0.45, 0.70)) < rest.colours((0.05, 0.30), (0.45, 0.70)), "{lang}: the cartridge is in the console");
        assert!(paused.colours((0.40, 0.95), (0.25, 0.75)) > 24, "{lang}: the console stays");
        assert!(paused.mean() > 10, "{lang}: lit under the pause menu");
    }
    let (_, _, first) = shot(tmp.path(), stub.as_ref(), "second:eject:snes:chrono:0", "en", "1024x768");
    let (_, _, end) = shot(tmp.path(), stub.as_ref(), "second:eject:snes:chrono:3000", "en", "1024x768");
    assert!(first.mean() < 3, "the eject comes up from black: {}", first.mean());
    assert_eq!(end.px, rest.px, "after the eject the deck is at rest, the cartridge back on the table");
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
