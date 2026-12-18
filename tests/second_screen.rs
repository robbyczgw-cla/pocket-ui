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

/// While its game is played, the companion on our player's lower display (`LowerManualView`, its upper 72 % over the
/// tiles) shows the playing desk the shelf's view writes into the deck's file: the warm wooden table at rest reaching
/// the picture's foot, the console large on it, no info card and no "Not played yet" while the game runs. Before, it
/// showed the paused deck's calm picture: a small console at the top over 70 % empty black, and "Not played yet".
/// At the Duo's lower panel, a square one and a 16:9 one, in Retro and Barlow.
#[test]
fn the_playing_companion_desk_is_the_wooden_table_with_its_console_large() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (size, dpi) in [ANDROID_LOWER[0], ("720x720", "323.0,323.0,320"), ("1920x1080", "398.0,398.0,400")] {
        let (w, h): (usize, usize) = (size.split_once('x').unwrap().0.parse().unwrap(), size.split_once('x').unwrap().1.parse().unwrap());
        for style in ["retro", "barlow"] {
            let at = format!("{size} {style}");
            let look = if style == "retro" { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") };
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1"), look];
            let (seen, problems, desk) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono:desk", "en", size, &envs);
            assert!(problems.trim().is_empty(), "{at}: {problems}");
            assert_eq!((desk.w, desk.h), (w, h), "{at}: the panel's picture");
            assert!(!seen.contains("Not played yet") && !seen.contains("Last played"), "{at}: no play line on the playing desk\n{seen}");
            assert!(mark("deck-card").is_none(), "{at}: no info card on the playing desk");
            let dh = (h as f32 * 0.72).round() as usize;
            // The wooden table: warm brown pixels (red over green over blue) across its front, from 70 % of the desk down.
            let rows = dh * 70 / 100..dh * 97 / 100;
            let warm = |p: [u8; 3]| p[0] as i32 >= 28 && p[0] as i32 - p[2] as i32 >= 10 && p[0] >= p[1] && p[1] >= p[2];
            let cells: Vec<[u8; 3]> = rows.clone().step_by(3).flat_map(|y| (w / 20..w * 19 / 20).step_by(5).map(move |x| (x, y))).map(|(x, y)| desk.at(x, y)).collect();
            let wood = cells.iter().filter(|&&p| warm(p)).count();
            assert!(wood * 100 >= cells.len() * 40, "{at}: the table's wood in front ({wood} of {} warm)", cells.len());
            // No large empty black: the lower half of the desk is table, nothing of it black; of the whole picture at
            // most the wall's dark corners (the calm deck left 70 % black under a small console).
            let black = |rows: std::ops::Range<usize>| {
                let all: Vec<[u8; 3]> = rows.step_by(4).flat_map(|y| (0..w).step_by(4).map(move |x| (x, y))).map(|(x, y)| desk.at(x, y)).collect();
                (all.iter().filter(|p| p.iter().all(|&v| v < 10)).count() * 100) / all.len().max(1)
            };
            assert!(black(dh / 2..dh) <= 3, "{at}: {} % of the desk's lower half black", black(dh / 2..dh));
            assert!(black(0..dh) <= 40, "{at}: {} % of the desk black", black(0..dh));
            // The console large on the table, standing in the desk's lower half.
            let (cw, ch) = canvas().map_or((w as i32, dh as i32), |(cw, _)| (cw, (dh as i32 * cw) / w as i32));
            let console = mark("deck-console").unwrap_or_else(|| panic!("{at}: no console on the desk"));
            assert!(console[3] * 100 >= ch * 30 && console[2] * 100 >= cw * 15, "{at}: the console {console:?} small in a {cw}x{ch} desk");
            assert!(console[1] + console[3] > ch / 2 && console[1] + console[3] <= ch, "{at}: the console stands on the table {console:?}");
            assert!(desk.colours((0.30, 0.80), (0.20, 0.60)) > 24, "{at}: the console with the game in it in sight");
        }
        // Under the pause of a game's first session (no time kept yet) the deck names its console, never "Not played
        // yet" for the game being played; a game with time kept keeps its play line.
        let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi)];
        let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono:continue", "en", size, &envs);
        assert!(problems.trim().is_empty(), "{size} first session pause: {problems}");
        assert!(!seen.contains("Not played yet") && seen.contains("Super Nintendo"), "{size}: first session pause line\n{seen}");
        let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:lower:nds:chrono", "en", size, &envs);
        assert!(seen.contains("Last played"), "{size}: a game with time kept keeps its play line\n{seen}");
    }
}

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
                assert!(pic.colours((0.05, 0.40), (0.30, 0.75)) > 24, "{size} {lang} {game}: no medium on the table");
            }
            let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:pause:snes:chrono", lang, size, &envs);
            assert!(seen.contains(if lang == "de" { "Fortsetzen" } else { "Continue" }) && problems.trim().is_empty(), "{size} {lang} pause: {problems}\n{seen}");
        }
    }
}

/// The calm table: the upper screen shows the game's box large right above, so the table below never shows it a
/// second time. The console and its medium stand as one group in the table's middle, the medium a gap left of the
/// console, and left of the medium the table is bare: its plain wood (or the era's desk), no box's cover there. At the
/// Android lower panels' sizes, in every era room.
#[test]
fn the_calm_table_shows_no_box_and_centres_the_console_with_its_medium() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (size, dpi) in ANDROID_LOWER {
        for era in ["eighties", "nineties", "two-thousands"] {
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_COLOURS", era), ("POCKETUI_SHARES", "1")];
            // The same room with nothing on the table: what the table's left part must still look like beside a game.
            let (_, _, empty) = shot_with(tmp.path(), stub.as_ref(), "second:none", "en", size, &envs);
            for game in ["snes:chrono", "psx:castlevania", "nds:chrono"] {
                let (_, _, pic) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", size, &envs);
                let at = format!("{size} {era} {game}");
                assert!(mark("deck-box").is_none(), "{at}: a box on the table again");
                let m = mark("deck-medium").unwrap_or_else(|| panic!("{at}: no medium on the table"));
                let con = mark("deck-console").unwrap_or_else(|| panic!("{at}: no console on the table"));
                let card = mark("deck-card").unwrap_or_else(|| panic!("{at}: no info card"));
                // Marks are on the canvas, which a small panel paints larger than its picture.
                let (cw, ch) = canvas().unwrap_or((pic.w as i32, pic.h as i32));
                let gap = con[0] - (m[0] + m[2]);
                assert!(gap >= cw / 100 && gap <= cw / 12, "{at}: medium {m:?} and console {con:?} {gap} px apart");
                let (group_mid, table_mid) = ((m[0] + con[0] + con[2]) / 2, card[0] + card[2] / 2);
                assert!((group_mid - table_mid).abs() <= cw / 50, "{at}: the group's middle {group_mid} is off the table's {table_mid}");
                let (sx, sy) = (pic.w as f32 / cw as f32, pic.h as f32 / ch as f32);
                let (m, card) = ([(m[0] as f32 * sx) as i32, (m[1] as f32 * sy) as i32, (m[2] as f32 * sx) as i32, (m[3] as f32 * sy) as i32], [(card[0] as f32 * sx) as i32, 0, 0, 0]);
                // Left of the medium (clear of its soft shadow), from the table's back edge down to the medium's foot: the
                // bare table and wall exactly as with nothing on it, no box where the box stood.
                let (x0, x1) = (card[0].max(0) as usize, (m[0] - m[2] / 4 - 8).max(0) as usize);
                let (y0, y1) = ((m[1] - m[3]).max(0) as usize, ((m[1] + m[3]) as usize).min(pic.h));
                let stands = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| pic.at(x, y) != empty.at(x, y)).count();
                assert_eq!(stands, 0, "{at}: {stands} pixels left of the medium differ from the empty table: something stands where the box stood");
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
            for words in ["Chrono Trigger", "Continue", "Save slots", "Load · 1", "Slot 2", "Load · 3", "Slot 4", "Save here"] {
                assert!(seen.contains(words), "{at}: no \"{words}\"\n{seen}");
            }
            assert!(!seen.contains("\nEmpty\n") && !seen.ends_with("\nEmpty"), "{at}: empty slot should say Save here, not Empty\n{seen}");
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
            // Filled slot 1 ("Load · 1") and empty slot 2 ("Slot 2") render visibly distinct footer strips.
            let with_ref = &with;
            let footer_px = |r: &[i32; 4]| -> Vec<[u8; 3]> {
                let (x0, x1) = (to_pic(r[0] + 6), to_pic(r[0] + r[2] - 6));
                let (y0, y1) = (to_pic(r[1] + r[3] * 3 / 4), to_pic(r[1] + r[3] - 4));
                (y0..y1).flat_map(|y| (x0..x1).map(move |x| with_ref.at(x, y))).collect()
            };
            let f1 = footer_px(&slots[0]);
            let f2 = footer_px(&slots[1]);
            let diff_px = f1.iter().zip(&f2).filter(|(a, b)| a != b).count();
            assert!(diff_px > 20, "{at}: filled slot footer ('Load · 1') must differ visibly from empty footer ('Slot 2'), only {diff_px} px differ");
            // On another page of the menu: the calm deck, the same above the controls' window.
            let (_, _, calm) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono", "en", size, &envs);
            let differ: Vec<usize> = (0..with.h).filter(|&y| (0..with.w).any(|x| with.at(x, y) != calm.at(x, y))).collect();
            assert!(!differ.is_empty(), "{at}: the controls show only on the main page");
            assert!(differ[0] >= to_pic(cont[1] - h / 20), "{at}: the calm deck differs from row {}, above the controls (Continue at {})", differ[0], to_pic(cont[1]));
            assert!(calm.colours((0.30, 0.70), (0.05, 0.30)) > 24, "{at}: the console with the game in it stays in sight");
        }
    }
    // Non-English translations on Duo Large + Retro: empty says "Save here" in that language, filled says "Load · N", zero clipping/overlap.
    for (lang, save_here, load1, slot2) in [
        ("de", "Hier speichern", "Laden · 1", "Platz 2"),
        ("es", "Guardar aquí", "Cargar · 1", "Ranura 2"),
        ("fr", "Sauver ici", "Charger · 1", "Slot 2"),
        ("ja", "ここにセーブ", "ロード · 1", "スロット 2"),
    ] {
        let envs = [
            ("POCKETUI_ANDROID_PROFILE", "1"),
            ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1),
            ("POCKETUI_STATES", states.as_str()),
            ("POCKETUI_TEXT_SIZE", "large"),
            ("POCKETUI_RETRO", "cocoa"),
        ];
        let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:lower:snes:chrono:continue", lang, "1280x960", &envs);
        assert!(problems.trim().is_empty(), "{lang} Large Retro lower slots: {problems}");
        let joined = seen.replace('\n', " ");
        assert!(joined.contains(save_here) || save_here.split_whitespace().all(|w| seen.contains(w)), "{lang}: missing {save_here:?}\n{seen}");
        assert!(seen.contains(load1), "{lang}: missing {load1:?}\n{seen}");
        assert!(seen.contains(slot2), "{lang}: missing {slot2:?}\n{seen}");
    }
}

