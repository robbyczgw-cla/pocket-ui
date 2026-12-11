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
    shot_with(tmp, stub, state, lang, size, &[])
}

/// `shot` with more variables: Android's profile, the lower panel's density, a theme.
fn shot_with(tmp: &Path, stub: Option<&Stub>, state: &str, lang: &str, size: &str, envs: &[(&str, &str)]) -> (String, String, Picture) {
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
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    MARKS.with(|m| *m.borrow_mut() = String::from_utf8_lossy(&out.stdout).into_owned());
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let bpp = info.color_type.samples();
    let picture = Picture { w: info.width as usize, h: info.height as usize, bpp, px: buf };
    (std::fs::read_to_string(&visible).unwrap_or_default(), std::fs::read_to_string(&boxes).unwrap_or_default(), picture)
}

thread_local! {
    /// The last shot's `POCKETUI_SHARES` lines (`share <name> x=… y=… w=… h=…`), when it asked for them.
    static MARKS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The size of the canvas the last shot's marks are in (a small panel is painted larger than its picture).
fn canvas() -> Option<(i32, i32)> {
    MARKS.with(|m| {
        m.borrow().lines().find_map(|l| l.split_whitespace().find_map(|kv| kv.strip_prefix("canvas=")).and_then(|c| {
            let (w, h) = c.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        }))
    })
}

/// Where the last shot (with `POCKETUI_SHARES`) painted `name`: x, y, w, h.
fn mark(name: &str) -> Option<[i32; 4]> {
    MARKS.with(|m| {
        m.borrow().lines().find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("share") && f.next() == Some(name)).then(|| {
                let v: Vec<i32> = f.take(4).filter_map(|kv| kv.split_once('=')?.1.parse().ok()).collect();
                [v[0], v[1], v[2], v[3]]
            })
        })
    })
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
    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1024x768", &[("POCKETUI_SHARES", "1")]);
    let [mx, my, mw, mh] = mark("deck-medium").expect("the cartridge on the table at rest");
    let spot = (
        (mx as f32 / rest.w as f32, (mx + mw) as f32 / rest.w as f32),
        (my as f32 / rest.h as f32, (my + mh) as f32 / rest.h as f32),
    );
    let (seen, _, going) = shot(tmp.path(), stub.as_ref(), "second:start:snes:chrono:500", "en", "1024x768");
    let (_, _, done) = shot(tmp.path(), stub.as_ref(), "second:start:snes:chrono:3000", "en", "1024x768");
    assert!(seen.contains("Chrono Trigger"), "the strip stays while it goes in\n{seen}");
    // Half way the table is empty where the cartridge stood beside the box, and the console's side holds it.
    assert!(going.colours(spot.0, spot.1) < rest.colours(spot.0, spot.1), "the cartridge left its place");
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

/// The lower panels of Android's dual-screen handhelds: size, and the density Android reports ("xdpi,ydpi,densityDpi").
/// Retroid Pocket Duo 4.5" 1280x960, AYN Thor 3.92" 1240x1080, and a 4:3 960x720 panel of about 3.5".
const ANDROID_LOWER: [(&str, &str); 3] = [("1280x960", "355.6,355.6,360"), ("1240x1080", "418.8,418.8,420"), ("960x720", "342.9,342.9,320")];

/// Android's dual-screen handhelds: at the Duo's, the Thor's and a 960x720 lower panel, in English and German, the deck
/// shows the game's console and medium and a readable strip with its name and its play line, nothing cut or overlapping.
#[test]
fn android_s_lower_panels_show_the_deck_at_every_size() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (size, dpi) in ANDROID_LOWER {
        for lang in ["en", "de"] {
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi)];
            for (game, title) in [("snes:chrono", "Chrono Trigger"), ("psx:castlevania", "Castlevania"), ("nds:chrono", "Chrono Trigger")] {
                let (seen, problems, pic) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), lang, size, &envs);
                assert!(seen.contains(title), "{size} {lang} {game}: no title\n{seen}");
                let played = if lang == "de" { ["Zuletzt gespielt", "Noch nicht gespielt"] } else { ["Last played", "Not played yet"] };
                assert!(played.iter().any(|p| seen.contains(p)), "{size} {lang} {game}: no play line\n{seen}");
                assert!(problems.trim().is_empty(), "{size} {lang} {game}: {problems}");
                assert!(pic.colours((0.40, 0.95), (0.25, 0.75)) > 24, "{size} {lang} {game}: no console on the table");
                assert!(pic.colours((0.05, 0.40), (0.30, 0.75)) > 24, "{size} {lang} {game}: no medium or box on the table");
            }
            let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:pause:snes:chrono", lang, size, &envs);
            assert!(seen.contains(if lang == "de" { "Fortsetzen" } else { "Continue" }) && problems.trim().is_empty(), "{size} {lang} pause: {problems}\n{seen}");
        }
    }
}

/// Beside a large medium (a SNES cartridge, a PlayStation disc) the box stands with its whole front in sight: the medium
/// leans against its edge only, so the title across the cover is never cut (it hid "Chrono Trigger"'s end before). The
/// era's lamp at the back never ends just on the box's top edge (the 2000s lava lamp seemed to stand on it): the box is
/// either well in front of its foot or the whole lamp stands clear above it. At the Android lower panels' sizes, in every
/// era room.
#[test]
fn the_box_keeps_its_title_in_sight_beside_its_medium_and_clear_of_the_lamp() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (size, dpi) in ANDROID_LOWER {
        let h: i32 = size.split_once('x').unwrap().1.parse().unwrap();
        let w: i32 = size.split_once('x').unwrap().0.parse().unwrap();
        for era in ["eighties", "nineties", "two-thousands"] {
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_COLOURS", era), ("POCKETUI_SHARES", "1")];
            for game in ["snes:chrono", "psx:castlevania", "nds:chrono"] {
                shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", size, &envs);
                let at = format!("{size} {era} {game}");
                let b = mark("deck-box").unwrap_or_else(|| panic!("{at}: no box on the table"));
                let m = mark("deck-medium").unwrap_or_else(|| panic!("{at}: no medium on the table"));
                assert!(b[2] >= w / 14, "{at}: the box shrank to {} px", b[2]);
                assert!(m[0] >= b[0] + b[2] * 92 / 100, "{at}: the medium (x {}) covers the box's front (x {}..{})", m[0], b[0], b[0] + b[2]);
                let l = mark("deck-lamp").unwrap_or_else(|| panic!("{at}: no lamp"));
                if l[0] < b[0] + b[2] && b[0] < l[0] + l[2] {
                    let (foot, top) = (l[1] + l[3], b[1]);
                    let in_front = top <= foot - h / 40;
                    let clear = top >= foot + h / 100;
                    assert!(in_front || clear, "{at}: the box's top (y {top}) ends just at the lamp's foot (y {foot})");
                }
            }
        }
    }
}

