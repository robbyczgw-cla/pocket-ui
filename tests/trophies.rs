//! Cozy extras → Trophies (`pocket_ui::trophies`, `app_trophies`, docs/user/achievements.md "Trophies on the shelf"), as
//! the player meets it on the made-up library of tests/common/shelf_library.rs with RetroAchievements tallies kept for
//! a few of its games (as pocket-core and the lookup keep them, `<data>/achievements/games/<system>/<game>.json`):
//!
//! - off until switched on: no Trophies shelf in the Cabinet and the Shelf look as it always was;
//! - on: a Trophies shelf after Continue and Favourites with every game that has a cup, the console with the newest cup
//!   first and the best cup first within it; a game with nothing unlocked has none;
//! - in the Shelf look a console's cups stand after its bookend, and nothing there floats or stands inside a case.
//!
//! Needs python3 on Linux without a compositor (scripts/wayland-stub.py).

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// (system, ROM stem, unlocked, total, updated): Super Mario 64 is the newest (silver), Super Metroid gold, Chrono Trigger
/// bronze, Golden Sun gold but the oldest, Mario Kart 64 played without an unlock (no cup).
const TALLIES: &[(&str, &str, u32, u32, u64)] = &[
    ("n64", "Super Mario 64 (USA)", 40, 61, 1_794_000_500),
    ("snes", "Super Metroid (Japan, USA) (En,Ja)", 49, 49, 1_794_000_300),
    ("snes", "Chrono Trigger (USA)", 10, 64, 1_794_000_200),
    ("gba", "Golden Sun (USA, Europe)", 60, 60, 1_794_000_100),
    ("n64", "Mario Kart 64 (USA)", 0, 30, 1_794_000_900),
];

/// The library in `dir` with the tallies kept and Trophies as `trophies` says (None: settings.json says nothing, as on a
/// Pocket that never switched it).
fn library_with(dir: &Path, theme: &str, trophies: Option<bool>) -> PathBuf {
    let lib = library_in(dir, Some(false), theme);
    let data = lib.join("data");
    for (system, stem, unlocked, total, updated) in TALLIES {
        let file = pocket_ui::achievements::snapshot::Summary::path(&data, system, Path::new(&format!("{stem}.rom")));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let tally = serde_json::json!({ "game_id": 7, "title": stem, "total": total, "unlocked": unlocked, "updated": updated });
        std::fs::write(file, tally.to_string()).unwrap();
    }
    if let Some(on) = trophies {
        let path = lib.join("data/settings.json");
        let mut settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        settings["extras"] = serde_json::json!({ "trophies": on });
        std::fs::write(path, settings.to_string()).unwrap();
    }
    lib
}

/// `--snapshot <state>` of the library: its output.
fn snapshot(tmp: &Path, stub: &Option<Stub>, lib: &Path, size: &str, state: &str) -> String {
    snapshot_env(tmp, stub, lib, size, state, &[])
}

/// `snapshot` with more of the environment (Android's handheld view: `POCKETUI_ANDROID_PROFILE=1`).
fn snapshot_env(tmp: &Path, stub: &Option<Stub>, lib: &Path, size: &str, state: &str, env: &[(&str, &Path)]) -> String {
    let png = tmp.join(format!("{}-{size}.png", state.replace(':', "_")));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.envs(env.iter().map(|(k, v)| (*k, v.as_os_str())));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SNAPSHOT_FROZEN", "all")
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The Cabinet's Trophies shelf as the snapshot reports it: its games ("system/name"), None without the shelf.
fn trophies_shelf(stdout: &str) -> Option<Vec<String>> {
    stdout.lines().find_map(|l| l.strip_prefix("cabinet-shelf trophies|")).map(|g| g.split(';').filter(|g| !g.is_empty()).map(str::to_string).collect())
}

/// Off until the player switches it on (0.9: nothing new starts by itself); on, the Trophies shelf holds every game with
/// a cup in the cups' order.
#[test]
fn the_trophies_shelf_comes_only_when_switched_on_with_every_cup_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    for (name, setting) in [("unset", None), ("off", Some(false))] {
        let lib = library_with(&tmp.path().join(format!("lib-{name}")), "cabinet", setting);
        let out = snapshot(tmp.path(), &stub, &lib, "1280x720", "series:cabinet");
        assert!(out.contains("cabinet-shelf console snes|"), "{name}: the report ran:\n{out}");
        assert_eq!(trophies_shelf(&out), None, "{name}: no Trophies shelf while it is off");
    }
    let lib = library_with(&tmp.path().join("lib-on"), "cabinet", Some(true));
    let out = snapshot(tmp.path(), &stub, &lib, "1280x720", "series:cabinet");
    let shelf = trophies_shelf(&out).unwrap_or_else(|| panic!("a Trophies shelf with Trophies on:\n{out}"));
    let want = ["n64/Super Mario 64", "snes/Super Metroid", "snes/Chrono Trigger", "gba/Golden Sun"];
    assert_eq!(shelf.len(), want.len(), "a cup for each game with an unlock, none for Mario Kart 64: {shelf:?}");
    for (got, want) in shelf.iter().zip(want) {
        assert!(got.starts_with(want), "the newest console first, the best cup first in it: {shelf:?}");
    }
}