/// While a one-screen game of our player runs, the lower panel's companion deck (`companion_deck`): the game's first
/// four save slots with their own pictures (the game's files as the player reads them) and Save and Load, Fast-forward,
/// Screenshot, Mute, Pause menu and Screen off, and tabs for the game's reading and its achievements. Every place a
/// thumb's 9 mm at least, on the panel and clear of the others, every word whole, on the Retroid Pocket Duo's lower
/// panel and a 16:9 one in Normal and Large, Retro and Barlow, and in German. Screen off is black, every pixel.
#[test]
fn the_companion_deck_shows_the_games_slots_and_its_buttons_while_it_plays() {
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
    let names = ["companion-deck", "companion-reading", "companion-achievements", "companion-off", "companion-ff", "companion-screenshot", "companion-mute", "companion-pause"];
    for (size, dpi) in [ANDROID_LOWER[0], ("1280x960", "320.0,320.0,320"), ("1920x1080", "398.0,398.0,400")] {
        let (w, h): (i32, i32) = (size.split_once('x').unwrap().0.parse().unwrap(), size.split_once('x').unwrap().1.parse().unwrap());
        let mm = dpi.split(',').next().unwrap().parse::<f32>().unwrap() / 25.4;
        for (style, text) in [("retro", "normal"), ("barlow", "large"), ("retro", "large"), ("barlow", "normal")] {
            let at = format!("{size} at {dpi} {style} {text}");
            let look = if style == "retro" { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") };
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1"), ("POCKETUI_STATES", states.as_str()), ("POCKETUI_TEXT_SIZE", text), look];
            let (seen, problems, pic) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono", "en", size, &envs);
            assert!(problems.trim().is_empty(), "{at}: {problems}");
            for words in ["Deck", "Manual & notes", "Achievements", "Screen off", "Save slots", "Chrono Trigger", "Slot 1", "Slot 2", "Slot 3", "Slot 4", "Fast-forward", "Screenshot", "Mute", "Pause menu", "Empty"] {
                assert!(seen.contains(words), "{at}: no \"{words}\"\n{seen}");
            }
            let (cw, ch) = canvas().unwrap_or((w, h));
            assert_eq!((cw, ch), (w, h), "{at}: the deck is painted at the panel's own pixels");
            let mut places: Vec<(String, [i32; 4])> = names.iter().map(|n| (n.to_string(), mark(n).unwrap_or_else(|| panic!("{at}: no {n}")))).collect();
            for i in 1..=4 {
                for kind in ["save", "load"] {
                    let n = format!("companion-{kind}{i}");
                    places.push((n.clone(), mark(&n).unwrap_or_else(|| panic!("{at}: no {n}"))));
                }
            }
            let apart = |a: &[i32; 4], b: &[i32; 4]| a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1];
            for (i, (n, r)) in places.iter().enumerate() {
                assert!(r[0] >= 0 && r[1] >= 0 && r[0] + r[2] <= w && r[1] + r[3] <= h, "{at}: {n} {r:?} off the panel");
                assert!(r[2] as f32 >= 8.9 * mm && r[3] as f32 >= 8.9 * mm, "{at}: {n} {r:?} smaller than a thumb ({mm:.1} px a mm)");
                for (m, o) in &places[i + 1..] {
                    assert!(apart(r, o), "{at}: {n} {r:?} meets {m} {o:?}");
                }
            }
            // Slot 1's card shows its save's own picture (green), above its buttons; slot 2's none.
            let green = |r: [i32; 4], up: i32| {
                let (x0, x1, y1) = (r[0].max(0) as usize, (r[0] + r[2]).min(w) as usize, r[1].max(0) as usize);
                let y0 = (r[1] - up).max(0) as usize;
                (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| pic.at(x, y) == [0, 255, 0]).count()
            };
            let save1 = mark("companion-save1").unwrap();
            let save2 = mark("companion-save2").unwrap();
            assert!(green(save1, h / 3) > 2000, "{at}: slot 1 doesn't show its saved picture");
            assert_eq!(green(save2, h / 3), 0, "{at}: slot 2 is empty");
        }
    }
    let duo = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_STATES", states.as_str()), ("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_RETRO", "cocoa")];
    // German, Large, Retro: every word in German and whole.
    let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono", "de", "1280x960", &duo);
    assert!(problems.trim().is_empty(), "de: {problems}");
    for words in ["Spielstände", "Platz 2", "Vorspulen", "Pausenmenü", "Bildschirm aus", "Leer", "Erfolge"] {
        assert!(seen.contains(words), "de: no \"{words}\"\n{seen}");
    }
    assert!(!seen.contains('…'), "de: a word cut on the deck\n{seen}");
    // A first Load tap lights it and says what the second does; Hardcore says why slots are off.
    let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:lit", "en", "1280x960", &duo);
    assert!(problems.trim().is_empty() && seen.contains("Load?") && seen.contains("Tap Load again to go back to slot 1."), "lit: {problems}\n{seen}");
    let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:hardcore", "en", "1280x960", &duo);
    assert!(seen.contains("Save states are off in Hardcore"), "hardcore:\n{seen}");
    // Fast-forward and Mute on: lit, and Mute says Muted.
    let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:on", "en", "1280x960", &duo);
    assert!(seen.contains("Muted"), "on:\n{seen}");
    // The achievements page: the tally and the list; before the session knows the game, what it is doing.
    for size in ["1280x960", "1920x1080"] {
        let (seen, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:achievements", "en", size, &duo);
        assert!(problems.trim().is_empty(), "achievements {size}: {problems}");
        assert!(seen.contains(" / ") && seen.contains("points"), "achievements {size}: no tally\n{seen}");
    }
    let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:achievements-loading", "en", "1280x960", &duo);
    assert!(seen.contains("Looking up this game on RetroAchievements"), "loading:\n{seen}");
    // A game with nothing to read and no RetroAchievements: no tabs for them.
    let (seen, _, _) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:bare", "en", "1280x960", &duo);
    assert!(!seen.contains("Manual & notes") && !seen.contains("Achievements") && seen.contains("Save slots"), "bare:\n{seen}");
    // Screen off: every pixel black.
    let (_, _, off) = shot_with(tmp.path(), stub.as_ref(), "second:companion:snes:chrono:off", "en", "1280x960", &duo);
    assert!((0..off.h).all(|y| (0..off.w).all(|x| off.at(x, y) == [0, 0, 0])), "Screen off must be pure black");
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

/// However wide its console lies on the table, the game's medium stays on the table beside it, clear of it, and the
/// two stay inside the table's width as one centred group at every Android lower panel (the AYN Thor's 1240x1080 once
/// lost the GBA's box under a wide console's picture; the calm table keeps the same promise for the medium).
#[test]
fn a_wide_console_never_pushes_the_medium_off_the_table() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let panels = [ANDROID_LOWER[0], ANDROID_LOWER[1], ANDROID_LOWER[2], ("1920x1080", "398.0,398.0,400"), ("1344x1892", "401,401,400")];
    for (size, dpi) in panels {
        for game in ["gba:advance wars", "psp:burnout dominator", "nds:chrono", "snes:chrono", "psx:castlevania", "xbox:halo 2"] {
            let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi), ("POCKETUI_SHARES", "1")];
            let (_, problems, pic) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", size, &envs);
            let at = format!("{size} {game}");
            assert!(problems.trim().is_empty(), "{at}: {problems}");
            assert!(mark("deck-box").is_none(), "{at}: a box on the table again");
            let console = mark("deck-console").unwrap_or_else(|| panic!("{at}: no console"));
            let card = mark("deck-card").unwrap_or_else(|| panic!("{at}: no info card"));
            let m = mark("deck-medium").unwrap_or_else(|| panic!("{at}: no medium on the table"));
            assert!(m[2] >= pic.w as i32 / 30, "{at}: the medium shrank to {} of {} px", m[2], pic.w);
            assert!(m[0] >= card[0] && m[0] + m[2] <= console[0], "{at}: the medium {m:?} leaves the table or lies on the console {console:?}");
            assert!(console[0] + console[2] <= card[0] + card[2] + pic.w as i32 / 100, "{at}: the console {console:?} runs off the table {card:?}");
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

#[test]
fn the_desk_lamps_leave_room_for_the_game() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for era in ["firefly", "eighties", "nineties", "two-thousands"] {
        let envs = [("POCKETUI_RETRO", era), ("POCKETUI_SHARES", "1")];
        let (_, _, pic) = shot_with(tmp.path(), stub.as_ref(), "second:game:nds:chrono", "en", "1280x960", &envs);
        let [lx, ly, lw, lh] = mark("deck-lamp").expect("room lamp");
        let [mx, _, _, _] = mark("deck-medium").expect("game card");
        let console = mark("deck-console").expect("open handheld");
        let [_, strip, _, _] = mark("deck-card").expect("title");
        assert!(lh > 0 && lh <= pic.h as i32 / 5 && lx + lw < mx && ly > 0, "{era}: lamp {lw}x{lh} at {lx},{ly}");
        // The open DS: its lid stands over its seen box (the closed frame's), up to the open frame's top.
        let (_, open, (_, oy)) = deck_rig_frame("nds", (1280, 960), console);
        let top = (0..open.h).find(|&y| (0..open.w).any(|x| open.px[(y * open.w + x) as usize] >> 24 > 128)).unwrap() as i32;
        let (cy, ch) = (oy + top, console[1] + console[3] - oy - top);
        assert!(cy > 0 && cy + ch < strip && ch > pic.h as i32 * 46 / 100, "{era}: handheld {cy}+{ch}, strip {strip}");
    }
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
    for (sys_id, game) in [("nds", "nds:chrono"), ("gba", "gba:advance wars"), ("gb", "gb:tetris")] {
        let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        // The shelf start's rig, the frame it draws its display on (the DS stands open) where it is drawn.
        let at = mark("deck-console").unwrap_or_else(|| panic!("{sys_id}: no deck-console mark"));
        let (_, sp, (cx, cy)) = deck_rig_frame(sys_id, (1280, 960), at);
        let (cw, ch) = (sp.w as i32, sp.h as i32);
        let base_alpha = |col: i32, r: i32| sp.px[(r as u32 * sp.w + col as u32) as usize] >> 24;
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
            // A scissor gap shows the wall exactly as at rest; the medium (a dark cartridge before the dark wall too) differs.
            .filter(|&&(x, y_top)| (1..=6).any(|d| y_top >= d && sinking.at(x, y_top - d) != rest.at(x, y_top - d)))
            .count();
        assert!(
            touching * 100 >= mid.len() * 85,
            "{sys_id} start-sink: only {touching}/{} medium columns reach the sloped console top edge (scissor gap)",
            mid.len()
        );

        let (_, _, hovering) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:900"), "en", "1280x960", &envs);
        assert_insertion_along_axes(sys_id, &rest, &hovering, &sinking);

        // Eject at 190 ms: rising out of the rear slot (`sink` mid-way). Accounting for uniform fade, no cartridge overwrites the console body.
        let em = pocket_ui::console_deck::eject_moment(std::time::Duration::from_millis(190), true);
        assert!(em.sink > 0.05 && em.sink < 0.95 && em.fly >= 1.0, "{sys_id}: eject test moment must be mid-rise: {em:?}");
        let efade = em.fade;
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
    let (_, nds_sp, (cx, cy)) = deck_rig_frame("nds", (1280, 960), mark("deck-console").unwrap());
    let (cw, ch) = (nds_sp.w as i32, nds_sp.h as i32);
    let (_, _, seated) = shot_with(tmp.path(), stub.as_ref(), "second:start:nds:chrono:1200", "en", "1280x960", &envs);
    let mut peeking = 0usize;
    for col in 0..cw {
        let Some(top) = (0..ch).find(|&r| nds_sp.px[(r as u32 * nds_sp.w + col as u32) as usize] >> 24 > 128) else { continue };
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

/// Bottom-slot clamshell handhelds (GBA SP Pearl Blue pixel-art rig): the clamshell lid opens from closed rest
/// (`closed -> half -> open`), the cartridge glides cleanly behind the lower shell edge, the green power LED and
/// isometric LCD wake glow illuminate, and eject closes the clamshell cleanly back to rest.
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
    std::fs::write(&settings_path, settings.to_string()).unwrap();

    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:gba:advance wars", "en", "1280x960", &envs);
    let [cx, cy, cw, ch] = mark("deck-console").expect("gba-sp deck-console mark");
    let room = pocket_ui::console_deck::layout(1280, 960).console_room;
    let blocks = pocket_ui::insert_scene::rig_blocks_in("gba-sp", pocket_ui::media::Game::Gba, room).expect("gba-sp blocks");
    let rig = pocket_ui::insert_scene::Rigged::cached_scaled("gba-sp", pocket_ui::media::Game::Gba, blocks).expect("gba-sp rig");
    assert!(rig.pixel.is_some(), "gba-sp must use its registered pixel-art clamshell rig");
    let (_sx0, _sy0, sw, sh) = rig.seen_rect();
    assert_eq!((sw, sh), (cw, ch), "gba-sp rig matches mark");

    // At 900 ms (open clamshell), the lid has swung visibly open above the closed clamshell resting silhouette.
    let (_, _, open) = shot_with(tmp.path(), stub.as_ref(), "second:start:gba:advance wars:900", "en", "1280x960", &envs);
    let mut lid_changed = 0usize;
    let y_hi = cy.max(0) as usize;
    let y_lo = cy.saturating_sub(220).max(0) as usize;
    let x_lo = cx.max(0) as usize;
    let x_hi = (cx + cw + 140).min(rest.w as i32) as usize;
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if diff(open.at(x, y), rest.at(x, y)) {
                lid_changed += 1;
            }
        }
    }
    assert!(lid_changed > 3000, "gba-sp pixel clamshell must swing open above the lower shell (changed {lid_changed} px)");

    // Seated + power on (1420 ms): display wakes and glows inside the open lid without corrupting rest symmetry.
    let (_, _, lit) = shot_with(tmp.path(), stub.as_ref(), "second:start:gba:advance wars:1420", "en", "1280x960", &envs);
    let mut glow_changed = 0usize;
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if diff(lit.at(x, y), open.at(x, y)) {
                glow_changed += 1;
            }
        }
    }
    assert!(glow_changed > 500, "gba-sp LCD backlight glow must illuminate on power-on (changed {glow_changed} px)");

    // Eject returns cleanly to the closed clamshell rest frame.
    let (_, _, eject_end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:gba:advance wars:3000", "en", "1280x960", &envs);
    assert_eq!(eject_end.px, rest.px, "gba-sp eject must close the clamshell and return bit-for-bit to rest");
}

