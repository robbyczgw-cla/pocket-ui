//! Nothing floats (`pocket_ui::scene_check`, 18.11.2026: "wir sind skeuomorph, da kann nichts schweben im
//! Regal"): every object a look paints on a shelf rests on the board, the floor or another object, or is held by a hand
//! or a slot, and no two are inside each other. The painters record their objects as rectangles with baselines while
//! the check runs (`--snapshot bench-playful:<row>:rests`): every selection of a row, each at eight moments of the
//! selection's animation, checked in the model, not in pixels. The deliberate exceptions are named where they are
//! recorded (the selected standing case lifted out of the row).
//!
//! Escaped bug (0.5.1, a hand test on the Brick): with Lived-in shelf on, a lying case selected rose like a standing one and
//! hung over its stack (one case floated over the case below it); the stack under it was painted a case lower. No test looked
//! at where things rest: the snapshots compared pictures with themselves.
//!
//! On the made-up library of tests/common/shelf_library.rs. Needs python3 on Linux without a compositor
//! (scripts/wayland-stub.py).

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// The faults of one row: `rests frames=N faults=M` and its fault lines; and what was seen (`rests seen:`).
fn rests(tmp: &Path, stub: &Option<Stub>, lived: bool, theme: &str, size: &str, row: &str) -> (u64, Vec<String>) {
    // Its recent games stand open, their games a little out of the case (`frozen_snapshot`): open cases on every shelf.
    std::env::set_var("POCKETUI_SNAPSHOT_FROZEN", "all");
    let seasons = theme.ends_with("-seasons");
    let look = theme.trim_end_matches("-seasons");
    let how = row.split_once('+').map(|(_, h)| if look == "cabinet" { format!("{h}-cabinet") } else { h.to_string() });
    let what = match (look, how.as_deref()) {
        (_, Some(how)) => how,
        ("cabinet", _) => "rests-cabinet",
        _ => "rests",
    };
    let row = row.split('+').next().unwrap();
    let (out, _) = run_in(tmp, stub, Some(lived), theme, size, &format!("bench-playful:{row}:{what}"));
    let seen = out.lines().find_map(|l| l.strip_prefix("rests seen: ")).unwrap_or_default();
    println!("{theme} {row} at {size}, lived_in {lived}: {seen}");
    let need: &[&str] = if what.starts_with("rests-launch") || what.starts_with("rests-eject") {
        &[]
    } else if look == "cabinet" && seasons {
        &["shelf # case #", "shelf # case #, out", "the TV", "surface: the cabinet's top board", "the season's wreath", "the season's Advent"]
    } else if look == "cabinet" {
        &["shelf # case #", "shelf # case #, out", "the TV", "surface: a shelf of the cabinet", "surface: the cabinet's top board"]
    } else {
        &["case #", "surface: the shelf's board"]
    };
    for n in need {
        assert!(seen.split(" | ").any(|k| k == *n), "{theme} {row} at {size}: \"{n}\" was never recorded; seen: {seen}");
    }
    // In the Shelf look a console comes up for every game; the Cabinet's way in and back goes by its TV.
    if what == "rests-launch" || what == "rests-eject" {
        assert!(seen.contains("the console ("), "{row} at {size}: no console was recorded going in; seen: {seen}");
    }
    let line = out.lines().find(|l| l.starts_with("rests frames=")).unwrap_or_else(|| panic!("no rests line for {row} at {size}:\n{out}"));
    let frames = line.split_whitespace().find_map(|w| w.strip_prefix("frames=")).unwrap().parse().unwrap();
    let faults = out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("{theme} {row} at {size}, lived_in {lived}: {f}")).collect();
    (frames, faults)
}