/// A plain PNG of one colour, `w` x `h` (a slot's saved picture, the DS's lower screen).
fn plain_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

/// Our player's lower display under its pause menu on Android (Variant B's calm pause with Variant C's slots): the
/// paused deck the shelf painted into the player's file when the game started, read back as the player draws it. On the
/// menu's main page its controls: the large Continue card and the first four save slots side by side, each a thumb's
/// size at least and inside the screen; a slot that holds a save shows its saved picture (the game's own files, as the
/// player reads them), one without a picture is black, an empty one says so. On the menu's other pages the calm deck:
/// only the controls' window differs. In Normal and Large, Retro and Barlow, at the Duo's, the Thor's, a 960x720 and a
/// 16:9 lower panel; nothing cut or overlapping.
#[test]
fn our_player_s_lower_display_shows_continue_and_the_save_slots_from_the_shelf_s_file() {
    let tmp = library();
    let stub = wayland(tmp.path());
    // Slot 1 holds a save with its picture (pure green), slot 3 one without; slots 2 and 4 are empty.
    let states = tmp.path().join("states");
    let base = states.join("snes").join("Chrono Trigger (USA)");
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    std::fs::write(format!("{}.pstate", base.display()), b"state").unwrap();
    plain_png(Path::new(&format!("{}.pstate.png", base.display())), 64, 56, [0, 255, 0]);
    std::fs::write(format!("{}.pstate2", base.display()), b"state").unwrap();
    let states = states.to_str().unwrap().to_string();
    let panels = [ANDROID_LOWER[0], ANDROID_LOWER[1], ANDROID_LOWER[2], ("1920x1080", "398.0,398.0,400")];
    for (size, dpi) in panels {
        let (w, h): (i32, i32) = (size.split_once('x').unwrap().0.parse().unwrap(), size.split_once('x').unwrap().1.parse().unwrap());
        let mm = dpi.split(',').next().unwrap().parse::<f32>().unwrap() / 25.4;
        for (style, text) in [("retro", "normal"), ("barlow", "large"), ("retro", "large")] {
            let at = format!("{size} {style} {text}");
            let look = if style == "retro" { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") };
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1"), ("POCKETUI_STATES", states.as_str()), ("POCKETUI_TEXT_SIZE", text), look];
            let (seen, problems, with) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono:continue", "en", size, &envs);
            assert!(problems.trim().is_empty(), "{at}: {problems}");
            // A small panel is painted at a larger size (960x720 at 1280x960, the snapshot's density on that canvas): the
            // marks are in its pixels, the picture is the panel's.
            let (w, h) = canvas().unwrap_or((w, h));
            let to_pic = |v: i32| (v as f32 * with.w as f32 / w as f32) as usize;
            for words in ["Chrono Trigger", "Continue", "Save slots", "Slot 1", "Slot 2", "Slot 3", "Slot 4", "Empty"] {
                assert!(seen.contains(words), "{at}: no \"{words}\"\n{seen}");
            }
            let cont = mark("lower-continue").unwrap_or_else(|| panic!("{at}: no Continue card"));
            assert!(mark("lower-swap").is_none(), "{at}: Swap screens on a one-screen game");
            let slots: Vec<[i32; 4]> = (1..=4).map(|i| mark(&format!("lower-slot{i}")).unwrap_or_else(|| panic!("{at}: no slot {i}"))).collect();
            let inside = |r: &[i32; 4]| r[0] >= 0 && r[1] >= 0 && r[0] + r[2] <= w && r[1] + r[3] <= h;
            let apart = |a: &[i32; 4], b: &[i32; 4]| a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1];
            // A thumb's 9 mm at least (`console_deck::TOUCH_MM`), Continue across half the screen.
            assert!(inside(&cont) && cont[3] as f32 >= 8.9 * mm && cont[2] >= w / 2, "{at}: Continue {cont:?} not large and on screen ({mm:.1} px a mm)");
            for (i, s) in slots.iter().enumerate() {
                assert!(inside(s), "{at}: slot {} {s:?} off the screen", i + 1);
                assert!(s[2] as f32 >= 8.9 * mm && s[3] as f32 >= 8.9 * mm, "{at}: slot {} {s:?} smaller than a thumb", i + 1);
                assert!(apart(s, &cont), "{at}: slot {} under Continue", i + 1);
                assert!(slots[i + 1..].iter().all(|t| apart(s, t)), "{at}: slot {} meets the next", i + 1);
            }
            // The slots' pictures as they are: slot 1's own (green), slot 3 a save without one (black).
            let centre = |r: &[i32; 4]| with.at(to_pic(r[0] + r[2] / 2), to_pic(r[1] + r[3] * 2 / 5));
            assert_eq!(centre(&slots[0]), [0, 255, 0], "{at}: slot 1 doesn't show its saved picture");
            assert_eq!(centre(&slots[2]), [0, 0, 0], "{at}: slot 3 holds a save without a picture");
            assert_ne!(centre(&slots[1]), [0, 255, 0], "{at}: slot 2 is empty");
            // On another page of the menu: the calm deck, the same above the controls' window.
            let (_, _, calm) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono", "en", size, &envs);
            let differ: Vec<usize> = (0..with.h).filter(|&y| (0..with.w).any(|x| with.at(x, y) != calm.at(x, y))).collect();
            assert!(!differ.is_empty(), "{at}: the controls show only on the main page");
            assert!(differ[0] >= to_pic(cont[1] - h / 20), "{at}: the calm deck differs from row {}, above the controls (Continue at {})", differ[0], to_pic(cont[1]));
            assert!(calm.colours((0.30, 0.70), (0.05, 0.30)) > 24, "{at}: the console with the game in it stays in sight");
        }
    }
}