/// The console deck uses registered pixel-art multi-frame rigs for PS1, GameCube, and GBA SP, and renders crisp
/// pixel-art console sprites from `assets/systems/` (matching the top shelf) for all other systems (PS2, PS3, SNES,
/// N64, PSP, etc.) instead of legacy photo-cutout rigs.
#[test]
fn the_deck_uses_real_insert_rig_mechanisms_across_console_types() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 18);

    // 1. GameCube & PS1 (registered pixel-art lid rigs): lid opens visibly above closed silhouette at 740 ms and closes by 1495 ms.
    for (sys, game) in [("gamecube", "gamecube:mario kart"), ("psx", "psx:castlevania")] {
        assert!(pocket_ui::insert_rig::is_pixel_rig(sys, pocket_ui::media::Game::of(sys, "x.chd")), "{sys}: must be pixel rig");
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
        assert!(lid_open_px > 1200, "{sys}: pixel-art lid must flip open above the console at 740 ms (changed {lid_open_px} px)");
        assert!(lid_still_open * 10 < lid_open_px, "{sys}: pixel-art lid must shut cleanly by 1495 ms ({lid_still_open} vs {lid_open_px})");
        let (_, _, end) = shot_with(tmp.path(), stub.as_ref(), &format!("second:eject:{game}:3000"), "en", "1280x960", &envs);
        assert_eq!(end.px, rest.px, "{sys}: eject returns bit-for-bit to rest");
    }

    // 2. Wave D/E registered pixel-art rigs (PS2 tray, SNES cart seat, PS3 slot-in feed) animate cleanly on the deck.
    for (sys, game, label) in [
        ("ps2", "ps2:burnout 3", "Burnout 3"),
        ("snes", "snes:chrono", "Chrono"),
        ("ps3", "ps3:demon", "Demon's Souls"),
    ] {
        assert!(pocket_ui::insert_rig::is_pixel_rig(sys, pocket_ui::media::Game::of(sys, "x.rom")), "{sys}: registered pixel-art rig");
        assert!(pocket_ui::insert_rig::is_desk_pixel_rig(sys, pocket_ui::media::Game::of(sys, "x.rom")), "{sys}: animated pixel-art rig on deck");
        let (seen, problems, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        assert!(seen.contains(label) && problems.trim().is_empty(), "{sys} rest: {problems}\n{seen}");
        assert!(mark("deck-console").is_some(), "{sys}: console mark");
        let (_, _, start) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:500"), "en", "1280x960", &envs);
        assert_ne!(start.px, rest.px, "{sys} animates start");
        let (_, _, end) = shot_with(tmp.path(), stub.as_ref(), &format!("second:eject:{game}:3000"), "en", "1280x960", &envs);
        assert_eq!(end.px, rest.px, "{sys} eject returns bit-for-bit to rest");
    }

    // 3. The Xbox's own pixel-art rig (tray, disc, green ring) animates on the deck across Rest, Start, and Eject.
    assert!(pocket_ui::insert_rig::is_desk_pixel_rig("xbox", pocket_ui::media::Game::Disc), "xbox: animated pixel-art rig on deck");
    let (seen, problems, rest) = shot_with(tmp.path(), stub.as_ref(), "second:game:xbox:halo 2", "en", "1280x960", &envs);
    assert!(seen.contains("Halo 2") && problems.trim().is_empty(), "xbox rest: {problems}\n{seen}");
    assert!(mark("deck-console").is_some(), "xbox: console mark");
    let (_, _, start) = shot_with(tmp.path(), stub.as_ref(), "second:start:xbox:halo 2:500", "en", "1280x960", &envs);
    assert_ne!(start.px, rest.px, "xbox animates start");
    let (_, _, end) = shot_with(tmp.path(), stub.as_ref(), "second:eject:xbox:halo 2:3000", "en", "1280x960", &envs);
    assert_eq!(end.px, rest.px, "xbox eject returns bit-for-bit to rest");
}

