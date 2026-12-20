//! Settings › Look › Seasons stays put (06.12.2026, on the Mini V2 with Seasons on: "the decorations jump around
//! way too much"): the season's pieces were placed round the current shelf's case out (the Cabinet) and round the row's
//! length and tallest case (the Shelf), so they moved, grew, shrank or came and went with every shelf, with every case of
//! a mixed shelf, and between Home's row and a console's row.
//!
//! Every frame of a walk (`--snapshot seasons-walk:<look>:<keys>`: along a shelf, to the next shelves, a page on with
//! the shoulders, into a console's row and back, the frames between the keys at 60 a second, so the case coming out and
//! the shelf gliding are seen too) says where each piece was painted; on every look, screen, era theme, season and
//! setting all of them must be the same, and there must be something (no setting that shows nothing on Home).
//!
//! The update tour's picture of Seasons (`update_tour::LIVE`): for Off, Lights only and On it is the player's own Home
//! with that setting, its pieces exactly where the shelf has them ("the Seasons preview doesn't go
//! along correctly": the picture was the decorated sample cabinet for every choice).
//!
//! On the made-up library of tests/common/shelf_library.rs. Needs python3 on Linux without a compositor
//! (scripts/wayland-stub.py).

// The shared library's helpers this file doesn't call (`run`, `library`).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// The keys of a walk (see `App::seasons_walk_snapshot`): the Shelf look starts on Home's row at the Super Nintendo,
/// goes along it, into its 40 games and along them (the row scrolls), a page on and back, and out to Home again; the
/// Cabinet starts on Continue and goes along the shelves, down to the next ones (the mixed Favourites shelf: cases of
/// every size), a page on and back up.
fn keys(look: &str) -> &'static str {
    if look == "cabinet" {
        "rrrrrrdrrrrrrdrrrrdrrlllRuuLuuu"
    } else {
        "rrrlllllarrrrrrrrrrrrRLlllbrrr"
    }
}

/// One walk: (frames, every frame's `decor=`, its first frame's decor). `extra` adds settings.json keys,
/// `env` the run's own variables.
#[allow(clippy::too_many_arguments)]
fn walk(tmp: &Path, stub: &Option<Stub>, name: &str, look: &str, size: &str, extra: &[(&str, serde_json::Value)], env: &[(&str, &str)], state: &str) -> (usize, Vec<String>, String) {
    let frames = walk_lines(tmp, stub, name, look, size, extra, env, state);
    // An empty layout (`[] dy=…`) painted nothing: the same as none.
    let decor = |l: &str| l.split_once(" decor=").map(|(_, d)| if d.starts_with("[]") { "none".to_string() } else { d.to_string() }).unwrap_or_default();
    let first = frames.first().map(|l| decor(l)).unwrap_or_default();
    let seen = frames.iter().map(|l| decor(l)).collect();
    (frames.len(), seen, first)
}