/// A DS game split over two displays: under the pause the lower display shows that game's lower screen dimmed, the
/// deck's controls over it, and Swap screens beside the slots' caption, on its own place (the player swaps the two
/// screens when it is tapped). The dimmed screen shows where the game stands; no console hides it.
#[test]
fn a_split_ds_game_s_pause_keeps_its_screen_in_sight_with_swap_screens() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let red = tmp.path().join("ds-lower.png");
    plain_png(&red, 256, 192, [255, 0, 0]);
    for (size, dpi) in [ANDROID_LOWER[1], ("1920x1080", "398.0,398.0,400")] {
        let w: i32 = size.split_once('x').unwrap().0.parse().unwrap();
        let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1"), ("POCKETUI_RETRO", "cocoa"), ("POCKETUI_SNAPSHOT_DS_LOWER", red.to_str().unwrap())];
        let (seen, problems, pic) = shot_with(tmp.path(), stub.as_ref(), "second:lower:nds:chrono:continue:swap", "en", size, &envs);
        assert!(problems.trim().is_empty(), "{size}: {problems}");
        assert!(seen.contains("Swap screens") && seen.contains("Continue"), "{size}\n{seen}");
        let swap = mark("lower-swap").unwrap_or_else(|| panic!("{size}: no Swap screens"));
        let cont = mark("lower-continue").unwrap();
        let slot = mark("lower-slot1").unwrap();
        assert!(swap[1] >= cont[1] + cont[3] && swap[1] + swap[3] <= slot[1], "{size}: Swap screens {swap:?} not between Continue and the slots");
        assert!(swap[0] + swap[2] <= w && swap[2] < cont[2] * 3 / 5, "{size}: Swap screens {swap:?} not a small button");
        // Over the controls' window: the DS's lower screen, dimmed (red at a third), nothing of the console.
        let [r, g, b] = pic.at(w as usize / 2, (cont[1] / 2) as usize);
        assert!((60..=95).contains(&r) && g < 12 && b < 12, "{size}: the DS screen dimmed over the window, got {r},{g},{b}");
        assert!(pic.colours((0.25, 0.75), (0.08, cont[1] as f32 / pic.h as f32 - 0.04)) <= 3, "{size}: something hides the DS screen");
    }
    // German in Large: "Bildschirme tauschen" whole on its button, nothing cut.
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[1].1), ("POCKETUI_RETRO", "cocoa"), ("POCKETUI_TEXT_SIZE", "large")];
    let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:lower:nds:chrono:continue:swap", "de", "1240x1080", &envs);
    assert!(problems.trim().is_empty() && seen.lines().any(|l| l == "Bildschirme tauschen"), "German Large: {problems}\n{seen}");
    // A one-screen game has no Swap screens, even when asked.
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[1].1), ("POCKETUI_SHARES", "1")];
    let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono:continue:swap", "en", "1240x1080", &envs);
    assert!(mark("lower-swap").is_none() && !seen.contains("Swap screens"), "a SNES game's pause has no Swap screens\n{seen}");
}

/// Every game keeps its box beside its medium on the table at every Android lower panel, however wide its console lies
/// there: the box's lane is the table's left part (`console_deck::Layout::lane`). The AYN Thor's 1240x1080 showed a GBA
/// with no box at all (the GBA's picture across the table pushed the box under the cut-off). The box is Variant B's
/// proud cover: an eighth of the screen wide at least, clear of the console.
#[test]
fn a_wide_console_never_pushes_the_box_off_the_table() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let panels = [ANDROID_LOWER[0], ANDROID_LOWER[1], ANDROID_LOWER[2], ("1920x1080", "398.0,398.0,400"), ("1344x1892", "401,401,400")];
    for (size, dpi) in panels {
        for game in ["gba:advance wars", "psp:burnout dominator", "nds:chrono", "snes:chrono", "psx:castlevania"] {
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1")];
            let (_, problems, pic) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", size, &envs);
            let at = format!("{size} {game}");
            assert!(problems.trim().is_empty(), "{at}: {problems}");
            let b = mark("deck-box").unwrap_or_else(|| panic!("{at}: no box on the table"));
            let console = mark("deck-console").unwrap_or_else(|| panic!("{at}: no console"));
            assert!(b[2] >= pic.w as i32 / 8, "{at}: the box shrank to {} of {} px", b[2], pic.w);
            assert!(b[0] + b[2] <= console[0], "{at}: the box {b:?} runs into the console {console:?}");
            if let Some(m) = mark("deck-medium") {
                assert!(m[0] + m[2] <= console[0] + console[2] / 8, "{at}: the medium {m:?} lies on the console {console:?}");
            }
        }
    }
}

/// In Retro the deck's cards are Retro's pixel windows, as every panel of the Retro style (`retro::frame`): the info
/// card under the table, the pause's controls' window and its slot cards. Their top line runs straight from one frame
/// pixel in, the corner pixel cut. In Barlow they are rounded cards (the corner's first pixels the table or the page).
/// The info card was a smooth rounded card in Retro too, a style break.
#[test]
fn retro_paints_the_deck_s_cards_as_pixel_windows() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (state, name) in [("second:game:snes:chrono", "deck-card"), ("second:lower:snes:chrono:continue", "pause-window"), ("second:lower:snes:chrono:continue", "pause-slot2")] {
        for retro in [true, false] {
            let look = if retro { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") };
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[1].1), ("POCKETUI_SHARES", "1"), look];
            let (_, _, pic) = shot_with(tmp.path(), stub.as_ref(), state, "en", "1240x1080", &envs);
            let [x, y, w, _] = mark(name).unwrap_or_else(|| panic!("{state}: no {name}")).map(|v| v as usize);
            let (corner, near, top) = (pic.at(x + 1, y + 1), pic.at(x + 5, y + 1), pic.at(x + w / 2, y + 1));
            if retro {
                assert!(near == top && corner != top, "{state} {name} Retro: not a notched pixel window (corner {corner:?}, near {near:?}, top {top:?})");
            } else {
                assert!(near != top, "{state} {name} Barlow: not a rounded card (near {near:?}, top {top:?})");
            }
        }
    }
}

/// The ink height of `text` in a `POCKETUI_NAV_PROBE` record (`x0 y0 x1 y1 string`, tabs).
fn ink_height(record: &str, text: &str) -> Option<i32> {
    record.lines().find_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        (f.len() >= 5 && f[4] == text).then(|| f[3].parse::<i32>().ok().zip(f[1].parse::<i32>().ok()).map(|(y1, y0)| y1 - y0)).flatten()
    })
}