/// All layered niche console rigs (cartridge, tray, lid, floppy, tape, bottom-slot, and Atari 800 .car)
/// render their real `rig.json` mechanisms on the dual-screen desk without clipping at 1080p, while
/// Atari 800 disk images (.atr) stay calm with no cartridge.
#[test]
fn niche_console_rigs_render_and_animate_on_the_dual_screen_desk() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("settings.json"),
        r#"{"onboarded":true,"theme":"shelf","animations":"cozy","motion":"full","font":"retro","colours":"cocoa","appearance":"dark"}"#,
    )
    .unwrap();
    let cases = [
        ("3do", "Road Rash.chd", "road", true),
        ("neocd", "King of Fighters 98.chd", "king", true),
        ("pcenginecd", "Rondo of Blood.chd", "rondo", true),
        ("atarijaguar", "Tempest 2000.j64", "tempest", true),
        ("sega32x", "Knuckles Chaotix.32x", "knuckles", true),
        ("c64", "Turrican.d64", "turrican", true),
        ("virtualboy", "Wario Land.vb", "wario", true),
        ("vectrex", "Mine Storm.vec", "mine", true),
        ("zxspectrum", "Jet Set Willy.tzx", "jet", true),
        ("atari800", "Star Raiders.car", "star", true),
    ];
    let mut es = String::from("<systemList>\n");
    for (sys, rom, _, _) in cases {
        let dir = tmp.path().join("roms").join(sys);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(rom), b"").unwrap();
        if sys == "atari800" {
            std::fs::write(dir.join("Archon.atr"), b"").unwrap();
            es.push_str(&format!(
                "<system><name>{sys}</name><fullname>{sys}</fullname><path>{}</path><extension>.car .atr</extension></system>\n",
                dir.display()
            ));
        } else {
            let ext = rom.rsplit_once('.').unwrap().1;
            es.push_str(&format!(
                "<system><name>{sys}</name><fullname>{sys}</fullname><path>{}</path><extension>.{ext}</extension></system>\n",
                dir.display()
            ));
        }
    }
    es.push_str("</systemList>\n");
    std::fs::write(tmp.path().join("es_systems.cfg"), es).unwrap();

    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    for (sys, rom, key, has_medium) in cases {
        let game = pocket_ui::media::Game::of(sys, rom);
        assert!(pocket_ui::insert_rig::is_desk_pixel_rig(sys, game), "{sys} ({rom}): must use desk rig");
        let (_, problems, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{sys}:{key}"), "en", "1920x1080", &envs);
        assert!(problems.trim().is_empty(), "{sys} rest text problems: {problems}");
        let [cx, cy, cw, ch] = mark("deck-console").unwrap_or_else(|| panic!("{sys}: missing deck-console mark"));
        assert!(cx >= 0 && cy >= 0 && cx + cw <= 1920 && cy + ch < 1080, "{sys}: console mark out of bounds {:?}", [cx, cy, cw, ch]);
        if has_medium {
            assert!(mark("deck-medium").is_some(), "{sys}: missing deck-medium at rest");
        }
        let (_, _, hover) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{sys}:{key}:900"), "en", "1920x1080", &envs);
        assert!((0..rest.w).all(|x| hover.at(x, 0) == rest.at(x, 0)), "{sys}: hover at 900 ms clipped top edge");
        assert_ne!(hover.px, rest.px, "{sys}: must animate at 900 ms");
        let (_, _, eject) = shot_with(tmp.path(), stub.as_ref(), &format!("second:eject:{sys}:{key}:3000"), "en", "1920x1080", &envs);
        assert_eq!(eject.px, rest.px, "{sys}: eject returns bit-for-bit to rest");
        let (_, p_prob, paused) = shot_with(tmp.path(), stub.as_ref(), &format!("second:pause:{sys}:{key}"), "en", "1920x1080", &envs);
        assert!(p_prob.trim().is_empty(), "{sys} pause text problems: {p_prob}");
        let [px, py, pw, ph] = mark("pause-console").unwrap_or_else(|| panic!("{sys}: missing pause-console mark"));
        assert!(px >= 0 && py >= 0 && px + pw <= 1920 && py + ph < 1080, "{sys}: pause console mark out of bounds {:?}", [px, py, pw, ph]);
        assert!((0..paused.w).all(|x| paused.at(x, 0) == paused.at(0, 0)), "{sys}: paused rig clipped top edge");
    }

    // Atari 800 disk images (.atr) have no cartridge rig and show no medium on the desk.
    assert!(!pocket_ui::insert_rig::is_desk_pixel_rig("atari800", pocket_ui::media::Game::of("atari800", "Archon.atr")));
    let (_, problems, _) = shot_with(tmp.path(), stub.as_ref(), "second:game:atari800:archon", "en", "1920x1080", &envs);
    assert!(problems.trim().is_empty(), "atari800 .atr rest: {problems}");
    assert!(mark("deck-console").is_some(), "atari800 .atr: console shown");
    assert!(mark("deck-medium").is_none(), "atari800 .atr: must not show a cartridge on the table");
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
    // The idle reference must have the same desk: a single panel also draws the console above.
    for (label, android) in [("linux-dual", false), ("android-dual", true)] {
        let mut base = vec![("POCKETUI_ROOM_TIME", "07:00"), ("POCKETUI_SECOND_OUTPUT", "HEADLESS-2")];
        if android { base.push(("POCKETUI_ANDROID_PROFILE", "1")); }
        let (_, _, base_shelf) = shot_with(tmp.path(), stub.as_ref(), "cabinet:", "en", "1024x768", &base);
        let mut extra = base;
        extra.push(("POCKETUI_SNAPSHOT_EJECT_MS", "700"));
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

/// While the deck below shows the selection, a system's case on the upper shelf leaves its console off its front: the
/// console stands once, larger, on the table below (it stood on both screens before). Its name stays on the front. A
/// game's case is the same picture with or without the deck, and with no deck the system's front shows its console.
#[test]
fn the_upper_shelf_never_shows_the_deck_s_console_a_second_time() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let deck = [("POCKETUI_SECOND_OUTPUT", "DSI-2")];
    // The selected case's front stands at the top left of the Shelf look (its upper part: where a system's console is).
    let front = ((0.06, 0.22), (0.17, 0.36));
    let (seen, _, with) = shot_with(tmp.path(), stub.as_ref(), "shelf:psx:shelf", "en", "1280x720", &deck);
    let (_, _, without) = shot_with(tmp.path(), stub.as_ref(), "shelf:psx:shelf", "en", "1280x720", &[]);
    assert!(seen.contains("PlayStation"), "the system's name stays\n{seen}");
    let (c_with, c_without) = (with.colours(front.0, front.1), without.colours(front.0, front.1));
    assert!(c_without >= c_with + 12, "the console on the front: {c_without} colours alone, {c_with} with the deck below (should be gone)");
    let (_, _, game_with) = shot_with(tmp.path(), stub.as_ref(), "shelf:psx:shelf:games:0", "en", "1280x720", &deck);
    let (_, _, game_without) = shot_with(tmp.path(), stub.as_ref(), "shelf:psx:shelf:games:0", "en", "1280x720", &[]);
    let (x0, x1, y0, y1) = ((0.06 * 1280.0) as usize, (0.22 * 1280.0) as usize, (0.15 * 720.0) as usize, (0.55 * 720.0) as usize);
    let changed = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| game_with.at(x, y) != game_without.at(x, y)).count();
    assert_eq!(changed, 0, "a game's case front changed with the deck below ({changed} pixels)");
}

