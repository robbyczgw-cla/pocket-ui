//! Settings → Games → Shelf space is Off unless a player switches it on (19.11.2026: optional):
//! after the update a shelf looks exactly as before. Off, the made-up library's Home and a system's row are the same
//! picture whether shelf_space.json is missing, says Off, or still holds the games of an earlier time it was on; Home has no
//! Crate row; and only Settings' question switches it on (no first-start step writes the file).
//!
//! On the made-up library of tests/common/shelf_library.rs. Needs python3 on Linux without a compositor
//! (scripts/wayland-stub.py).

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// pocket-ui `--snapshot <state>` on the made-up library with `space` as shelf_space.json (None: no file): the picture's
/// pixels and the words painted.
fn shot(tmp: &Path, stub: &Option<Stub>, name: &str, space: Option<&str>, state: &str) -> (Vec<u8>, String) {
    let lib = library_in(&tmp.join(format!("lib-{name}")), None, "shelf");
    if let Some(space) = space {
        std::fs::write(lib.join("data/shelf_space.json"), space).unwrap();
    }
    let png = tmp.join(format!("{name}.png"));
    let words = tmp.join(format!("{name}.txt"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
        .env("POCKETUI_VISIBLE_TEXT", &words)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    // Nothing of the snapshot run switched it on.
    let after = std::fs::read_to_string(lib.join("data/shelf_space.json")).unwrap_or_default();
    assert!(!after.contains(r#""limit":1"#) && !after.contains(r#""limit":2"#) && !after.contains(r#""limit":5"#), "{name}: switched on by itself: {after}");
    (std::fs::read(&png).unwrap(), std::fs::read_to_string(&words).unwrap_or_default())
}

#[test]
fn off_by_default_the_shelf_looks_as_before_and_home_has_no_crate() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let shelf = |n: usize| (0..n).map(|i| format!("\"/made-up/{i}.sfc\"")).collect::<Vec<_>>().join(",");
    let left_over = format!(r#"{{"limit":null,"shelf":[{}]}}"#, shelf(3));
    for state in ["shelf::shelf", "shelf:snes:shelf:games:0", "shelf:snes:shelf:games:12"] {
        let tag = state.replace(':', "_");
        let (none, words) = shot(&tmp, &stub, &format!("none{tag}"), None, state);
        let (off, _) = shot(&tmp, &stub, &format!("off{tag}"), Some(r#"{"limit":null,"shelf":[]}"#), state);
        let (old, _) = shot(&tmp, &stub, &format!("old{tag}"), Some(&left_over), state);
        assert!(none == off && off == old, "{state}: Off must look the same with no file, Off, and an old shelf left in it");
        assert!(!words.lines().any(|l| l == "Crate" || l.contains("in the crate")), "{state}: no crate while Off: {words}");
    }
    drop(stub);
}

/// The first start's steps never write the file (it is Settings' question alone, `app_crate::shelf_space_step`).
#[test]
fn no_first_start_step_switches_shelf_space_on() {
    let src = std::fs::read_to_string(Path::new(&ROOT).join("src/setup.rs")).unwrap();
    assert!(!src.contains("shelf_space"), "src/setup.rs must not touch Shelf space");
    let callers: Vec<PathBuf> = std::fs::read_dir(Path::new(&ROOT).join("src"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter(|p| std::fs::read_to_string(p).unwrap_or_default().contains(".switch_on("))
        .collect();
    let names: Vec<String> = callers.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| n == "app_crate.rs" || n == "shelf_space.rs"), "Shelf space switched on outside Settings: {names:?}");
}

/// `crate:0:press:<buttons>` on the made-up library with `shelf` (file names under roms/) on a full shelf: what each
/// button did, one line each, and the shelf saved afterwards (file names).
fn pressed(tmp: &Path, stub: &Option<Stub>, name: &str, shelf: &[&str], buttons: &str) -> (Vec<String>, Vec<String>) {
    let lib = library_in(&tmp.join(format!("lib-{name}")), None, "shelf");
    let file = lib.join("data/shelf_space.json");
    let paths: Vec<PathBuf> = shelf.iter().map(|g| lib.join("roms").join(g)).collect();
    std::fs::write(&file, serde_json::json!({"limit": shelf.len(), "shelf": paths}).to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", &format!("crate:0:press:{buttons}"), tmp.join(format!("{name}.png")).to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{buttons}: {}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.starts_with("crate press ")).map(String::from).collect();
    assert_eq!(lines.len(), buttons.split(',').count(), "{lines:?}");
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let saved = saved["shelf"].as_array().unwrap().iter().map(|p| Path::new(p.as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()).collect();
    (lines, saved)
}

/// The number after `key=` in a line of [`pressed`] ("-" as None).
fn number(line: &str, key: &str) -> Option<usize> {
    line.split(' ').find_map(|w| w.strip_prefix(key)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {key} in {line}")).parse().ok()
}

/// The crate's buttons as a player presses them: L1/R1 from console to console, and a swap on a shelf that still names a
/// game the card has lost: the offered game, the last one Right reaches and the one that goes are the games on screen,
/// and the player goes on from the same place in the crate.
#[test]
fn the_crate_jumps_by_console_and_swaps_the_games_on_screen() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let quest = |i: usize| format!("snes/Made-up Quest {i:02} (USA).sfc");
    let (q0, q1) = (quest(0), quest(1));
    let shelf = ["snes/Lost (USA).sfc", q0.as_str(), q1.as_str()];

    let (lines, _) = pressed(&tmp, &stub, "jump", &shelf, "right,r1,r1,right,l1,l1,l1,l1");
    let at: Vec<usize> = lines.iter().map(|l| number(l, "sel").unwrap()).collect();
    // The crate's first boxes: 5 Game Boy Advance games, 4 GameCube games, then the Mega Drive's.
    assert_eq!(at, [1, 5, 9, 10, 9, 5, 0, 0], "R1: each next console's first game; L1: this console's first game, then the ones before: {lines:?}");

    // R1 to the second console, A, Right past the shelf's end, A.
    let (lines, saved) = pressed(&tmp, &stub, "swap", &shelf, "r1,a,right,right,right,a,land");
    assert_eq!(number(&lines[1], "pick"), Some(0), "neither was played: the first game on screen is offered: {lines:?}");
    assert_eq!(number(&lines[4], "pick"), Some(1), "Right ends on the last game on screen: {lines:?}");
    assert_eq!(number(&lines[5], "way"), Some(1), "{lines:?}");
    assert_eq!(number(&lines[6], "sel"), number(&lines[0], "sel"), "the place in the crate stays: {lines:?}");
    assert!(lines[6].ends_with("is on the shelf now"), "{lines:?}");
    assert_eq!(saved[..2], ["Lost (USA).sfc", "Made-up Quest 00 (USA).sfc"], "{saved:?}");
    assert!(!saved[2].contains("Quest"), "the last game on screen went into the crate: {saved:?}");

    // Every game of the shelf is lost: nothing to pick from, the game takes one of their places.
    let (lines, saved) = pressed(&tmp, &stub, "all-lost", &["snes/Lost (USA).sfc"], "a,land");
    assert!(lines[1].ends_with("is on the shelf now"), "{lines:?}");
    assert!(saved.len() == 1 && !saved[0].contains("Lost"), "{saved:?}");
    drop(stub);
}

/// The card refuses the write: no case goes on its way, no line says the game is on the shelf, the crate has all its games
/// still, and the saved shelf is the old one.
#[test]
fn a_swap_the_card_refuses_is_not_shown_as_one() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let (lines, saved) = pressed(&tmp, &stub, "refused", &["snes/Made-up Quest 00 (USA).sfc"], "right,refuse,a,a,land");
    for l in &lines[3..] {
        assert!(number(l, "way") == Some(0) && number(l, "pick").is_none(), "{lines:?}");
        assert!(l.ends_with("toast=Couldn't save. Is the card full or read-only?"), "{lines:?}");
        assert_eq!((number(l, "sel"), number(l, "of")), (number(&lines[0], "sel"), number(&lines[0], "of")), "{lines:?}");
    }
    assert_eq!(saved, ["Made-up Quest 00 (USA).sfc"]);
    drop(stub);
}