/// The deck's type follows the lower panel's own density, as the shelf's type follows its panel's (the Brick's
/// millimetres, never under the design's sizes): on the Retroid Pocket Duo's 4.5" 1280x960 (356 ppi, coarser than the
/// Brick) the title is the design's size, not grown a quarter with the screen's pixels as the pictures are; a finer
/// panel of the same pixels paints it larger.
#[test]
fn the_lower_panel_s_type_follows_its_own_density() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let title = |size: &str, dpi: Option<&str>| {
        let probe = tmp.path().join("probe.txt");
        let _ = std::fs::remove_file(&probe);
        let mut envs = vec![("POCKETUI_NAV_PROBE", probe.to_str().unwrap())];
        if let Some(d) = dpi {
            envs.extend([("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", d)]);
        }
        shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", size, &envs);
        let record = std::fs::read_to_string(&probe).unwrap_or_default();
        ink_height(&record, "Chrono Trigger").unwrap_or_else(|| panic!("{size} {dpi:?}: no title in the record\n{record}")) as f32
    };
    let design = title("1024x768", None);
    let (duo, fine) = (title("1280x960", Some("355.6,355.6,360")), title("1280x960", Some("485,485,480")));
    assert!(duo <= design * 1.06, "the Duo's lower panel paints the title {duo} px high, the design {design}: grown with the screen");
    assert!(fine >= duo * 1.08, "a 485 ppi panel paints it {fine} px, the 356 ppi one {duo}: not in its own density");
}

/// In an era theme the lower screen stands in the upper screen's room: the era's wall behind the deck (its gradient,
/// dither and the lamp's light) where the other themes show the page's plain colour, and the strip stays readable.
#[test]
fn the_lower_screen_shares_the_upper_screen_s_era_room() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = |colours: &'static str| [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", "355.6,355.6,360"), ("POCKETUI_COLOURS", colours)];
    let (_, _, plain) = shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1280x960", &envs("warm"));
    // Between the lamp and the console, from the wall's top down to the panels under its rail.
    let wall = ((0.26, 0.34), (0.05, 0.33));
    assert!(plain.colours(wall.0, wall.1) < 6, "the other themes keep the plain page behind the deck");
    for era in ["eighties", "nineties", "two-thousands"] {
        let (seen, problems, room) = shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1280x960", &envs(era));
        assert!(room.colours(wall.0, wall.1) > 8, "{era}: the era's wall behind the deck ({} colours)", room.colours(wall.0, wall.1));
        assert!(room.colours((0.02, 0.30), (0.15, 0.45)) > 24, "{era}: the era's lamp at the back of the desk");
        assert!(seen.contains("Chrono Trigger") && problems.trim().is_empty(), "{era}: {problems}\n{seen}");
    }
}

/// Rear-slot handhelds (DS, GBA, Game Boy) slide behind the console's actual sloped silhouette on the lower deck
/// during both start and eject: no cartridge pixels overwrite the console body in front, and no horizontal scissor cut
/// leaves a gap above the sloped top edge.
#[test]
fn rear_slot_handhelds_glide_behind_the_console_silhouette() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    let room = pocket_ui::console_deck::layout(1280, 960).console_room;
    for (sys_id, game) in [("nds", "nds:chrono"), ("gba", "gba:advance wars"), ("gb", "gb:tetris")] {
        let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        let [cx, cy, cw, ch] = mark("deck-console").unwrap_or_else(|| panic!("{sys_id}: no deck-console mark"));
        let kind = pocket_ui::media::Game::of(sys_id, "test.rom");
        let blocks = pocket_ui::insert_scene::rig_blocks_in(sys_id, kind, room).expect(sys_id);
        let rig = pocket_ui::insert_scene::Rigged::cached_scaled(sys_id, kind, blocks).expect(sys_id);
        let (sx0, sy0, sw, sh) = rig.seen_rect();
        assert_eq!((sw, sh), (cw, ch), "{sys_id}: rigged console matches mark");
        let base_alpha = |col: i32, r: i32| rig.base.px[((sy0 + r) * rig.base.w + (sx0 + col)) as usize] >> 24;
        let top_row = |col: i32| (0..ch).find(|&r| base_alpha(col, r) > 128);

        // Mid-flight start (520 ms) and mid-flight eject (585 ms): rear-slot media must never draw in front of the
        // handheld's shell or snap abruptly from front to behind mid-air.
        for (phase, state) in [
            ("start-fly", format!("second:start:{game}:520")),
            ("eject-fly", format!("second:eject:{game}:585")),
        ] {
            let (_, _, flying) = shot_with(tmp.path(), stub.as_ref(), &state, "en", "1280x960", &envs);
            let mut front_snap = 0usize;
            for col in 0..cw {
                let x = (cx + col) as usize;
                for r in 0..ch {
                    if base_alpha(col, r) == 255 && flying.at(x, (cy + r) as usize) != rest.at(x, (cy + r) as usize) {
                        front_snap += 1;
                    }
                }
            }
            assert_eq!(front_snap, 0, "{sys_id} {phase}: {front_snap} handheld pixels overwritten in front during flight");
        }

        // Start at 1035 ms: fly=1.0, drop mid-way, led=0.0, fade=0.0 -> every opaque console pixel must stay bit-for-bit identical.
        let (_, _, sinking) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:1035"), "en", "1280x960", &envs);
        let mut overwritten = 0usize;
        let mut cart_cols = Vec::new();
        for col in 0..cw {
            let Some(top) = top_row(col) else { continue };
            let x = (cx + col) as usize;
            for r in top..(ch / 2) {
                if base_alpha(col, r) == 255 && sinking.at(x, (cy + r) as usize) != rest.at(x, (cy + r) as usize) {
                    overwritten += 1;
                }
            }
            let y_top = (cy + top) as usize;
            let y_from = y_top.saturating_sub(140);
            if (y_from..y_top).any(|y| diff(sinking.at(x, y), rest.at(x, y))) {
                cart_cols.push((x, y_top));
            }
        }
        assert_eq!(overwritten, 0, "{sys_id} start-sink: {overwritten} console pixels overwritten in front of silhouette");
        assert!(cart_cols.len() >= 20, "{sys_id} start-sink: medium must be visible above the top edge (saw {} cols)", cart_cols.len());
        let n = cart_cols.len();
        let mid = &cart_cols[n / 5..n * 4 / 5];
        let touching = mid
            .iter()
            .filter(|&&(x, y_top)| (1..=6).any(|d| y_top >= d && diff(sinking.at(x, y_top - d), rest.at(x, y_top - d))))
            .count();
        assert!(
            touching * 100 >= mid.len() * 85,
            "{sys_id} start-sink: only {touching}/{} medium columns reach the sloped console top edge (scissor gap)",
            mid.len()
        );

        // Eject at 190 ms: rising out of the rear slot (`drop ~0.12`). Accounting for uniform fade, no cartridge overwrites the console body.
        let (epose, _, efade) = pocket_ui::console_deck::rig_eject_pose(&rig.rig, false, std::time::Duration::from_millis(190), true);
        assert!(epose.drop > 0.05 && epose.drop < 0.95 && epose.fly >= 1.0, "{sys_id}: eject test moment must be mid-rise: {epose:?}");
        let keep = 255 - (efade * 255.0) as u32;
        let faded = |p: [u8; 3]| p.map(|v| ((v as u32 * keep) / 255) as u8);
        let (_, _, rising) = shot_with(tmp.path(), stub.as_ref(), &format!("second:eject:{game}:190"), "en", "1280x960", &envs);
        let mut eject_overwritten = 0usize;
        let mut eject_cols = Vec::new();
        for col in 0..cw {
            let Some(top) = top_row(col) else { continue };
            let x = (cx + col) as usize;
            for r in top..(ch / 2) {
                if base_alpha(col, r) == 255 {
                    let got = rising.at(x, (cy + r) as usize);
                    let exp = faded(rest.at(x, (cy + r) as usize));
                    if (0..3).any(|i| got[i].abs_diff(exp[i]) > 16) {
                        eject_overwritten += 1;
                    }
                }
            }
            let y_top = (cy + top) as usize;
            let y_from = y_top.saturating_sub(140);
            if (y_from..y_top).any(|y| diff(rising.at(x, y), faded(rest.at(x, y)))) {
                eject_cols.push((x, y_top));
            }
        }
        assert_eq!(eject_overwritten, 0, "{sys_id} eject-rise: {eject_overwritten} console pixels overwritten in front of silhouette");
        assert!(eject_cols.len() >= 20, "{sys_id} eject-rise: medium must be visible rising above the top edge");
    }
    // Once fully seated (1200 ms), the DS card is completely tucked behind the DS shell (no card sticking out above the top rim).
    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:nds:chrono", "en", "1280x960", &envs);
    let [cx, cy, cw, ch] = mark("deck-console").unwrap();
    let blocks = pocket_ui::insert_scene::rig_blocks_in("nds", pocket_ui::media::Game::Card, room).unwrap();
    let rig = pocket_ui::insert_scene::Rigged::cached_scaled("nds", pocket_ui::media::Game::Card, blocks).unwrap();
    let (sx0, sy0, _, _) = rig.seen_rect();
    let (_, _, seated) = shot_with(tmp.path(), stub.as_ref(), "second:start:nds:chrono:1200", "en", "1280x960", &envs);
    let mut peeking = 0usize;
    for col in 0..cw {
        let Some(top) = (0..ch).find(|&r| rig.base.px[((sy0 + r) * rig.base.w + (sx0 + col)) as usize] >> 24 > 128) else { continue };
        let x = (cx + col) as usize;
        let y_hi = (cy + top).saturating_sub(24) as usize;
        let y_lo = y_hi.saturating_sub(100);
        for y in y_lo..y_hi {
            if diff(seated.at(x, y), rest.at(x, y)) {
                peeking += 1;
            }
        }
    }
    assert_eq!(peeking, 0, "nds seated: {peeking} card pixels still peeking above the DS top rim");
}