/// The desk below shows the hardware, so the board above never shows it twice: a home console's game keeps its TV for
/// the picture, the console only below; a handheld game's handheld stands below with the picture in its own display, so
/// the board above shows neither it nor a TV (tests/dual_screen_handheld_board.rs walks every handheld system).
#[test]
fn cabinet_game_rows_leave_the_hardware_to_the_desk_and_the_tv_to_home_consoles() {
    let tmp = library();
    let stub = wayland(tmp.path());
    // By day: after dark the TV extra dims the whole room a little (`App::tv_dark`), the frame without it is lighter.
    let day = ("POCKETUI_ROOM_TIME", "12:00");
    let settings_path = tmp.path().join("data/settings.json");
    let settings = std::fs::read_to_string(&settings_path).unwrap_or_else(|_| "{}".into());
    for (system, tv) in [("gba", false), ("nds", false), ("snes", true), ("psx", true)] {
        let state = format!("shelf:{system}:cabinet:games:0");
        let shot = |envs: &[(&str, &str)]| shot_with(tmp.path(), stub.as_ref(), &state, "en", "1920x1080", envs).2;
        let alone = shot(&[day]);
        let desk = shot(&[day, ("POCKETUI_SECOND_OUTPUT", "DSI-2")]);
        let board = || (125..610).flat_map(|y| (900..1880).map(move |x| (x, y)));
        let changed = board().filter(|&(x, y)| alone.at(x, y) != desk.at(x, y)).count();
        assert!(changed > 1500, "{system}: duplicate hardware still on the board ({changed} pixels changed)");
        if tv {
            let colours = desk.colours((0.76, 0.96), (0.13, 0.54));
            assert!(colours > 12, "{system}: the TV disappeared ({colours} colours)");
        } else {
            // The board as with Settings › Look › Cozy extras › TV on the cabinet off: nothing stands there.
            let mut off: serde_json::Value = serde_json::from_str(&settings).unwrap_or_else(|_| serde_json::json!({}));
            off["extras"] = serde_json::json!({"cabinet_tv": false});
            std::fs::write(&settings_path, off.to_string()).unwrap();
            let bare = shot(&[day, ("POCKETUI_SECOND_OUTPUT", "DSI-2")]);
            std::fs::write(&settings_path, &settings).unwrap();
            let place = || (125..610).flat_map(|y| (1459..1880).map(move |x| (x, y)));
            let left = place().filter(|&(x, y)| desk.at(x, y) != bare.at(x, y)).count();
            assert_eq!(left, 0, "{system}: a TV or a second handheld on the board ({left} pixels)");
        }
    }
}

/// A on the table starts from the very picture at rest: the console the deck shows at rest (its pixel-art rig's closed
/// frame, the PlayStation's and the GameCube's included) is the one the start begins with, pixel for pixel, in the same
/// place (no controller or console popping in or out, no jump), for disc, cartridge and handheld rigs alike.
#[test]
fn a_starts_from_the_resting_console_without_a_jump() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", "398.0,398.0,400"), ("POCKETUI_SHARES", "1")];
    for game in ["psx:castlevania", "gamecube:mario kart", "xbox:halo 2", "snes:chrono", "gb:tetris", "n64:mario kart"] {
        let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1920x1080", &envs);
        let at_rest = mark("deck-console").unwrap_or_else(|| panic!("{game}: no console at rest"));
        let (_, _, start) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:0"), "en", "1920x1080", &envs);
        let at_a = mark("deck-console").unwrap_or_else(|| panic!("{game}: no console at A"));
        assert_eq!(at_rest, at_a, "{game}: the console moved at A");
        let [x, y, w, h] = at_rest.map(|v| v as usize);
        let changed = (y..(y + h).min(rest.h)).flat_map(|py| (x..(x + w).min(rest.w)).map(move |px| (px, py))).filter(|&(px, py)| rest.at(px, py) != start.at(px, py)).count();
        assert_eq!(changed, 0, "{game}: {changed} console pixels differ between rest and the start's first frame");
    }
}

/// Discs keep their real sizes against their consoles on the calm table: a 12 cm disc beside a PlayStation is under half
/// of the console's width (it is 27 cm wide), never a coin; beside an upright PS2 or the Xbox it is still a whole disc;
/// an 8 cm GameCube mini disc is visibly smaller than any 12 cm disc and about half of the GameCube's width (15 cm).
/// Each lies on the table left of its console, never on it.
#[test]
fn optical_discs_keep_realistic_proportion_beside_upright_and_flat_consoles() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];

    shot_with(tmp.path(), stub.as_ref(), "second:game:gamecube:mario kart", "en", "1280x960", &envs);
    let gc_med = mark("deck-medium").expect("gamecube mini disc");
    let gc_con = mark("deck-console").expect("gamecube console");
    assert!(mark("deck-box").is_none(), "gamecube: a box on the table again");
    assert!(gc_med[2] * 100 >= gc_con[2] * 34 && gc_med[2] * 100 <= gc_con[2] * 60, "gamecube mini disc {gc_med:?} vs console {gc_con:?}");
    assert!(gc_med[0] + gc_med[2] <= gc_con[0], "gamecube mini disc {gc_med:?} lies on the console {gc_con:?}");

    for (sys, game) in [("ps2", "ps2:burnout 3"), ("psx", "psx:castlevania"), ("xbox", "xbox:halo 2")] {
        shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        let m = mark("deck-medium").unwrap_or_else(|| panic!("{sys}: no disc"));
        let c = mark("deck-console").unwrap_or_else(|| panic!("{sys}: no console"));
        assert!(m[2] * 100 >= c[2] * 22 && m[2] * 100 <= c[2] * 70, "{sys}: 12 cm disc {m:?} against its console {c:?}");
        assert!(m[2] * 100 >= gc_med[2] * 125, "{sys}: 12 cm disc ({}) must be clearly wider than the 8 cm mini disc ({})", m[2], gc_med[2]);
        assert!(m[0] + m[2] <= c[0], "{sys}: disc {m:?} overlaps console {c:?}");
    }
}