/// The Shelf look with Trophies on: the N64's and the GBA's cups stand after the bookend (short rows: a row that scrolls,
/// as the 40 SNES games, has no room after it for anything), and at every selection on the handhelds' sizes nothing
/// floats or stands inside a case (`scene_check`, as tests/scene_rests.rs).
#[test]
fn the_cups_after_the_bookend_never_stand_over_a_case() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    let mut wrong = Vec::new();
    for size in ["640x480", "1024x768", "720x720", "1280x720"] {
        for row in ["n64", "gba"] {
            let lib = library_with(&tmp.path().join(format!("lib-{row}-{size}")), "shelf", Some(true));
            let out = snapshot(tmp.path(), &stub, &lib, size, &format!("bench-playful:{row}:rests"));
            let seen = out.lines().find_map(|l| l.strip_prefix("rests seen: ")).unwrap_or_default();
            assert!(seen.split(" | ").any(|k| k.starts_with("decoration")), "{row} at {size}: the cups stand after the row; seen: {seen}");
            wrong.extend(out.lines().filter_map(|l| l.strip_prefix("rests fault: ")).map(|f| format!("{row} at {size}: {f}")));
        }
    }
    drop(stub);
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.join("\n"));
}

/// Android's handheld view (Linux's Cabinet and Shelf, the player keeping the tallies in the app's achievements folder):
/// Settings › Look › Cozy extras has the Trophies row, and the Cabinet its Trophies shelf, on the RG556's and the Mini V2's
/// screens. Until 0.9 the row was left out there, so the shelf could not be switched on from Settings.
#[test]
fn android_handheld_view_has_the_trophies_row_and_shelf() {
    use pocket_ui::cozy_extras::Extra;
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    let android = Path::new("1");
    let row = Extra::PAGE_ROWS.into_iter().filter(|e| e.built_in(true)).position(|e| e == Extra::Trophies).expect("Trophies is built on Android");
    let lib = library_with(&tmp.path().join("lib-android"), "cabinet", Some(true));
    for size in ["1920x1080", "1240x1080"] {
        let visible = tmp.path().join(format!("cozy-{size}.txt"));
        snapshot_env(tmp.path(), &stub, &lib, size, &format!("cozy:{row}"), &[("POCKETUI_ANDROID_PROFILE", android), ("POCKETUI_VISIBLE_TEXT", &visible)]);
        let shown = std::fs::read_to_string(&visible).unwrap_or_default();
        assert!(shown.lines().any(|l| l == "Trophies"), "{size}: the Trophies row on Android's Cozy extras page: {shown:?}");
        assert!(!shown.lines().any(|l| l == "TV plays the game"), "{size}: still no TV plays the game row on Android: {shown:?}");
        let out = snapshot_env(tmp.path(), &stub, &lib, size, "series:cabinet", &[("POCKETUI_ANDROID_PROFILE", android)]);
        let shelf = trophies_shelf(&out).unwrap_or_else(|| panic!("{size}: a Trophies shelf on Android with Trophies on:\n{out}"));
        assert_eq!(shelf.len(), 4, "{size}: a cup for each game with an unlock: {shelf:?}");
    }
}