/// Bottom-slot clamshell handhelds (GBA SP Flame Red): the clamshell lid opens from closed rest, and the cartridge
/// rotates connector-first and slides cleanly into the lower-front slot aperture behind `over.png` without overwriting
/// the D-pad, buttons, or upper shell, then closes back to rest on eject.
#[test]
fn bottom_slot_gba_sp_slides_into_lower_aperture_without_covering_controls() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let settings_path = tmp.path().join("data/settings.json");
    let mut settings: serde_json::Value = std::fs::read_to_string(&settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    settings["gba_model"] = serde_json::json!("sp");
    settings["console_colours"] = serde_json::json!({ "gba-sp": "flame" });
    std::fs::write(&settings_path, settings.to_string()).unwrap();

    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:gba:advance wars", "en", "1280x960", &envs);
    let [cx, cy, cw, ch] = mark("deck-console").expect("gba-sp deck-console mark");
    let room = pocket_ui::console_deck::layout(1280, 960).console_room;
    let blocks = pocket_ui::insert_scene::rig_blocks_in("gba-sp", pocket_ui::media::Game::Gba, room).expect("gba-sp blocks");
    let rig = pocket_ui::insert_scene::Rigged::cached_scaled("gba-sp", pocket_ui::media::Game::Gba, blocks).expect("gba-sp rig");
    let over = rig.over.as_ref().expect("gba-sp over.png");
    let (sx0, sy0, sw, sh) = rig.seen_rect();
    assert_eq!((sw, sh), (cw, ch), "gba-sp rig matches mark");

    let in_aperture = |col: i32, row: i32| -> bool {
        let i = ((sy0 + row) * rig.base.w + (sx0 + col)) as usize;
        rig.base.px[i] >> 24 >= 128 && over.px[i] >> 24 < 128
    };
    let is_over = |col: i32, row: i32| -> bool {
        over.px[((sy0 + row) * over.w + (sx0 + col)) as usize] >> 24 == 255
    };

    // At 900 ms (hover), the clamshell lid has swung open above the lower shell (real clamshell mechanism, not static art).
    let (_, _, hover) = shot_with(tmp.path(), stub.as_ref(), "second:start:gba:advance wars:900", "en", "1280x960", &envs);
    let mut lid_changed = 0usize;
    let y_hi = cy.max(0) as usize;
    let y_lo = cy.saturating_sub(180).max(0) as usize;
    let x_lo = cx.max(0) as usize;
    let x_hi = (cx + cw + 140).min(rest.w as i32) as usize;
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if diff(hover.at(x, y), rest.at(x, y)) {
                lid_changed += 1;
            }
        }
    }
    assert!(lid_changed > 4000, "gba-sp clamshell must swing open above the lower shell (changed {lid_changed} px)");

    // From hover (900 ms) through mid-insertion (1035, 1120 ms) to seated (1200 ms), every opaque `over.png` pixel
    // (D-pad, Start/Select, A/B, shell rim) stays bit-for-bit intact while the cartridge fills the lower aperture.
    let mut aperture_total = 0usize;
    for row in 0..ch {
        for col in 0..cw {
            if in_aperture(col, row) {
                aperture_total += 1;
            }
        }
    }
    assert!(aperture_total > 1000, "gba-sp must have a real bottom-slot aperture ({aperture_total} px)");

    for (phase, ms, min_pct) in [("sink", 1035, 0usize), ("mid-sink", 1120, 20), ("seated", 1200, 50)] {
        let (_, _, frame) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:gba:advance wars:{ms}"), "en", "1280x960", &envs);
        let mut overwritten = 0usize;
        let mut filled = 0usize;
        for row in 0..ch {
            for col in 0..cw {
                let (x, y) = ((cx + col) as usize, (cy + row) as usize);
                if in_aperture(col, row) {
                    if diff(frame.at(x, y), hover.at(x, y)) {
                        filled += 1;
                    }
                } else if is_over(col, row) && frame.at(x, y) != hover.at(x, y) {
                    overwritten += 1;
                }
            }
        }
        assert_eq!(overwritten, 0, "gba-sp {phase} ({ms} ms): {overwritten} D-pad/shell pixels overwritten outside the aperture");
        if min_pct > 0 {
            assert!(filled * 100 >= aperture_total * min_pct, "gba-sp {phase} ({ms} ms): expected >={min_pct}% aperture filled ({filled}/{aperture_total})");
        }
    }

    // Eject mid-rise (270 ms, clamshell still open, fade=0.0): no `over.png` control pixels overwritten, and eject ends at closed rest.
    let (_, _, ejecting) = shot_with(tmp.path(), stub.as_ref(), "second:eject:gba:advance wars:270", "en", "1280x960", &envs);
    let mut eject_overwritten = 0usize;
    for row in 0..ch {
        for col in 0..cw {
            if is_over(col, row) && diff(ejecting.at((cx + col) as usize, (cy + row) as usize), hover.at((cx + col) as usize, (cy + row) as usize)) {
                eject_overwritten += 1;
            }
        }
    }
    assert_eq!(eject_overwritten, 0, "gba-sp eject (270 ms): {eject_overwritten} shell/control pixels overwritten");
    let (_, _, eject_end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:gba:advance wars:3000", "en", "1280x960", &envs);
    assert_eq!(eject_end.px, rest.px, "gba-sp eject must close the clamshell and return bit-for-bit to rest");
}