/// A PNG `w` x `h`, its top half `top` and its bottom half `bottom` (a DS frame as an emulator keeps its two screens).
fn two_png(path: &Path, w: u32, h: u32, top: [u8; 3], bottom: [u8; 3]) {
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = (0..w * h).flat_map(|i| if i / w < h / 2 { top } else { bottom }).collect();
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

/// Red, green or blue as a player sees it (a clear majority over the other two channels).
fn hue([r, g, b]: [u8; 3]) -> Option<char> {
    let (r, g, b) = (r as i32, g as i32, b as i32);
    if r > 150 && r > g + 80 && r > b + 80 {
        Some('r')
    } else if g > 150 && g > r + 80 && g > b + 80 {
        Some('g')
    } else if b > 150 && b > r + 80 && b > g + 80 {
        Some('b')
    } else {
        None
    }
}

/// A handheld on the deck (Retroid Pocket Duo's 1280x960 lower panel) shows the game's picture in its display, as the
/// upper screen's handheld does: a DS game's frame in both of the DS's tilted screens (its top half above, its bottom
/// half below), a GBA game's in the GBA's. While the card goes in behind the console the display keeps its picture pixel
/// for pixel (the console with its picture is painted over the card). A game without a picture keeps the console's own
/// dark display: no colour laid over it.
#[test]
fn a_handheld_on_the_deck_shows_its_game_on_its_display() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let snaps = tmp.path().join("data").join("snaps");
    for system in ["nds", "gba"] {
        std::fs::create_dir_all(snaps.join(system)).unwrap();
    }
    two_png(&snaps.join("nds").join("Chrono Trigger (USA) (En,Fr).png"), 256, 384, [224, 32, 32], [32, 32, 224]);
    plain_png(&snaps.join("gba").join("Advance Wars (USA) (Rev 1).png"), 240, 160, [32, 208, 32]);
    // The display's pixels on the screen: the glass of the deck's rig (the shelf start's) where its frame was painted.
    let glass_of = |system: &str| {
        let at = mark("deck-console").unwrap_or_else(|| panic!("{system}: no deck-console mark"));
        let (rig, sp, (ox, oy)) = deck_rig_frame(system, (1280, 960), at);
        let glass = pocket_ui::console_deck::rig_glass(&rig).unwrap_or_else(|| panic!("{system}: its display"));
        let (gx, gy, gw, gh) = glass.at;
        let fw = sp.w as i32;
        let px: Vec<(usize, usize, u32)> = (0..gh)
            .flat_map(|y| (0..gw).map(move |x| (x, y)))
            .filter(|&(x, y)| glass.mask[(y * gw + x) as usize])
            .map(|(x, y)| ((ox + gx + x) as usize, (oy + gy + y) as usize, sp.px[((gy + y) * fw + gx + x) as usize]))
            .collect();
        px
    };
    for (system, game, dual) in [("nds", "nds:chrono", true), ("gba", "gba:advance wars", false)] {
        let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
        let glass = glass_of(system);
        let n = glass.len();
        let mut seen = std::collections::HashMap::<char, (usize, usize)>::new();
        for &(x, y, _) in &glass {
            if let Some(c) = hue(rest.at(x, y)) {
                let e = seen.entry(c).or_default();
                *e = (e.0 + 1, e.1 + y);
            }
        }
        let count = |c: char| seen.get(&c).map_or(0, |e| e.0);
        let mean_y = |c: char| seen.get(&c).map_or(0, |e| e.1 / e.0.max(1));
        if dual {
            let (red, blue) = (count('r'), count('b'));
            assert!(red * 4 >= n && blue * 4 >= n, "{system}: both screens show their half of the frame (red {red}, blue {blue} of {n})");
            assert!(red + blue >= n * 4 / 5, "{system}: the frame fills both screens ({} of {n})", red + blue);
            assert!(mean_y('r') < mean_y('b'), "{system}: the frame's top half in the top screen");
        } else {
            assert!(count('g') >= n * 4 / 5, "{system}: the game's picture fills the display ({} of {n})", count('g'));
        }
        // 1035 ms after A: over the slot, going in behind the console (fly 1, sink about 0.2), no light yet.
        let m = pocket_ui::console_deck::moment(std::time::Duration::from_millis(1035), true);
        assert!(m.fly >= 1.0 && m.sink > 0.1 && m.glow == 0.0 && m.fade == 0.0, "{m:?}");
        let (_, _, sinking) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:1035"), "en", "1280x960", &envs);
        let changed = glass.iter().filter(|&&(x, y, _)| sinking.at(x, y) != rest.at(x, y)).count();
        assert_eq!(changed, 0, "{system}: the display keeps its picture while the medium goes in behind the console");
    }
    // A DS game without a picture: the display as the console's picture has it.
    let (_, _, plain) = shot_with(tmp.path(), stub.as_ref(), "second:game:nds:new super mario", "en", "1280x960", &envs);
    let glass = glass_of("nds");
    let own = glass
        .iter()
        .filter(|&&(x, y, p)| {
            let got = plain.at(x, y);
            let want = [(p >> 16 & 0xff) as u8, (p >> 8 & 0xff) as u8, (p & 0xff) as u8];
            (0..3).all(|i| got[i].abs_diff(want[i]) <= 24)
        })
        .count();
    assert!(own * 100 >= glass.len() * 98, "nds without a picture: {own} of {} display pixels as the console's own", glass.len());
    assert!(glass.iter().all(|&(x, y, _)| hue(plain.at(x, y)).is_none()), "nds without a picture: nothing laid over its display");
}

/// The PSP on the deck (Retroid Pocket Duo's 1280x960 lower panel) is the one-screen start's rig: at rest it stands face
/// on, the game in its display, its UMD on the table left of it; at the start it turns round and its UMD goes into the
/// door at its back, as on the real PSP and on the shelf (one rig, one way in: before, the deck slid the UMD down
/// behind the PSP's front instead). The UMD leaves the table, and in, nothing of it shows over the PSP.
#[test]
fn the_psp_s_umd_goes_into_the_door_at_its_back_on_the_deck() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1), ("POCKETUI_SHARES", "1")];
    let diff = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    let game = "psp:burnout legends";
    let (_, _, rest) = shot_with(tmp.path(), stub.as_ref(), &format!("second:game:{game}"), "en", "1280x960", &envs);
    let umd = mark("deck-medium").expect("psp: its UMD lies on the table");
    let [cx, cy, cw, _] = mark("deck-console").expect("psp: the PSP stands on the table");
    assert!(umd[0] + umd[2] <= cx, "psp: the UMD lies beside the PSP, left of it: {umd:?} against x {cx}");
    assert!(deck_rig("psp", (1280, 960)).turns_over(), "psp: the deck's PSP turns round to its back, as the shelf start's");
    // On its way: off the table.
    let (_, _, going) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:1085"), "en", "1280x960", &envs);
    let on_table = (umd[1]..umd[1] + umd[3]).flat_map(|y| (umd[0]..umd[0] + umd[2]).map(move |x| (x as usize, y as usize))).filter(|&(x, y)| diff(going.at(x, y), rest.at(x, y))).count();
    assert!(on_table * 3 >= (umd[2] * umd[3]) as usize, "psp: the UMD has left the table on its way ({on_table} pixels changed)");
    // In (1480 ms, the door shut over it, before the fade): nothing of it over the PSP.
    let (_, _, inside) = shot_with(tmp.path(), stub.as_ref(), &format!("second:start:{game}:1480"), "en", "1280x960", &envs);
    let mut peeking = 0usize;
    for x in cx.max(0)..(cx + cw).min(rest.w as i32) {
        for y in (cy - 240).max(0)..(cy - 8).max(0) {
            if diff(inside.at(x as usize, y as usize), rest.at(x as usize, y as usize)) {
                peeking += 1;
            }
        }
    }
    assert!(peeking <= 10, "psp in: {peeking} UMD pixels still over the PSP");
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

/// A rear-slot handheld's cartridge or card goes in along the handheld's own axes (`console_deck::handheld_axes`): its top
/// edge runs parallel to the top edge of the handheld's screen, hovering and sinking alike (both corners meet the shell
/// together, never one dipping behind it while the other hangs in the air), and it moves down the handheld's sides, not
/// along its top. The pictures are tilted (the DS by 20 degrees, the GBA by 14); a cartridge square to the screen stood
/// crooked against them.
fn assert_insertion_along_axes(model: &str, rest: &Picture, hover: &Picture, sinking: &Picture) {
    // The deck draws the shelf start's rig: the axes of the frame its display is on.
    let rig = deck_rig(model, (1920, 1080));
    let (frame, _) = rig.display_frame().unwrap_or_else(|| panic!("{model}: its display frame"));
    let art = pocket_ui::system_art::Sprite { w: frame.w as u32, h: frame.h as u32, px: frame.px.clone() };
    let glass = pocket_ui::console_deck::rig_glass(&rig);
    let (u, v) = pocket_ui::console_deck::handheld_axes(&art, glass.as_ref()).unwrap_or_else(|| panic!("{model}: axes"));
    let want = u.1.atan2(u.0).to_degrees();
    let edge = |pic: &Picture| {
        let mut columns = Vec::new();
        // Over the upper half (the Lynx stands low and flat: its card goes in under the upper third).
        for x in pic.w * 2 / 5..pic.w * 4 / 5 {
            if let Some(y) = (0..pic.h / 2).find(|&y| {
                let (a, b) = (pic.at(x, y), rest.at(x, y));
                (0..3).any(|i| a[i].abs_diff(b[i]) > 2)
            }) {
                columns.push((x as f32, y as f32));
            }
        }
        let n = columns.len();
        assert!(n > 40, "{model}: missing cartridge above shell");
        // Its top edge: the median slope of columns well apart and where it runs, fitted again on the columns that lie
        // on it (a tilted cartridge's side shows below the edge, more of it while it hovers whole above the shell).
        let fit = |pts: &[(f32, f32)]| {
            let mut slopes = Vec::new();
            for (i, a) in pts.iter().enumerate() {
                for b in &pts[i + 1..] {
                    if b.0 - a.0 >= 12.0 {
                        slopes.push((b.1 - a.1) / (b.0 - a.0));
                    }
                }
            }
            slopes.sort_by(f32::total_cmp);
            let slope = slopes[slopes.len() / 2];
            let mut cuts: Vec<f32> = pts.iter().map(|p| p.1 - slope * p.0).collect();
            cuts.sort_by(f32::total_cmp);
            (slope, cuts[cuts.len() / 2])
        };
        let (mut slope, mut cut) = fit(&columns[n / 5..n * 4 / 5]);
        for _ in 0..3 {
            let on: Vec<(f32, f32)> = columns.iter().copied().filter(|p| (p.1 - slope * p.0 - cut).abs() <= 2.0).collect();
            if on.len() >= 8 {
                (slope, cut) = fit(&on);
            }
        }
        // Its highest corner: the same corner in every frame once it lies along the handheld.
        let corner = columns.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        (slope.atan().to_degrees(), corner)
    };
    let (a0, m0) = edge(hover);
    let (a1, m1) = edge(sinking);
    for (phase, a) in [("hovering", a0), ("sinking", a1)] {
        assert!((a - want).abs() <= 2.0, "{model} {phase}: cartridge edge at {a:.1} degrees, the handheld's top edge at {want:.1}");
    }
    // From hovering to sinking its corner goes down the sides (along `v`), hardly along the top edge (`u`).
    let d = (m1.0 - m0.0, m1.1 - m0.1);
    let det = u.0 * v.1 - u.1 * v.0;
    let (p, q) = ((d.0 * v.1 - d.1 * v.0) / det, (u.0 * d.1 - u.1 * d.0) / det);
    assert!(q > 4.0 && p.abs() <= 4.0, "{model}: rear slot drift ({p:.1} along the top edge, {q:.1} down the sides)");
}