/// The Shelf look: a system's row and the mixed Favourites row, Lived-in shelf on and off, on the handhelds' sizes:
/// standing, leaning, lying and stacked cases, the cases standing a little forward, the bookend and decorations after
/// a short row, at every selection and through its animation.
#[test]
fn nothing_on_the_shelf_looks_row_floats_or_stands_inside_another() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    // Set once before spawning worker threads; every child inherits it.
    std::env::set_var("POCKETUI_SNAPSHOT_FROZEN", "all");
    let mut jobs = Vec::new();
    for size in ["640x480", "1024x768", "1280x720", "720x720"] {
        for row in ["snes", "favorites", "n64"] {
            for lived in [true, false] {
                jobs.push((size, row, lived));
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (tmp, stub, next, wrong, jobs) = (&tmp, &stub, &next, &wrong, &jobs);
            s.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(size, row, lived)) = jobs.get(i) else { break };
                let (frames, faults) = rests(tmp, stub, lived, "shelf", size, row);
                assert!(frames > 0, "{row} at {size}: no frame checked");
                wrong.lock().unwrap().extend(faults);
            });
        }
    });
    drop(stub);
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// Settings › Games › Favourites first: an empty wooden gap (no bookend) parts a console's favourites from its other
/// games, in the Shelf look (straight and Lived-in, where cases lean and lie next to it) and in the Cabinet, whether
/// Decorations are on or off. On a shelf of favourites alone, or with Favourites first off, there is no gap.
#[test]
fn a_gap_parts_the_favourites_from_the_other_games() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let (first, plain, bare) = (r#"{"favourites_first":true}"#, "{}", r#"{"favourites_first":true,"extras":{"decorations":false}}"#);
    // (look, system, Lived-in shelf, size, settings, whether the gap is there). Every N64 game is a favourite.
    let jobs = [
        ("shelf", "snes", false, "640x480", first, true),
        ("shelf", "snes", true, "640x480", first, true),
        ("shelf", "snes", true, "720x720", first, true),
        ("shelf", "snes", true, "1024x768", first, true),
        ("shelf", "n64", false, "640x480", first, false),
        ("shelf", "snes", false, "640x480", plain, false),
        ("shelf", "snes", false, "640x480", bare, true),
        ("cabinet", "snes", false, "640x480", first, true),
        ("cabinet", "snes", false, "1024x768", first, true),
        ("cabinet", "snes", false, "640x480", bare, true),
        ("cabinet", "snes", false, "640x480", plain, false),
        ("cabinet", "n64", false, "640x480", first, false),
    ];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(look, system, lived, size, settings, there)) = jobs.get(i) else { break };
                let what = format!("{look} {system} at {size}, lived_in {lived}, {settings}");
                let how = if look == "cabinet" { "rests-cabinet" } else { "rests" };
                let out = with_settings(&tmp.join(format!("fav-gap-{i}")), &stub, (look, lived, settings), size, &format!("bench-playful:{system}:{how}"));
                let seen = out.lines().find_map(|l| l.strip_prefix("rests seen: ")).unwrap_or_else(|| panic!("{what}: nothing recorded\n{out}"));
                let gap: i32 = out
                    .lines()
                    .find_map(|l| l.strip_prefix("rests fav-gap="))
                    .unwrap_or_else(|| panic!("{what}: no fav-gap line\n{out}"))
                    .parse()
                    .unwrap();
                let mut wrong = wrong.lock().unwrap();
                if seen.split(" | ").any(|k| k.contains("bookend between")) {
                    wrong.push(format!("{what}: no bookend should stand between the groups; seen: {seen}"));
                }
                if (gap > 0) != there {
                    wrong.push(format!("{what}: a favourites gap should be there: {there}; got width {gap}"));
                }
                wrong.extend(out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("{what}: {f}")));
            });
        }
    });
    drop(stub);
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// The favourites gap parting a lying stack (every Super Nintendo game but the last starred): what lies after it is a
/// stack of its own, with the room its selected case slides out into. Without that room the case slid over the previous
/// stack.
#[test]
fn a_stack_parted_by_the_favourites_gap_slides_out_clear_of_it() {
    use pocket_ui::lived_in::{plan, seed, Pose};
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    for size in ["640x480", "720x720"] {
        let lib = library_in(&tmp.join(size), Some(true), "shelf");
        let mut games: Vec<PathBuf> = std::fs::read_dir(lib.join("roms/snes")).unwrap().map(|e| e.unwrap().path()).collect();
        games.sort_by_key(|p| p.file_name().unwrap().to_string_lossy().to_lowercase());
        let last = games.pop().unwrap();
        // The row's order is the favourites', then the last game: it lies on the one before it, so the gap parts the two.
        let seeds: Vec<u64> = games.iter().chain([&last]).map(|p| seed(&p.file_name().unwrap().to_string_lossy())).collect();
        let pose = plan(&seeds, &vec![false; seeds.len()]).last().unwrap().pose;
        assert!(matches!(pose, Pose::Flat { level, .. } if level > 0), "the library's last game tops a stack: {pose:?}");
        let stars: Vec<serde_json::Value> = games.iter().map(|p| serde_json::json!({"system": "snes", "name": p.file_stem().unwrap().to_string_lossy(), "path": p})).collect();
        std::fs::write(lib.join("data/favorites.json"), serde_json::Value::Array(stars).to_string()).unwrap();
        std::fs::write(lib.join("data/recents.json"), "[]").unwrap();
        // Without letter tabs nothing else stands between the gap and the stack.
        let settings = serde_json::json!({"onboarded": true, "theme": "shelf", "lived_in": true, "favourites_first": true, "extras": {"letter_tabs": false}});
        std::fs::write(lib.join("data/settings.json"), settings.to_string()).unwrap();
        let out = snapshot_of(&lib, &stub, size, "bench-playful:snes:rests", &tmp.join("out.png"));
        let gap: i32 = out.lines().find_map(|l| l.strip_prefix("rests fav-gap=")).unwrap_or("0").parse().unwrap();
        assert!(gap > 0, "{size}: no favourites gap\n{out}");
        assert!(!out.contains("bookend between"), "{size}: unexpected bookend between groups\n{out}");
        let faults: Vec<&str> = out.lines().filter(|l| l.starts_with("rests fault: ")).collect();
        assert!(faults.is_empty(), "{size}:\n{}", faults.join("\n"));
    }
    drop(stub);
}