/// The plaques' name tabs ("SNES · 2") hang over the Trophies shelf's cups only: on any shelf, none stands above the top
/// board, where the case out of the shelf, the lamp and the TV are (on the shelf under Trophies, whose own
/// shelf stood behind the board, its plaques and tabs hung on the showcase's wall; nothing clipped them to the cabinet).
/// Only screens of 1080 lines show it (the Mini V2, Android's handhelds): at 720 or 768 lines that shelf sinks out of view.
#[test]
fn the_plaques_never_hang_over_the_showcase() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_with(&tmp.path().join("lib-plaques"), "cabinet", Some(true));
    let is_tab = |s: &str| s.len() < 24 && s.rsplit_once(" · ").is_some_and(|(name, n)| !name.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let (mut seen, mut wrong) = (0, Vec::new());
    for (size, keys) in ["1280x720", "1024x768", "1240x1080"].into_iter().flat_map(|s| ["", "d", "dd", "ddd", "dddd"].map(|k| (s, k))) {
        let probe = tmp.path().join(format!("probe-{size}-{keys}.tsv"));
        let out = snapshot_env(tmp.path(), &stub, &lib, size, &format!("cabinet:{keys}"), &[("POCKETUI_NAV_PROBE", &probe)]);
        let board: i32 = out.lines().find_map(|l| l.strip_prefix("cabinet-outcome ")).and_then(|l| l.split(' ').find_map(|f| f.strip_prefix("board="))).and_then(|b| b.parse().ok()).unwrap_or_else(|| panic!("{size} cabinet:{keys}: no outcome line:\n{out}"));
        for line in std::fs::read_to_string(&probe).unwrap_or_default().lines() {
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            if f.len() == 5 && is_tab(f[4]) {
                seen += 1;
                if f[1].parse::<i32>().is_ok_and(|y0| y0 < board) {
                    wrong.push(format!("{size} cabinet:{keys}: tab {:?} at y {} above the top board at {board}", f[4], f[1]));
                }
            }
        }
    }
    assert!(seen > 0, "the Trophies shelf's tabs were seen at least once (on its own shelf)");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The Trophies shelf's case out of the shelf stands in the middle of the room left of the TV, the same for every cup
/// (the cup stays on its shelf): over the first cup it stood at the screen's left edge, far from the lamp and the TV on
/// 1920x1080.
#[test]
fn the_trophies_case_stands_in_the_middle_of_the_room() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_with(&tmp.path().join("lib-centre"), "cabinet", Some(true));
    let field = |out: &str, name: &str| -> Vec<i32> {
        let line = out.lines().find_map(|l| l.strip_prefix("cabinet-outcome ")).unwrap_or_else(|| panic!("no outcome line:\n{out}"));
        line.split(' ').find_map(|f| f.strip_prefix(&format!("{name}="))).unwrap_or_default().split(',').filter_map(|v| v.parse().ok()).collect()
    };
    for size in ["1920x1080", "1240x1080", "1280x720", "1024x768"] {
        let mut centres = Vec::new();
        for keys in ["dd", "ddrr"] {
            let out = snapshot(tmp.path(), &stub, &lib, size, &format!("cabinet:{keys}"));
            let (case, tv) = (field(&out, "case"), field(&out, "place"));
            assert!(case.len() == 4 && tv.len() == 4, "{size} {keys}: case {case:?} tv {tv:?}");
            centres.push((case[0] + case[2] / 2, tv[0]));
            // In the middle third of the room left of the TV (`show_centre` keeps room on its right for the game an open
            // case shows, so not at the exact middle).
            let room = tv[0];
            assert!((case[0] + case[2] / 2 - room / 2).abs() <= room / 6, "{size} cabinet:{keys}: the case at {case:?}, the room left of the TV is 0..{room}");
        }
        // About the same place for every cup (a cup of another console has a case of another size).
        assert!((centres[0].0 - centres[1].0).abs() <= centres[0].1 / 10, "{size}: the case moved from cup to cup: {centres:?}");
    }
}