/// One walk's lines of Home's frames (and the tour's `tour-live` and the look step's `look-preview` lines), as `walk`
/// reads them.
#[allow(clippy::too_many_arguments)]
fn walk_lines(tmp: &Path, stub: &Option<Stub>, name: &str, look: &str, size: &str, extra: &[(&str, serde_json::Value)], env: &[(&str, &str)], state: &str) -> Vec<String> {
    let lib = library_in(&tmp.join(format!("lib-{name}")), None, look);
    let file = lib.join("data").join("settings.json");
    let mut settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    settings["seasons"] = serde_json::json!("on");
    for (k, v) in extra {
        settings[*k] = v.clone();
    }
    std::fs::write(&file, settings.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    cmd.env("POCKETUI_ROOM_DATE", "12-15")
        .env("POCKETUI_SEASONS_WALK_MS", "300")
        .env("POCKETUI_SNAPSHOT_PNG", "0");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd
        .args(["--snapshot", state, tmp.join(format!("{name}.png")).to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    // Home's frames only: a key that leads off the shelf (Up past the cabinet's top shelf) paints another page.
    stdout.lines().filter(|l| (l.starts_with("seasons-walk ") && l.contains(" home=1 ")) || l.starts_with("tour-live ") || l.starts_with("look-preview ")).map(str::to_string).collect()
}

/// The walks of `cases` side by side (each its own process): name → (frames, decor seen, first frame's).
type Case = (String, &'static str, &'static str, Vec<(&'static str, serde_json::Value)>, Vec<(&'static str, &'static str)>);

fn walks(cases: Vec<Case>) -> Vec<(String, usize, Vec<String>, String)> {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let stub = wayland(&tmp);
    let stub = &stub;
    let tmp = &tmp;
    let mut out = Vec::new();
    for chunk in cases.chunks(4) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = chunk
                .iter()
                .map(|(name, look, size, extra, env)| {
                    s.spawn(move || {
                        let state = format!("seasons-walk:{look}:{}", keys(look));
                        let (n, seen, first) = walk(tmp, stub, name, look, size, extra, env, &state);
                        (name.clone(), n, seen, first)
                    })
                })
                .collect();
            for j in jobs {
                out.push(j.join().unwrap());
            }
        });
    }
    out
}

fn assert_calm(results: &[(String, usize, Vec<String>, String)], min_keys: usize) {
    let mut wrong = Vec::new();
    for (name, frames, seen, first) in results {
        if *frames < min_keys {
            wrong.push(format!("{name}: only {frames} frames"));
            continue;
        }
        if first == "none" || first.is_empty() {
            wrong.push(format!("{name}: Home's first frame shows no decoration with Seasons on"));
        }
        // The walk never leaves the look: a frame without the season's pieces is a piece gone missing.
        let gone = seen.iter().filter(|d| *d == "none").count();
        if gone > 0 {
            wrong.push(format!("{name}: {gone} of {} frames painted none of the season's pieces", seen.len()));
        }
        let mut kinds: Vec<&String> = seen.iter().filter(|d| *d != "none").collect();
        kinds.dedup();
        let mut distinct: Vec<&String> = seen.iter().filter(|d| *d != "none").collect();
        distinct.sort();
        distinct.dedup();
        if distinct.len() > 1 {
            wrong.push(format!("{name}: the pieces moved {} times between {} frames, {} different placements:\n  {}", kinds.len() - 1, seen.len(), distinct.len(), distinct.iter().take(4).map(|d| d.chars().take(400).collect::<String>()).collect::<Vec<_>>().join("\n  ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Both looks Seasons decorates, on the handhelds' screens (the Mini V2's 1240x1080, 1280x720, the Brick's 1024x768, the
/// Plus's 640x480, the square), in December, the night's room.
#[test]
fn the_season_s_pieces_stay_put_on_every_look_and_screen() {
    let mut cases: Vec<Case> = Vec::new();
    for look in ["shelf", "cabinet"] {
        for size in ["1240x1080", "1280x720", "1024x768", "640x480", "720x720"] {
            cases.push((format!("{look}-{size}"), look, size, vec![], vec![]));
        }
    }
    let results = walks(cases);
    assert_calm(&results, keys("shelf").len().min(keys("cabinet").len()));
}

/// The era themes (their lamp and rail in the room), Light appearance, the other seasons and Lights only: the same.
#[test]
fn the_season_s_pieces_stay_put_in_every_era_season_and_setting() {
    let mut cases: Vec<Case> = Vec::new();
    for look in ["shelf", "cabinet"] {
        for colours in ["eighties", "nineties", "two-thousands"] {
            cases.push((format!("{look}-{colours}"), look, "1240x1080", vec![("colours", serde_json::json!(colours))], vec![]));
        }
        cases.push((format!("{look}-light"), look, "1024x768", vec![("appearance", serde_json::json!("light"))], vec![]));
        cases.push((format!("{look}-newyear"), look, "1240x1080", vec![], vec![("POCKETUI_ROOM_DATE", "12-30")]));
        cases.push((format!("{look}-winter"), look, "1280x720", vec![], vec![("POCKETUI_ROOM_DATE", "01-20")]));
        cases.push((format!("{look}-lights"), look, "1240x1080", vec![("seasons", serde_json::json!("lights"))], vec![]));
    }
    let results = walks(cases);
    assert_calm(&results, keys("shelf").len().min(keys("cabinet").len()));
}

/// The Cabinet's wreath never hangs where a case out of its shelf stands: in the warm room and the three era rooms, on
/// the handhelds' screens, no frame of the walk has the wreath (with its ribbon) where any case out of any shelf can
/// stand, and at the end of each key, the case out at rest, the two never overlap. In the era rooms the rail and the
/// console leave the wall over the console too low for it, and it hung half behind the case out at rest; it hangs
/// over the console where there is room, else the wall stays bare. The warm room keeps its wreath.
#[test]
fn the_wreath_never_hangs_behind_a_case_out() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut cases: Vec<(Option<&str>, &str)> = Vec::new();
    for colours in [None, Some("eighties"), Some("nineties"), Some("two-thousands")] {
        for size in ["1240x1080", "1920x1080", "1280x720", "1024x768", "640x480", "720x720"] {
            cases.push((colours, size));
        }
    }
    let rect = |l: &str, key: &str| -> Option<(i32, i32, i32, i32)> {
        let v = l.split_whitespace().find_map(|w| w.strip_prefix(key))?;
        let n: Vec<i32> = v.split(',').filter_map(|p| p.parse().ok()).collect();
        (n.len() == 4).then(|| (n[0], n[1], n[2], n[3]))
    };
    let meet = |a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)| a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3;
    let mut wrong = Vec::new();
    let (tmp, stub) = (&tmp, &stub);
    for chunk in cases.chunks(4) {
        let runs: Vec<(String, Vec<String>)> = std::thread::scope(|s| {
            let jobs: Vec<_> = chunk
                .iter()
                .map(|&(colours, size)| {
                    s.spawn(move || {
                        let name = format!("wreath-{}-{size}", colours.unwrap_or("warm"));
                        let extra: Vec<(&str, serde_json::Value)> = colours.map(|c| ("colours", serde_json::json!(c))).into_iter().collect();
                        let lines = walk_lines(tmp, stub, &name, "cabinet", size, &extra, &[("POCKETUI_SEASONS_WALK_MS", "500")], &format!("seasons-walk:cabinet:{}", keys("cabinet")));
                        (name, lines)
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).collect()
        });
        for (name, lines) in runs {
            if lines.is_empty() {
                wrong.push(format!("{name}: no frame of Home"));
                continue;
            }
            let mut hung = false;
            let mut rested = 0;
            for (i, l) in lines.iter().enumerate() {
                let Some(wreath) = rect(l, "wreath=") else { continue };
                hung = true;
                if let Some(reach) = rect(l, "reach=").filter(|r| meet(wreath, *r)) {
                    wrong.push(format!("{name}: the wreath {wreath:?} hangs where a case out can stand {reach:?}: {}", l.chars().take(90).collect::<String>()));
                    break;
                }
                // the key's last frame (the next key's frames count their time again from 0): the case out at rest
                let ms = |l: &str| l.split_whitespace().find_map(|w| w.strip_prefix("ms=")).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                let last = lines.get(i + 1).is_none_or(|n| ms(n) < ms(l));
                rested += (last && rect(l, "out=").is_some()) as usize;
                if let Some(out) = rect(l, "out=").filter(|o| last && meet(wreath, *o)) {
                    wrong.push(format!("{name}: the case out {out:?} at rest covers the wreath {wreath:?}"));
                    break;
                }
            }
            if !hung && name.starts_with("wreath-warm-") && ["1240x1080", "1024x768"].iter().any(|s| name.ends_with(s)) {
                wrong.push(format!("{name}: the warm room lost its wreath"));
            }
            // a wreath was checked against cases out at rest, not only against where they may stand
            if hung && rested < 3 {
                wrong.push(format!("{name}: only {rested} frames with a case out at rest"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The look step's previews (Settings › Look › Choose a look, and the first start's look step) paint each look as its
/// shelf will be: with Seasons on in December the Shelf's and the Cabinet's previews show the season's pieces (the
/// Cabinet's preview showed none while the real shelf had them), with Seasons off none.
#[test]
fn the_look_previews_show_the_season() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for size in ["1240x1080", "1280x720", "1024x768", "640x480"] {
        for setting in ["on", "off"] {
            let name = format!("look-{size}-{setting}");
            let lines = walk_lines(&tmp, &stub, &name, "shelf", size, &[("seasons", serde_json::json!(setting))], &[("POCKETUI_LOOK_PREVIEW_REPORT", "1")], "setup:look");
            for theme in ["Shelf", "Cabinet"] {
                let Some(line) = lines.iter().find(|l| l.starts_with(&format!("look-preview theme={theme} "))) else {
                    wrong.push(format!("{name}: no {theme} preview painted"));
                    continue;
                };
                let decor = line.split_once(" decor=").map_or("", |(_, d)| d);
                let shown = !(decor.is_empty() || decor == "none" || decor.starts_with("[]"));
                if shown != (setting == "on") {
                    wrong.push(format!("{name}: the {theme} preview with Seasons {setting} painted {}", decor.chars().take(120).collect::<String>()));
                }
            }
        }
    }
    drop(stub);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The update tour's first page (Seasons): stepping Off → Lights only → On, its picture is the player's Home with that
/// setting, made in the step's own frame, its pieces exactly where Home has them (the walk's), Off with none.
#[test]
fn the_tour_s_seasons_picture_is_the_shelf_with_the_choice() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let stub = wayland(&tmp);
    let mut wrong = Vec::new();
    for look in ["shelf", "cabinet"] {
        let size = "1240x1080";
        // Home with each setting, as the walk sees it (its first frame: Home at rest).
        let home: Vec<String> = ["off", "lights", "on"]
            .iter()
            .map(|m| walk(&tmp, &stub, &format!("home-{look}-{m}"), look, size, &[("seasons", serde_json::json!(m))], &[], &format!("seasons-walk:{look}:")).2)
            .collect();
        // The tour, Seasons Off as set on a new handheld, stepped right: one picture per value, in the frame of the step.
        for (v, keys) in ["", "r", "rr"].iter().enumerate() {
            let (_, _, line) = walk(
                &tmp,
                &stub,
                &format!("tour-{look}-{v}"),
                look,
                size,
                &[("seasons", serde_json::json!("off"))],
                &[("POCKETUI_TOUR_LIVE_REPORT", "1")],
                &format!("tour-new:seasons:{keys}"),
            );
            if line != home[v] {
                wrong.push(format!("{look}, value {v}: the tour's picture shows\n  {}\nwhere Home shows\n  {}", line.chars().take(300).collect::<String>(), home[v].chars().take(300).collect::<String>()));
            }
        }
        if home[0] != "none" || home[1] == "none" || home[2] == "none" || home[1] == home[2] && look == "cabinet" {
            wrong.push(format!("{look}: Off, Lights only and On should show nothing, the string, the pieces: {home:?}"));
        }
    }
    drop(stub);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The Shelf look's string of lights reads as lights on every screen. On 640x480 the plank's face is a few screen pixels
/// tall and the bulbs on it read as a row of dots in the wood: there the string hangs from the plank's lower edge,
/// fourteen or so bulbs across, each with its halo above the hint bar. Screens whose face holds the bulbs (720x720 and
/// larger) keep the string on the face, its lowest bulb above the hint bar too. Home's first frame, six screens.
#[test]
fn the_shelf_s_lights_are_seen_on_every_screen() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let stub = wayland(&tmp);
    let field = |s: &str, name: &str| -> Option<i32> { s.split(&format!(" {name}: ")).nth(1)?.split(|c: char| c == ',' || c == ' ' || c == '}').next()?.parse().ok() };
    let mut wrong = Vec::new();
    for size in ["640x480", "720x720", "1024x768", "1280x720", "1240x1080", "1920x1080"] {
        let lines = walk_lines(&tmp, &stub, &format!("lights-{size}"), "shelf", size, &[("seasons", serde_json::json!("lights"))], &[], "seasons-walk:shelf:");
        let Some(first) = lines.first() else {
            wrong.push(format!("{size}: no frame of Home"));
            continue;
        };
        let hint = first.split_whitespace().find_map(|w| w.strip_prefix("hint=")).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let short = size == "640x480";
        let (kind, foot) = if short { ("Hang {", 5) } else { ("String {", 4) };
        let Some(string) = first.split_once(kind).map(|(_, s)| s) else {
            wrong.push(format!("{size}: no {kind}..}} of lights: {}", first.chars().take(240).collect::<String>()));
            continue;
        };
        let (Some(x0), Some(x1), Some(y), Some(span), Some(sag), Some(k)) =
            (field(string, "x0"), field(string, "x1"), field(string, "y"), field(string, "span"), field(string, "sag"), field(string, "k"))
        else {
            wrong.push(format!("{size}: string unread: {string}"));
            continue;
        };
        if hint <= 0 || y + sag + foot * k > hint {
            wrong.push(format!("{size}: the string's lowest bulb ends at {} under the hint bar's top {hint}", y + sag + foot * k));
        }
        if short && !(12..=16).contains(&(2 * (x1 - x0) / span.max(1))) {
            wrong.push(format!("{size}: {} bulbs across", 2 * (x1 - x0) / span.max(1)));
        }
    }
    drop(stub);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