/// The deck's rig for `model` on a `size` panel (its seen box at `mark`, `deck-console`), the frame its display is drawn on
/// (`Rigged::display_frame`) as a picture and where it is drawn on the screen.
fn deck_rig_frame(model: &str, size: (i32, i32), [cx, cy, cw, ch]: [i32; 4]) -> (std::rc::Rc<pocket_ui::insert_scene::Rigged>, pocket_ui::system_art::Sprite, (i32, i32)) {
    let rig = deck_rig(model, size);
    let (sx0, sy0, sw, sh) = rig.seen_rect();
    assert_eq!((sw, sh), (cw, ch), "{model}: the deck's console is its rig's seen box");
    let (frame, _) = rig.display_frame().unwrap_or_else(|| panic!("{model}: its display frame"));
    let sp = pocket_ui::system_art::Sprite { w: frame.w as u32, h: frame.h as u32, px: frame.px.clone() };
    (rig, sp, (cx - sx0, cy - sy0))
}

/// The deck's rig for `model` at `size` (`app_console_deck::deck_rig_in`): the shelf start's rig, in blocks fitted to the
/// deck's console room.
fn deck_rig(model: &str, size: (i32, i32)) -> std::rc::Rc<pocket_ui::insert_scene::Rigged> {
    let game = pocket_ui::media::Game::of(model, "x.rom");
    let l = pocket_ui::console_deck::layout(size.0, size.1);
    let blocks = pocket_ui::insert_scene::rig_blocks_in(model, game, l.console_room).expect(model).min((2.0 * l.k).ceil().max(3.0));
    pocket_ui::insert_scene::Rigged::cached_scaled(model, game, blocks).unwrap_or_else(|| panic!("{model}: its rig"))
}

/// A rear-slot handheld's cartridge or card on the deck at 1920x1080 (its rig's seen box at `console`: x, y, w, h),
/// against the deck at rest: half way in (`sinking`, 1085 ms) its middle is square behind the middle of the handheld's
/// screen (the Vita's card left of it, `console_deck::rear_slot_off_middle`), as the real console's slot is, measured
/// on what of it shows over the shell; in (`seated`, 1210 ms) nothing of it stands out over the shell, it closes flush
/// with the case. The deck draws the shelf start's rig (one seat for both). Before, the deck had a way in of its own: the
/// slot where the middle of the picture's box is (a DS card 98 pixels left of the DS's screen's middle, a Game Boy Color
/// cartridge 53 right) and a cartridge a third out (43 to 114 pixels over the shell).
fn assert_rear_medium_square_behind_the_screen_and_flush(model: &str, [cx, cy, cw, ch]: [i32; 4], rest: &Picture, sinking: &Picture, seated: &Picture) {
    let rig = deck_rig(model, (1920, 1080));
    let (sx0, sy0, sw, sh) = rig.seen_rect();
    assert_eq!((sw, sh), (cw, ch), "{model}: the deck's console is its rig's seen box");
    let (ox, oy) = (cx - sx0, cy - sy0);
    let (frame, _) = rig.display_frame().unwrap_or_else(|| panic!("{model}: its display frame"));
    let sp = pocket_ui::system_art::Sprite { w: frame.w as u32, h: frame.h as u32, px: frame.px.clone() };
    let glass = pocket_ui::console_deck::rig_glass(&rig).unwrap_or_else(|| panic!("{model}: its glass"));
    let (u, v) = pocket_ui::console_deck::handheld_axes(&sp, Some(&glass)).unwrap_or_else(|| panic!("{model}: axes"));
    let ((gx, gy), gw) = pocket_ui::console_deck::glass_middle(&glass).unwrap();
    let off = pocket_ui::console_deck::rear_slot_off_middle(model) * gw;
    let middle = (ox as f32 + gx + off * u.0, oy as f32 + gy + off * u.1);
    let (fw, fh) = (frame.w, frame.h);
    let top_row = |col: i32| (0..fh).find(|&r| frame.px[(r * fw + col) as usize] >> 24 > 128);
    let differs = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > 16);
    // What of the medium shows over the shell (columns beside the shell: all of them), and how high over it.
    let over_shell = |pic: &Picture| {
        let mut seen = Vec::new();
        for col in 0..fw {
            let x = ox + col;
            if x < 0 || x as usize >= pic.w {
                continue;
            }
            let edge = top_row(col).map_or(oy + fh, |t| oy + t);
            for y in (oy - 320).max(0)..edge.min(pic.h as i32) {
                if differs(pic.at(x as usize, y as usize), rest.at(x as usize, y as usize)) {
                    seen.push((x as f32, y as f32, (edge - y) as f32));
                }
            }
        }
        seen
    };
    let shown = over_shell(sinking);
    assert!(shown.len() > 100, "{model}: half way in, the medium shows over the shell ({} pixels)", shown.len());
    let det = u.0 * v.1 - u.1 * v.0;
    let along = |(x, y): (f32, f32)| ((x - middle.0) * v.1 - (y - middle.1) * v.0) / det;
    let (lo, hi) = shown.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(along((p.0, p.1))), hi.max(along((p.0, p.1)))));
    let centre = (lo + hi) / 2.0;
    println!("{model}: half way in, the medium's middle {centre:+.1} px from its slot's");
    // Within two and a half of the art's pixels (`console_deck`'s seat test holds the seat to one; before, the Game Boy's
    // cartridge was 14 off): what shows of it over a Game Boy seen three-quarter is cut a little more at its right, where
    // its top edge comes down onto the case first.
    let near = (2.5 * rig.scale).max(3.0);
    assert!(centre.abs() <= near, "{model}: half way in, the medium's middle is {centre:.1} pixels along the top edge from where its slot is (behind the screen's middle, within {near:.1})");
    let standing: Vec<f32> = over_shell(seated).into_iter().map(|p| p.2).collect();
    let most = standing.iter().copied().fold(0.0f32, f32::max);
    println!("{model}: in, {} pixels over the shell, the highest {most:.0} px", standing.len());
    assert!(standing.len() <= 10, "{model}: in, {} pixels of the medium stand out over the shell (up to {most:.0} px)", standing.len());
}

/// Exercise the actual two launch paths, including regional models and
/// systems that use a static console sprite on the lower display.
#[test]
fn console_deck_and_shelf_keep_the_medium_inside_the_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("frames");
    let run = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/launch-frames.py"), env!("CARGO_BIN_EXE_pocket-ui")])
        .arg(&dir).arg("--check").output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let read = |name: &str| {
        let mut reader = png::Decoder::new(std::fs::File::open(dir.join(name)).unwrap()).read_info().unwrap();
        let mut px = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut px).unwrap();
        Picture { w: info.width as usize, h: info.height as usize, bpp: info.color_type.samples(), px }
    };
    let mut checked = 0;
    for file in std::fs::read_dir(&dir).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        let Some(model) = name.strip_suffix("-desk-0000.png") else { continue };
        let rest = read(&name);
        assert_eq!((rest.w, rest.h), (1920, 1080), "{model}");
        for view in ["desk", "shelf"] {
            let hover = read(&format!("{model}-{view}-0900.png"));
            let inside = read(&format!("{model}-{view}-1210.png"));
            let size = if view == "desk" { (1920, 1080) } else { (1280, 720) };
            assert_eq!((hover.w, hover.h), size, "{model} {view}");
            assert!(hover.colours((0.3, 0.8), (0.25, 0.85)) > 12, "{model} {view}: missing console");
            if !matches!(model, "arcade" | "msx") {
                let changed = inside.px.iter().zip(&hover.px).filter(|(a, b)| a.abs_diff(**b) > 12).count();
                assert!(changed > 300, "{model} {view}: no visible insertion");
            }
            if view == "desk" {
                // The PSP's UMD goes into the door on its back (it turns round first, its own mechanism).
                if matches!(model, "gb" | "gbc" | "gba" | "nds" | "3ds" | "gamegear" | "ngpc" |
                    "wonderswan" | "psvita" | "atarilynx" | "pokemini") {
                    let sinking = read(&format!("{model}-desk-1085.png"));
                    assert_insertion_along_axes(model, &rest, &hover, &sinking);
                    let console: Vec<i32> = std::fs::read_to_string(dir.join(format!("{model}-desk-1210.console")))
                        .unwrap()
                        .split_whitespace()
                        .map(|v| v.parse().unwrap())
                        .collect();
                    assert_rear_medium_square_behind_the_screen_and_flush(model, [console[0], console[1], console[2], console[3]], &rest, &sinking, &inside);
                }
                if matches!(model, "gb" | "gba" | "nds") {
                    // Exactly half way round, the face disappears but its plastic edge remains.
                    let turning = read(&format!("{model}-desk-0510.png"));
                    let mut pixels = 0;
                    for y in 0..rest.h / 3 {
                        for x in rest.w / 4..rest.w * 3 / 4 {
                            pixels += usize::from(turning.at(x, y) != rest.at(x, y));
                        }
                    }
                    assert!(pixels > 600, "{model}: missing edge at half turn ({pixels} pixels)");
                }
                assert!((0..rest.w).all(|x| hover.at(x, 0) == rest.at(x, 0)), "{model}: medium cut off at top");
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 35, "console and rear-slot fixtures");
}