/// A finger in the Cabinet's empty gap between the two groups (low or high) does nothing: it neither starts the selected
/// game nor moves the selection, with Decorations on or off. The cases beside it are taken as ever.
#[test]
fn a_tap_in_the_cabinets_favourites_gap_starts_no_game() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let want = ["gap: Some(false) moved=false", "over it: Some(false) moved=false", "left case: Some(false) moved=true", "right case: Some(false) moved=true"];
    for (tag, settings) in [("deco-on", r#"{"favourites_first":true}"#), ("deco-off", r#"{"favourites_first":true,"extras":{"decorations":false}}"#)] {
        for size in ["640x480", "1024x768"] {
            let out = with_settings(&tmp.join(format!("{tag}-{size}")), &stub, ("cabinet", false, settings), size, "bench-playful:snes:fav-gap-tap");
            let taps: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("tap ")).collect();
            assert_eq!(taps, want, "{tag} {size}:\n{out}");
        }
    }
    drop(stub);
}

/// A Mystery Box try whose start is cancelled is over: the same game started from the shelf and played for minutes is no
/// try (no exit sheet, not put on the Shelf space shelf). A try that starts and lasts five minutes is one.
#[test]
fn a_cancelled_mystery_box_start_leaves_no_try_behind() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library_in(&tmp.join("lib"), Some(false), "shelf");
    let kept = lib.join("roms/snes/Made-up Quest 30 (USA).sfc");
    std::fs::write(lib.join("data/shelf_space.json"), serde_json::json!({"limit": 5, "shelf": [&kept]}).to_string()).unwrap();
    let out = snapshot_of(&lib, &stub, "640x480", "mystery-box:tries", &tmp.join("out.png"));
    let tries: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("mystery try ")).collect();
    let want = [
        "cancelled: started=false on=false sheet=false shelved=false",
        "from the shelf: started=true on=false sheet=false shelved=false",
        "played: started=true on=true sheet=true shelved=true",
    ];
    assert_eq!(tries, want, "{out}");
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(lib.join("data/shelf_space.json")).unwrap()).unwrap();
    let shelf = saved["shelf"].as_array().unwrap();
    assert!(shelf.len() == 2 && shelf[0] == serde_json::json!(kept), "saved at the end, the other game where it was: {saved}");
    drop(stub);
}