/// The console deck uses the real `insert_rig` mechanisms across all rig types (sliding tray for PS2, hinged lid for
/// GameCube and PS1, `over.png` slot lip for SNES) while keeping systems without a rig (PS3) cleanly on their fallback.
#[test]
fn the_deck_uses_real_insert_rig_mechanisms_across_console_types() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 18);
    let room = pocket_ui::console_deck::layout(1280, 960).console_room;

    // 1. PS2 (Mech::Tray): tray slides physically out in front/below the bezel at 740 ms, retracts + LED lights at 1495 ms.
    let (_, _, ps2_rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:ps2:burnout 3", "en", "1280x960", &envs);
    let [px, py, pw, ph] = mark("deck-console").expect("ps2 console mark");
    let ps2_blocks = pocket_ui::insert_scene::rig_blocks_in("ps2", pocket_ui::media::Game::Disc, room).unwrap();
    let ps2_rig = pocket_ui::insert_scene::Rigged::cached_scaled("ps2", pocket_ui::media::Game::Disc, ps2_blocks).unwrap();
    let (_, _, ps2_open) = shot_with(tmp.path(), stub.as_ref(), "second:start:ps2:burnout 3:740", "en", "1280x960", &envs);
    // In front/below the PS2 front bezel (tray extends past base's bottom-left shadow): tray pixels must appear!
    let mut tray_px = 0usize;
    for y in (py + ph * 3 / 4).max(0)..(py + ph + 45).min(ps2_rest.h as i32) {
        for x in (px + pw / 6).max(0)..(px + pw * 3 / 4).min(ps2_rest.w as i32) {
            if diff(ps2_open.at(x as usize, y as usize), ps2_rest.at(x as usize, y as usize)) {
                tray_px += 1;
            }
        }
    }
    assert!(tray_px > 2500, "ps2: sliding tray must extend from front bezel at 740 ms (changed {tray_px} px)");
    let (_, _, ps2_shut) = shot_with(tmp.path(), stub.as_ref(), "second:start:ps2:burnout 3:1495", "en", "1280x960", &envs);
    let led = ps2_rig.rig.led.expect("ps2 led");
    let (ps2_sx0, ps2_sy0, _, _) = ps2_rig.seen_rect();
    let lx = (px - ps2_sx0 + (led.at.0 * ps2_rig.scale).round() as i32) as usize;
    let ly = (py - ps2_sy0 + (led.at.1 * ps2_rig.scale).round() as i32) as usize;
    let led_now = ps2_shut.at(lx, ly);
    let led_off = ps2_rest.at(lx, ly);
    assert!(led_now[1] as i32 + led_now[2] as i32 > led_off[1] as i32 + led_off[2] as i32 + 80, "ps2: power LED must light after tray closes (off={led_off:?}, on={led_now:?})");
    let (_, _, ps2_end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:ps2:burnout 3:3000", "en", "1280x960", &envs);
    assert_eq!(ps2_end.px, ps2_rest.px, "ps2: eject returns bit-for-bit to rest");

    // 2. GameCube & PS1 (Mech::Lid): hinged lid flips visibly open above the closed console at 740 ms and closes by 1495 ms.
    for (sys, game) in [("gamecube", "gamecube:mario kart"), ("psx", "psx:castlevania")] {
        let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        let [cx, cy, cw, _ch] = mark("deck-console").unwrap_or_else(|| panic!("{sys}: console mark"));
        let (_, _, open) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:740"), "en", "1280x960", &envs);
        let (_, _, shut) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:1495"), "en", "1280x960", &envs);
        let mut lid_open_px = 0usize;
        let mut lid_still_open = 0usize;
        let y0 = cy.saturating_sub(140).max(0) as usize;
        let y1 = cy.max(0) as usize;
        for y in y0..y1 {
            for x in cx.max(0) as usize..(cx + cw).min(rest.w as i32) as usize {
                if diff(open.at(x, y), rest.at(x, y)) {
                    lid_open_px += 1;
                }
                if diff(shut.at(x, y), rest.at(x, y)) {
                    lid_still_open += 1;
                }
            }
        }
        assert!(lid_open_px > 2000, "{sys}: hinged lid must flip open above the console at 740 ms (changed {lid_open_px} px)");
        assert!(lid_still_open * 10 < lid_open_px, "{sys}: lid must shut cleanly by 1495 ms ({lid_still_open} vs {lid_open_px})");
        let (_, _, end) = shot_with(tmp.path(), stub.as_ref(), &format!("second:eject:{game}:3000"), "en", "1280x960", &envs);
        assert_eq!(end.px, rest.px, "{sys}: eject returns bit-for-bit to rest");
    }

    // 3. SNES (Mech::Fixed + over.png): cartridge slides cleanly behind the front slot lip (`over.png`) at 1120 ms.
    let (_, _, snes_rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1280x960", &envs);
    let [sx, sy, sw, sh] = mark("deck-console").expect("snes console mark");
    let snes_blocks = pocket_ui::insert_scene::rig_blocks_in("snes", pocket_ui::media::Game::SnesUs, room).unwrap();
    let snes_rig = pocket_ui::insert_scene::Rigged::cached_scaled("snes", pocket_ui::media::Game::SnesUs, snes_blocks).unwrap();
    let snes_over = snes_rig.over.as_ref().expect("snes-us over.png");
    let (ox0, oy0, _, _) = snes_rig.seen_rect();
    let (_, _, snes_in) = shot_with(tmp.path(), stub.as_ref(), "second:start:snes:chrono:1120", "en", "1280x960", &envs);
    let mut lip_overwritten = 0usize;
    for r in 0..sh {
        for col in 0..sw {
            if snes_over.px[((oy0 + r) * snes_over.w + (ox0 + col)) as usize] >> 24 == 255
                && snes_in.at((sx + col) as usize, (sy + r) as usize) != snes_rest.at((sx + col) as usize, (sy + r) as usize)
            {
                lip_overwritten += 1;
            }
        }
    }
    assert_eq!(lip_overwritten, 0, "snes: {lip_overwritten} front slot-lip (`over.png`) pixels overwritten during insertion");

    // 4. Systems without a rig (PS3) keep their fallback path intact across Rest, Start, Pause, and Eject.
    assert!(pocket_ui::insert_rig::files("ps3", pocket_ui::media::Game::Disc).is_none(), "ps3 has no rig (fallback check)");
    let (seen, problems, ps3_rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:ps3:demon", "en", "1280x960", &envs);
    assert!(seen.contains("Demon's Souls") && problems.trim().is_empty(), "ps3 fallback rest: {problems}\n{seen}");
    let (_, _, ps3_start) = shot_with(tmp.path(), stub.as_ref(), "second:start:ps3:demon:500", "en", "1280x960", &envs);
    assert_ne!(ps3_start.px, ps3_rest.px, "ps3 fallback animates start");
    let (_, _, ps3_end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:ps3:demon:3000", "en", "1280x960", &envs);
    assert_eq!(ps3_end.px, ps3_rest.px, "ps3 fallback eject returns bit-for-bit to rest");
}

/// Classic purple GBA (`gba`, AGB-001) uses its real `insert_rig` with `label_away = true`: the cartridge turns
/// through its 3D edge during flight so its dark grey back (not its bright label) faces forward when entering the
/// rear slot behind the GBA, and flips back label-first on eject.
#[test]
fn purple_gba_cartridge_turns_label_away_during_deck_insert_and_back_on_eject() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let room = pocket_ui::console_deck::layout(1280, 960).console_room;
    let blocks = pocket_ui::insert_scene::rig_blocks_in("gba", pocket_ui::media::Game::Gba, room).expect("gba rig blocks");
    let rig = pocket_ui::insert_scene::Rigged::cached_scaled("gba", pocket_ui::media::Game::Gba, blocks).expect("gba rig");
    assert!(rig.rig.label_away && rig.rig.behind, "classic purple GBA must turn label-away into rear slot");

    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:gba:advance wars", "en", "1280x960", &envs);
    let [mx, my, mw, mh] = mark("deck-medium").expect("gba cartridge at rest");
    let [cx, cy, cw, _ch] = mark("deck-console").expect("gba console at rest");

    // On the table at rest, the bright front label is facing forward (many light label pixels).
    let light_px = |pic: &Picture, x0: i32, y0: i32, x1: i32, y1: i32| -> usize {
        let mut count = 0usize;
        for y in y0.max(0) as usize..y1.min(pic.h as i32) as usize {
            for x in x0.max(0) as usize..x1.min(pic.w as i32) as usize {
                let [r, g, b] = pic.at(x, y);
                if r > 175 && g > 165 && b > 140 {
                    count += 1;
                }
            }
        }
        count
    };
    let rest_label = light_px(&rest, mx, my, mx + mw, my + mh);
    assert!(rest_label > 800, "purple GBA cartridge at rest should show its bright front label ({rest_label} px)");

    // At 780 ms (late flight, `fly > 0.9`, `face_at.1 == true`), the cartridge is hovering above the GBA turned to its
    // dark plastic back (so changed pixels above the GBA are present, yet carry virtually no bright front-label pixels).
    let (p780, _, _) = pocket_ui::console_deck::rig_start_pose(&rig.rig, false, std::time::Duration::from_millis(780), true);
    assert!(pocket_ui::insert_rig::face_at(rig.rig.label_away, p780.fly).1, "at 780 ms GBA cartridge must show its back");
    let (_, _, turned) = shot_with(tmp.path(), stub.as_ref(), "second:start:gba:advance wars:780", "en", "1280x960", &envs);
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    let (ax0, ay0, ax1, ay1) = (cx.saturating_sub(40), cy.saturating_sub(180), cx + cw, cy);
    let mut back_px = 0usize;
    let mut bright_in_air = 0usize;
    for y in ay0.max(0) as usize..ay1.min(turned.h as i32) as usize {
        for x in ax0.max(0) as usize..ax1.min(turned.w as i32) as usize {
            let p = turned.at(x, y);
            if diff(p, rest.at(x, y)) {
                back_px += 1;
                if p[0] > 175 && p[1] > 165 && p[2] > 140 {
                    bright_in_air += 1;
                }
            }
        }
    }
    assert!(back_px > 1200, "purple GBA cartridge must be visibly hovering above console at 780 ms ({back_px} px)");
    assert!(bright_in_air * 10 < rest_label, "turned purple GBA cartridge must show its dark back, not its bright front label ({bright_in_air} vs {rest_label})");
    // And eject returns the cartridge label-front to its exact resting position on the table.
    let (_, _, eject_end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:gba:advance wars:3000", "en", "1280x960", &envs);
    assert_eq!(eject_end.px, rest.px, "purple GBA eject returns bit-for-bit to rest");
}

/// On dual-screen handhelds (Linux RG DS Plus and Android Retroid Pocket Duo / AYN Thor) with Lower screen enabled,
/// returning from a game delegates the eject animation to the lower console deck so the upper shelf never overlays
/// a duplicate top-screen console+cartridge eject animation. When Lower screen is Off or on a single-screen handheld,
/// the upper screen plays its normal eject animation.
#[test]
fn dual_screen_eject_plays_on_lower_deck_without_duplicate_top_animation() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let diff_px = |a: &Picture, b: &Picture| -> usize {
        assert_eq!((a.w, a.h, a.bpp), (b.w, b.h, b.bpp));
        a.px.chunks_exact(a.bpp).zip(b.px.chunks_exact(b.bpp)).filter(|(x, y)| x != y).count()
    };

    let plain_envs = [("POCKETUI_ROOM_TIME", "07:00")];
    let (_, _, plain_shelf) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &plain_envs);

    // 1. Dual-screen active (Linux and Android profiles): `begin_eject` delegates to the lower deck; upper shelf stays clean.
    for (label, base, extra) in [
        (
            "linux-dual",
            vec![("POCKETUI_ROOM_TIME", "07:00")],
            vec![("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_SECOND_OUTPUT", "HEADLESS-2"), ("POCKETUI_SNAPSHOT_EJECT_MS", "700")],
        ),
        (
            "android-dual",
            vec![("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_ANDROID_PROFILE", "1")],
            vec![("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_SECOND_OUTPUT", "HEADLESS-2"), ("POCKETUI_SNAPSHOT_EJECT_MS", "700")],
        ),
    ] {
        let (_, _, base_shelf) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &base);
        let (_, _, upper) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &extra);
        let stdout = MARKS.with(|m| m.borrow().clone());
        assert!(stdout.contains("eject-snapshot ms=700 playing=false inserting=false"), "{label}: upper screen must not play top eject\n{stdout}");
        let changed = diff_px(&upper, &base_shelf);
        assert_eq!(changed, 0, "{label}: upper shelf must stay bit-for-bit clean without a duplicate top console eject ({changed} px changed)");
    }

    // 2. Single-screen (no second output): upper screen plays the normal Cozy eject animation.
    let single_envs = [("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_SNAPSHOT_EJECT_MS", "700")];
    let (_, _, single_eject) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &single_envs);
    let stdout = MARKS.with(|m| m.borrow().clone());
    assert!(stdout.contains("eject-snapshot ms=700 playing=true"), "single-screen must play top eject\n{stdout}");
    let single_changed = diff_px(&single_eject, &plain_shelf);
    assert!(single_changed > 20_000, "single-screen top eject must visibly animate over the shelf ({single_changed} px changed)");

    // 3. Dual-screen with Settings -> Lower screen: Off (`second_screen_off = true`): upper screen plays normal top eject.
    let settings_path = tmp.path().join("data/settings.json");
    let orig = std::fs::read_to_string(&settings_path).unwrap_or_else(|_| "{}".into());
    let mut settings: serde_json::Value = serde_json::from_str(&orig).unwrap_or_else(|_| serde_json::json!({}));
    settings["second_screen_off"] = serde_json::json!(true);
    std::fs::write(&settings_path, settings.to_string()).unwrap();
    let off_envs = [("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_SECOND_OUTPUT", "HEADLESS-2"), ("POCKETUI_SNAPSHOT_EJECT_MS", "700")];
    let (_, _, off_eject) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &off_envs);
    let stdout = MARKS.with(|m| m.borrow().clone());
    std::fs::write(&settings_path, orig).unwrap();
    assert!(stdout.contains("eject-snapshot ms=700 playing=true"), "Lower screen Off must keep normal top eject\n{stdout}");
    let off_changed = diff_px(&off_eject, &plain_shelf);
    assert!(off_changed > 20_000, "Lower screen Off must animate top eject over the shelf ({off_changed} px changed)");
}