/// Real pixel guard for Light appearance: every in-game lower-screen image (`lower-pause.deck` calm/controls/swap,
/// playing desk, Linux pause deck, and companion deck) MUST stay dark even when the handheld shelf uses Light
/// appearance, while keeping the active Retro/Barlow style. Meanwhile the shelf's own at-rest deck stays light,
/// proving Light appearance is genuinely active during the test.
#[test]
fn in_game_lower_pause_and_desk_stay_dark_in_light_appearance() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), r#"{"appearance":"light"}"#).unwrap();

    let luma = |rgb: [u8; 3]| (rgb[0] as u32 * 299 + rgb[1] as u32 * 587 + rgb[2] as u32 * 114) / 1000;
    let avg_corner_luma = |pic: &Picture| -> u32 {
        let pts = [(12, 12), (pic.w - 13, 12), (12, pic.h - 13), (pic.w - 13, pic.h - 13)];
        pts.into_iter().map(|(x, y)| luma(pic.at(x, y))).sum::<u32>() / pts.len() as u32
    };

    // Sanity check: the shelf's at-rest lower deck IS bright in Light appearance (proving Light mode is active).
    let base_envs = [("POCKETUI_ANDROID_PROFILE", "1"), ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1)];
    let (_, _, shelf_light) = shot_with(tmp.path(), stub.as_ref(), "second:game:snes:chrono", "en", "1280x960", &base_envs);
    assert!(
        luma(shelf_light.at(24, 24)) > 170,
        "sanity check: shelf lower deck should be light in Light appearance, got {:?}",
        shelf_light.at(24, 24)
    );

    // Every in-game lower-screen asset (paused deck, DS split pause, playing desk, Linux pause, companion deck)
    // must remain dark in both Barlow and Retro, with zero text layout problems.
    for style in ["barlow", "retro"] {
        let look = if style == "retro" { ("POCKETUI_RETRO", "cocoa") } else { ("POCKETUI_FONT", "barlow") };
        let envs = [
            ("POCKETUI_ANDROID_PROFILE", "1"),
            ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1),
            ("POCKETUI_SHARES", "1"),
            look,
        ];
        for state in [
            "second:lower:snes:chrono:continue",
            "second:lower:nds:chrono:continue:swap",
            "second:lower:snes:chrono:desk",
            "second:pause:snes:chrono",
            "second:companion:snes:chrono",
        ] {
            let (_, problems, pic) = shot_with(tmp.path(), stub.as_ref(), state, "en", "1280x960", &envs);
            assert!(problems.trim().is_empty(), "{style} {state} in Light appearance: {problems}");
            let corner = avg_corner_luma(&pic);
            assert!(
                corner < 70,
                "{style} {state} flashed bright in Light appearance (avg corner luma {corner}, top-left {:?})",
                pic.at(12, 12)
            );
            // Also verify no large bright white wash across the top-quarter background of paused decks.
            if state.contains(":continue") || state.contains(":pause:") {
                let top_mid = luma(pic.at(pic.w / 2, 18));
                assert!(top_mid < 75, "{style} {state}: top background too bright ({top_mid}) in Light appearance");
            }
        }
    }
}

/// Dual-screen live update-tour sync: while the 0.12.0 update tour is open above, the lower screen live-tracks
/// `While playing` (`Off` -> `Console desk` -> `Manual & notes`) in dark palette even under Light appearance, shows
/// calm companion cards on `Headphone pause` and `Also new`, and immediately restores the normal shelf console deck
/// when the tour closes.
#[test]
fn dual_screen_update_tour_drives_lower_screen_live_and_restores_shelf_on_close() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), r#"{"appearance":"light"}"#).unwrap();

    let tour = "while_playing,headphone_pause,spin_the_box_012";
    let envs = [
        ("POCKETUI_ANDROID_PROFILE", "1"),
        ("POCKETUI_ANDROID_SECOND_DISPLAY", ANDROID_LOWER[0].1),
        ("POCKETUI_SHARES", "1"),
        ("POCKETUI_RETRO", "cocoa"),
    ];
    let luma = |rgb: [u8; 3]| (rgb[0] as u32 * 299 + rgb[1] as u32 * 587 + rgb[2] as u32 * 114) / 1000;

    // 1. Page 1 (While playing = Off): pure OLED dark panel with Screen off hint.
    let (seen_off, prob_off, pic_off) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}"), "en", "1280x960", &envs);
    assert!(prob_off.trim().is_empty(), "tour Off: {prob_off}");
    assert!(seen_off.contains("Screen off"), "tour Off should name Screen off:\n{seen_off}");
    let black_px = (0..pic_off.h)
        .step_by(4)
        .flat_map(|y| (0..pic_off.w).step_by(4).map(move |x| (x, y)))
        .filter(|&(x, y)| pic_off.at(x, y) == [0, 0, 0])
        .count();
    let total_samples = ((pic_off.h + 3) / 4) * ((pic_off.w + 3) / 4);
    assert!(black_px * 100 >= total_samples * 75, "tour Off must stay dark OLED ({black_px}/{total_samples})");

    // 2. Right -> Console desk: real dark Console Deck live on the lower panel (even in Light appearance).
    let (seen_desk, prob_desk, pic_desk) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}:r"), "en", "1280x960", &envs);
    assert!(prob_desk.trim().is_empty(), "tour Console desk: {prob_desk}");
    for word in ["Deck", "Save slots", "Slot 1", "Fast-forward", "Pause menu", "Screen off"] {
        assert!(seen_desk.contains(word), "tour Console desk missing {word:?}:\n{seen_desk}");
    }
    assert!(luma(pic_desk.at(10, 10)) < 70, "tour Console desk must stay dark even in Light appearance");

    // 3. Right again -> Manual & notes: full-panel dark Manual & notes live preview.
    let (seen_manual, prob_manual, pic_manual) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}:rr"), "en", "1280x960", &envs);
    assert!(prob_manual.trim().is_empty(), "tour Manual & notes: {prob_manual}");
    for word in ["Manual", "Notes", "CONTROLS & MAP"] {
        assert!(seen_manual.contains(word), "tour Manual & notes missing {word:?}:\n{seen_manual}");
    }
    assert!(luma(pic_manual.at(10, 10)) < 70, "tour Manual & notes must stay dark even in Light appearance");

    // 4. A -> Headphone pause companion & A -> Also new companion.
    let (seen_hp, prob_hp, _) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}:a"), "en", "1280x960", &envs);
    assert!(prob_hp.trim().is_empty(), "tour Headphone pause companion: {prob_hp}");
    assert!(seen_hp.contains("Headphone pause") && seen_hp.contains("Audio muted"), "tour Headphone pause:\n{seen_hp}");
    assert!(mark("deck-card").is_none(), "no stale shelf deck while tour is open");

    let (seen_also, prob_also, _) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}:aa"), "en", "1280x960", &envs);
    assert!(prob_also.trim().is_empty(), "tour Also new companion: {prob_also}");
    assert!(seen_also.contains("Also new"), "tour Also new:\n{seen_also}");
    assert!(mark("deck-card").is_none(), "no stale shelf deck on Also new");

    // 5. B on page 1 skips/closes the tour: the normal shelf console deck returns immediately.
    let (_seen_closed, prob_closed, pic_closed) = shot_with(tmp.path(), stub.as_ref(), &format!("second:tour-live:{tour}:b"), "en", "1280x960", &envs);
    assert!(prob_closed.trim().is_empty(), "after closing tour: {prob_closed}");
    assert!(mark("deck-card").is_some(), "closing tour must immediately restore the normal shelf console deck");
    assert!(luma(pic_closed.at(24, 24)) > 170, "restored shelf deck resumes Light appearance cleanly");
}