/// Pictures of the favourites gap for a look by hand:
/// `SCENE_SHOTS=<dir> cargo test --test scene_rests -- --ignored fav_gap_pictures`.
#[test]
#[ignore = "pictures by hand"]
fn fav_gap_pictures() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let dir = std::env::var("SCENE_SHOTS").expect("SCENE_SHOTS");
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("LIVED_SHOTS", &dir);
    // The last favourite, the first other game and one further along (the row scrolls).
    for (look, lived, size) in [("shelf", false, "640x480"), ("shelf", true, "640x480"), ("shelf", true, "1024x768"), ("cabinet", false, "640x480"), ("cabinet", false, "1024x768")] {
        for k in [3, 4, 9] {
            let lib = tmp.join(format!("{look}-{lived}-{size}-{k}"));
            with_settings(&lib, &stub, (look, lived, r#"{"favourites_first":true}"#), size, &format!("shelf:snes:{look}:games:{k}"));
        }
    }
    drop(stub);
}

/// The output of `--snapshot <state>` on the made-up library in `dir`, `settings` added to its settings.json. With
/// `LIVED_SHOTS=<dir>` a state that makes a picture leaves it there.
fn with_settings(dir: &Path, stub: &Option<Stub>, (look, lived, settings): (&str, bool, &str), size: &str, state: &str) -> String {
    let lib = library_in(dir, Some(lived), look);
    let file = lib.join("data/settings.json");
    let mut all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let more: serde_json::Value = serde_json::from_str(settings).unwrap();
    all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    std::fs::write(&file, all.to_string()).unwrap();
    let png = match std::env::var_os("LIVED_SHOTS") {
        Some(shots) => Path::new(&shots).join(format!("{look}-{lived}-{size}-{}.png", state.replace(':', "_"))),
        None => dir.join("out.png"),
    };
    snapshot_of(&lib, stub, size, state, &png)
}

/// What pocket-ui prints for `--snapshot <state>` on the library `lib`; no recent game's case is open.
fn snapshot_of(lib: &Path, stub: &Option<Stub>, size: &str, state: &str, png: &Path) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env_remove("POCKETUI_SNAPSHOT_FROZEN")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The Cabinet look: every case of every shelf selected, each at eight moments of its way out into the showcase: the
/// cases on the shelves, the props beside them, the TV (or the handheld in its place) and the console beside it on the
/// top board, and the case out in the showcase once it is there.
#[test]
fn nothing_in_the_cabinet_floats_or_stands_inside_another() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for size in ["640x480", "1024x768", "1280x720"] {
        let (frames, faults) = rests(&tmp, &stub, false, "cabinet", size, "snes");
        assert!(frames > 0, "cabinet at {size}: no frame checked");
        wrong.extend(faults);
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// Settings › Look › Seasons on, in December (0.9): the wreath hangs on the wall and the advent wreath stands on the
/// top board through every selection and every case's way out into the showcase: never inside a case, the TV or the
/// console (the case out passes in front of them, as the window's sill did).
#[test]
fn the_seasons_pieces_hang_and_stand_clear_in_the_cabinet() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for size in ["640x480", "1024x768", "1240x1080"] {
        let (frames, faults) = rests(&tmp, &stub, false, "cabinet-seasons", size, "snes");
        assert!(frames > 0, "cabinet with seasons at {size}: no frame checked");
        wrong.extend(faults);
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// A game going into its console, from the Shelf look: every game of the mixed row started, at ten moments of the way in
/// each: the console on the stage's floor once it is up (coming up from below the screen it is held), the case where it
/// stood.
///
/// 18.11.: the consoles stood `px(10)` over the stage's floor ("its contact shadow under it"), which looked as if they
/// floated over the shelf's board; they stand on it now.
#[test]
fn nothing_floats_while_a_game_goes_into_its_console() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    // The Cabinet at 1240x1080 too: there the console stands beside the TV, and must not stand there and in the scene.
    for (theme, size) in [("shelf", "640x480"), ("shelf", "1280x720"), ("cabinet", "1024x768"), ("cabinet", "1240x1080")] {
        let (frames, faults) = rests(&tmp, &stub, false, theme, size, "favorites+rests-launch");
        assert!(frames > 0);
        wrong.extend(faults);
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// Pictures for a look by hand: `SCENE_SHOTS=<dir> cargo test --test scene_rests -- --ignored launch_pictures`.
#[test]
#[ignore = "pictures by hand"]
fn launch_pictures() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let dir = std::env::var("SCENE_SHOTS").expect("SCENE_SHOTS");
    std::env::set_var("LIVED_SHOTS", &dir);
    let look = std::env::var("SCENE_LOOK").unwrap_or_else(|_| "shelf".into());
    for (k, ms) in [(0, 1500), (1, 1500), (2, 1500)] {
        std::env::set_var("POCKETUI_SNAPSHOT_LAUNCH_MS", ms.to_string());
        let _ = run_in(&tmp, &stub, Some(false), &look, "640x480", &format!("shelf:snes:{look}:games:{k}"));
    }
    drop(stub);
}

/// The way back from a game: every game of the mixed row, its game out of the console and back into its case on the
/// shelf, every 50 ms of it (the same painter as the way in, played back, `paint_eject`).
#[test]
fn nothing_floats_on_the_way_back_from_a_game() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for (theme, size) in [("shelf", "640x480"), ("shelf", "1280x720"), ("cabinet", "1024x768"), ("cabinet", "1240x1080")] {
        let (frames, faults) = rests(&tmp, &stub, false, theme, size, "favorites+rests-eject");
        assert!(frames > 0);
        wrong.extend(faults);
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// The window (Cozy extras → Window) is taken off for 0.6 (`Extra::built`): with its switch on as it starts, every sky and
/// every season, the shelf beside the N64 row and the Cabinet still have nothing floating, and no window, no piece on a
/// sill and no sill is ever recorded.
#[test]
fn the_window_is_taken_off_and_nothing_floats() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    // The other shelf/cabinet tests already sweep every panel size; here verify across all four skies and seasons
    // (at 1280x720, where the window stood in Shelf and Cabinet) that nothing floats and no window object is recorded.
    let mut wrong = Vec::new();
    for (time, month) in [("07:00", "4"), ("12:00", "7"), ("19:00", "10"), ("23:30", "1")] {
        std::env::set_var("POCKETUI_ROOM_TIME", time);
        std::env::set_var("POCKETUI_ROOM_MONTH", month);
        for theme in ["shelf", "cabinet"] {
            let row = if theme == "cabinet" { "snes" } else { "n64" };
            let what = if theme == "cabinet" { "rests-cabinet" } else { "rests" };
            let (out, _) = run_in(&tmp, &stub, Some(true), theme, "1280x720", &format!("bench-playful:{row}:{what}"));
            let seen = out.lines().find_map(|l| l.strip_prefix("rests seen: ")).unwrap_or_default().to_string();
            for n in ["the window", "the piece on the window's sill", "surface: the window's sill"] {
                assert!(!seen.split(" | ").any(|k| k == n), "{theme} ({time} m={month}): \"{n}\" is still recorded; seen: {seen}");
            }
            let line = out.lines().find(|l| l.starts_with("rests frames=")).unwrap_or_else(|| panic!("no rests line for {theme} ({time}):\n{out}"));
            let frames: u64 = line.split_whitespace().find_map(|w| w.strip_prefix("frames=")).unwrap().parse().unwrap();
            assert!(frames > 0);
            wrong.extend(out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("{theme} ({time} m={month}): {f}")));
        }
    }
    std::env::remove_var("POCKETUI_ROOM_TIME");
    std::env::remove_var("POCKETUI_ROOM_MONTH");
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// The photo album in a game's case (`pocket_ui::album`, seen from above): every photo lies on the open case, none hangs
/// over its edge into the air, at every selection and at eight moments of every slide, at the sizes the case is painted
/// at on 640x480, 1240x1080 and 1920x1080, for 1 to 12 photos of every shape (square Game Boy, wide Game Boy Advance,
/// a 4:3 console). The photo held up close (A) is the one deliberate exception: it is in the hand.
#[test]
fn every_photo_in_the_album_lies_on_its_case() {
    use pocket_ui::album::{self, Photo};
    let shapes = [(160u32, 144u32), (240, 160), (320, 240)];
    let mut checked = 0;
    for (w, h) in [(640, 480), (1240, 1080), (1920, 1080)] {
        // The room under the card's top line, above the hint bar, as the box gives it (`game_box::room`).
        let room = (24, h / 9, w - 48, h - h / 9 - 90);
        let plan = pocket_ui::album_paint::plan(room, 66);
        let (_, _, cw, ch) = plan.case;
        let aspect = cw as f32 / ch as f32;
        for size in shapes {
            for n in 1..=12usize {
                let photos: Vec<Photo> = (0..n).map(|i| Photo { file: PathBuf::from(format!("{i}.jpg")), at: 1_795_000_000 + i as i64 * 7919, note: vec![], size }).collect();
                for sel in 0..n {
                    for step in 0..8 {
                        // Sliding in from the photo before it (Right) and from the one after it (Left).
                        for from in [sel as f32 - 1.0 + step as f32 / 8.0, sel as f32 + 1.0 - step as f32 / 8.0] {
                            for p in album::layout_at(&photos, from, aspect, plan.photo_h) {
                                for (x, y) in album::corners(&p, &photos[p.index], aspect, plan.photo_h) {
                                    assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "{w}x{h}, {n} photos {size:?}, at {from}: photo {} hangs over the case at ({x:.3}, {y:.3})", p.index);
                                }
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!("album: {checked} photo placements on their case");
}

/// Settings → Games → Shelf space's crate (`app_crate`, 10 places on the made-up library: the rest of its 63 games in the
/// boxes): every case in its box at every selection and through its way up out of it, the shelf's games picked to make
/// room, and swaps with the first, middle and last game of the shelf and onto a free place, twenty moments each, from three
/// places of the crate. A case rests on its box's floor or on the shelf's board, a box on the floor; only the case in
/// the hand on its way, and the selected or picked one lifted, are exempt. At rest a box is whole on the screen or not in
/// the picture, never cut by its edge.
///
/// Found by it while the crate was built (18.11.): the case going into a box landed before its neighbours had made room
/// (inside the next one), and out-of-view boxes stood on no floor.
#[test]
fn nothing_in_the_crate_floats_or_stands_inside_another_nor_while_two_games_swap() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for size in ["640x480", "1280x720", "720x720"] {
        let (out, _) = run_in(&tmp, &stub, Some(false), "shelf", size, "crate:20:rests");
        let seen = out.lines().find_map(|l| l.strip_prefix("rests seen: ")).unwrap_or_default();
        for n in ["box #", "case #", "shelf case #", "the game coming out", "the game going in", "surface: a box's floor", "surface: the floor", "surface: the shelf's board"] {
            assert!(seen.split(" | ").any(|k| k == n), "crate at {size}: \"{n}\" was never recorded; seen: {seen}");
        }
        let line = out.lines().find(|l| l.starts_with("rests frames=")).unwrap_or_else(|| panic!("no rests line at {size}:\n{out}"));
        let frames: u64 = line.split_whitespace().find_map(|w| w.strip_prefix("frames=")).unwrap().parse().unwrap();
        assert!(frames > 300, "crate at {size}: only {frames} frames checked");
        wrong.extend(out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("crate at {size}: {f}")));
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// Shelf space's crate on a library of four consoles of seven games each (Game Boy Advance, Super Nintendo,
/// PlayStation, Mega Drive) beside ten Nintendo 64 games on the shelf, with each of its 28 games selected in turn
/// (`crate:0:boxes`, the boxes the painter drew): at 1280x720 all four boxes stand whole on the screen; on the other
/// handheld sizes every box painted at rest is whole but for the last one peeking in from the right end, no two stand
/// in each other, and with more boxes to the right they cover at least three fifths of the view's floor.
#[test]
fn the_crates_boxes_stand_whole_on_the_screen() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let (roms, data) = (tmp.join("crate-lib/roms"), tmp.join("crate-lib/data"));
    std::fs::create_dir_all(&data).unwrap();
    let mut cfg = vec!["<systemList>".to_string()];
    let mut recents = Vec::new();
    for (id, full, ext, games) in [("gba", "Game Boy Advance", ".gba", 7), ("snes", "Super Nintendo", ".sfc", 7), ("psx", "PlayStation", ".chd", 7), ("megadrive", "Mega Drive", ".md", 7), ("n64", "Nintendo 64", ".z64", 10)] {
        let d = roms.join(id);
        std::fs::create_dir_all(&d).unwrap();
        cfg.push(format!("  <system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>{ext}</extension></system>", d.display()));
        for i in 0..games {
            let name = format!("{full} Story {i:02} (USA)");
            let path = d.join(format!("{name}{ext}"));
            std::fs::write(&path, b"\0").unwrap();
            if id == "n64" {
                recents.push(serde_json::json!({"system": id, "name": name, "path": path, "last_played": 1_794_139_200 - 3600 * (2 + i as i64), "play_secs": 3600}));
            }
        }
    }
    cfg.push("</systemList>".into());
    let cfg_file = tmp.join("crate-lib/es_systems.cfg");
    std::fs::write(&cfg_file, cfg.join("\n") + "\n").unwrap();
    std::fs::write(data.join("recents.json"), serde_json::Value::Array(recents).to_string()).unwrap();
    std::fs::write(data.join("settings.json"), serde_json::json!({"onboarded": true, "theme": "shelf"}).to_string()).unwrap();
    let mut wrong = Vec::new();
    for size in ["1280x720", "1024x768", "640x480", "720x720", "1240x1080"] {
        let png = tmp.join(format!("crate-boxes-{size}.png"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.1);
        }
        let out = cmd
            .args(["--snapshot", "crate:0:boxes", png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_TEXT_SIZE", "normal")
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_SNAPSHOT_SHELF_SPACE", "10")
            .env("POCKETUI_ES_SYSTEMS", &cfg_file)
            .env("POCKETUI_DATA", &data)
            .output()
            .expect("run pocket-ui");
        assert!(out.status.success(), "crate at {size}: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let lines: Vec<&str> = stdout.lines().filter(|l| l.starts_with("crate boxes ")).collect();
        assert_eq!(lines.len(), 28, "crate at {size}: one line for each game in the crate:\n{stdout}");
        for l in lines {
            let v = |k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).and_then(|v| v.parse::<usize>().ok()).unwrap_or_else(|| panic!("crate at {size}: no {k} in \"{l}\""));
            if v("cut") > 0 || v("overlap") > 0 || v("painted") == 0 {
                wrong.push(format!("crate at {size}: {l}"));
            }
            if v("rest") == 1 && v("more") == 1 && v("cover") < 60 {
                wrong.push(format!("crate at {size}, more boxes to the right, yet the floor is mostly bare: {l}"));
            }
            if size == "1280x720" && (v("painted"), v("of"), v("peek")) != (4, 4, 0) {
                wrong.push(format!("crate at {size}, not all four boxes whole on the screen: {l}"));
            }
        }
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Shelf space's crate on Home in the Shelf look stands on the board as a cardboard box, not as one more case among the
/// games (19.11.2026: "Crate" was a plain case's spine): its place in the row is wider than it is high, and nothing on Home
/// floats or stands inside another at any selection, the crate's too.
#[test]
fn the_crate_on_home_is_a_box_on_the_board() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for size in ["640x480", "1240x1080", "1280x720"] {
        let (out, _) = run_in(&tmp, &stub, Some(false), "shelf", size, "crate:0:home-rests");
        let line = out.lines().find(|l| l.starts_with("rests frames=")).unwrap_or_else(|| panic!("no rests line at {size}:\n{out}"));
        let frames: u64 = line.split_whitespace().find_map(|w| w.strip_prefix("frames=")).unwrap().parse().unwrap();
        assert!(frames > 20, "home at {size}: only {frames} frames checked");
        let (bw, bh) = out.lines().find_map(|l| l.strip_prefix("home crate ")).and_then(|s| s.split_once('x'))
            .map(|(a, b)| (a.parse::<i32>().unwrap(), b.parse::<i32>().unwrap()))
            .unwrap_or_else(|| panic!("the crate was never recorded on Home at {size}:\n{out}"));
        assert!(bw > bh, "home at {size}: the crate stands {bw}x{bh}, a case's shape, not a box's");
        wrong.extend(out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("home at {size}: {f}")));
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

/// Shelf space's crate on a library of `games` games (four consoles, a quarter each) with `places` places on the shelf:
/// the lines of `crate:<row>:cost`, (scene, spines asked for in the frame, their bytes, the frame's CPU time in µs).
fn crate_cost(tmp: &Path, stub: &Option<Stub>, games: usize, places: usize, size: &str) -> Vec<(String, usize, usize, u64)> {
    let dir = tmp.join(format!("crate-{games}"));
    let (cfg_file, data) = (dir.join("es_systems.cfg"), dir.join("data"));
    if !cfg_file.exists() {
        std::fs::create_dir_all(&data).unwrap();
        let mut cfg = vec!["<systemList>".to_string()];
        for (id, full, ext) in [("gba", "Game Boy Advance", ".gba"), ("snes", "Super Nintendo", ".sfc"), ("psx", "PlayStation", ".chd"), ("megadrive", "Mega Drive", ".md")] {
            let d = dir.join("roms").join(id);
            std::fs::create_dir_all(&d).unwrap();
            cfg.push(format!("  <system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>{ext}</extension></system>", d.display()));
            for i in 0..games / 4 {
                std::fs::write(d.join(format!("{full} Story {i:05} (USA){ext}")), b"\0").unwrap();
            }
        }
        cfg.push("</systemList>".into());
        std::fs::write(&cfg_file, cfg.join("\n") + "\n").unwrap();
        std::fs::write(data.join("settings.json"), serde_json::json!({"onboarded": true, "theme": "shelf"}).to_string()).unwrap();
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", "crate:0:cost", tmp.join("cost.png").to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SNAPSHOT_SHELF_SPACE", places.to_string())
        .env("POCKETUI_ES_SYSTEMS", &cfg_file)
        .env("POCKETUI_DATA", &data)
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{games} games at {size}: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<_> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("crate cost "))
        .map(|l| {
            println!("{games} games, {places} places at {size}: {l}");
            let v = |k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {k} in \"{l}\""));
            assert_eq!((v("crate"), v("shelf")), ((games - places).to_string().as_str(), places.to_string().as_str()), "{l}");
            (v("what").to_string(), v("spines").parse().unwrap(), v("bytes").parse().unwrap(), v("cpu_us").parse().unwrap())
        })
        .collect();
    assert_eq!(lines.len(), 11, "{games} games at {size}: three games selected, three picked, five moments of a swap:\n{stdout}");
    lines
}

/// Escaped bug (1.0.1, an Android player with a big library in the crate: pocket-ui was closed by the system): every
/// frame of the crate made and held the spine of every game in it, 80 KB each on a 1920x1080 screen. 5,000 games in the
/// crate and a full shelf of 500: a frame asks for the spines that stand on the screen only, at rest, while a game is
/// picked to make room and while the two swap.
#[test]
fn a_crate_of_thousands_of_games_makes_only_the_spines_on_the_screen() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    for size in ["1920x1080", "640x480"] {
        for (what, spines, bytes, _) in crate_cost(&tmp, &stub, 5_500, 500, size) {
            assert!(spines > 0 && spines <= 80, "{what} at {size}: a frame asked for {spines} spines");
            assert!(bytes <= 8 << 20, "{what} at {size}: a frame's spines take {bytes} bytes");
        }
    }
    drop(stub);
}

/// A frame of the crate costs in proportion to its games: eight times the games take nowhere near 64 times the CPU
/// time (looking each game up in the list of the others froze the swap of a big library).
#[test]
fn a_frame_of_the_crate_costs_no_more_than_its_games_do() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let (few, many) = (crate_cost(&tmp, &stub, 5_000, 20, "1280x720"), crate_cost(&tmp, &stub, 40_000, 20, "1280x720"));
    drop(stub);
    for ((what, _, _, a), (_, _, _, b)) in few.iter().zip(&many) {
        assert!(*b < 16 * a, "{what}: a frame took {a} µs with 5,000 games and {b} µs with 40,000");
    }
}