/// Upright optical consoles (PS2) and wide-controller layouts (PS1) must keep 12 cm optical discs in realistic
/// proportion beside their DVD/CD box (never a tiny coin), while an 8 cm GameCube mini disc stays visibly smaller.
#[test]
fn optical_discs_keep_realistic_proportion_beside_upright_and_flat_consoles() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];

    shot_with(tmp.path(), stub.as_ref(), "second:game:gamecube:mario kart", "en", "1280x960", &envs);
    let gc_box = mark("deck-box").expect("gamecube box");
    let gc_med = mark("deck-medium").expect("gamecube mini disc");
    let gc_con = mark("deck-console").expect("gamecube console");
    assert!(gc_med[2] * 100 >= gc_box[2] * 42 && gc_med[2] * 100 <= gc_box[2] * 62, "gamecube mini disc {:?} vs box {:?}", gc_med, gc_box);
    assert!(gc_med[0] >= gc_box[0] + gc_box[2] * 92 / 100 && gc_med[0] + gc_med[2] <= gc_con[0], "gamecube placement {:?} between {:?} and {:?}", gc_med, gc_box, gc_con);

    for (sys, game) in [("ps2", "ps2:burnout 3"), ("psx", "psx:castlevania"), ("xbox", "xbox:halo 2")] {
        shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        let b = mark("deck-box").unwrap_or_else(|| panic!("{sys}: no box"));
        let m = mark("deck-medium").unwrap_or_else(|| panic!("{sys}: no disc"));
        let c = mark("deck-console").unwrap_or_else(|| panic!("{sys}: no console"));
        assert!(
            m[2] * 100 >= b[2] * 65 && m[2] * 100 <= b[2] * 88,
            "{sys}: 12 cm disc width {} must be 65-88% of box width {} (got {}%)",
            m[2],
            b[2],
            m[2] * 100 / b[2].max(1)
        );
        assert!(m[2] > gc_med[2], "{sys}: 12 cm disc ({}) must be wider than 8 cm GameCube mini disc ({})", m[2], gc_med[2]);
        assert!(m[0] >= b[0] + b[2] * 92 / 100, "{sys}: disc {m:?} covers box front {b:?}");
        assert!(m[0] + m[2] <= c[0], "{sys}: disc {m:?} overlaps console {c:?}");
    }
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
