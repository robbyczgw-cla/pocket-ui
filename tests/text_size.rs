//! Settings → Look → Text size (docs/DESIGN.md, Type; `src/type_scale.rs`) against the snapshot suite: every
//! state of `tests/i18n-states.txt` is rendered at Large/German, and `layout-risk-states.txt` at all four corners
//! (Medium/Large × English/German), with scripts/curator-fake-library.py's
//! made-up library, and the text painter's record of where each string went (`POCKETUI_TEXT_BOXES`, `text::boxes`)
//! must show
//! - no string whose ink runs into another string's (`O`) or into a hint bar,
//! - no two strings on one line closer than a space (`T`: they would read as one word),
//! - no string cut by the top or bottom edge of the picture itself (`V`: a heading half off the screen),
//! - no string cut by the left or right edge of what it is painted into (`E`; a list's band cutting its rows at the
//!   top and bottom while they scroll is fine, and so is what a page marks as cut on purpose).
//!
//! A second test makes sure the size comes from settings.json and reaches the Settings row.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, scripts/wayland-stub.py (as
//! tests/i18n_snapshots.rs). About 700 snapshots, eight at a time.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

include!("common/root.rs");
#[path = "common/snapshot.rs"]
mod snapshot;
use snapshot::SnapshotCommand;

fn states() -> Vec<(bool, String)> {
    std::fs::read_to_string(Path::new(&ROOT).join("tests/i18n-states.txt"))
        .expect("tests/i18n-states.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.strip_prefix("safe ") {
            Some(s) => (true, s.to_string()),
            None => (false, l.to_string()),
        })
        .filter(|(_, state)| {
            std::env::var_os("POCKETUI_TEST_QUICK").is_none()
                || matches!(state.as_str(), "settings" | "settings:advanced:2" | "shelf:gb:split" | "sys:quick"
                    | "sys:power" | "tailscale" | "achievements" | "search:results:mario" | "notice:bios"
                    | "setup:wifi" | "menu:pocket-core" | "storage")
                || std::env::var("POCKETUI_TEST_STATES").is_ok_and(|extra| extra.lines().any(|s| s == state))
        })
        .collect()
}

/// scripts/wayland-stub.py, while it runs.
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
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn fake_library(dir: &Path) {
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success(), "curator-fake-library.py failed");
}

/// Renders every job `(name, size, lang, safe, state)` (at `picture`, "WxH", when given) and returns the lines of the
/// text record, `state (size, lang): line`, of those whose letter (the first character: O, T, V, E) is in `only` (all of
/// them when empty), plus the `X` lines of the i18n record (a string drawn past the right edge) when `only` has an X,
/// plus a line for each state that didn't render.
fn render_all(tmp: &Path, bin: &Path, stub: Option<&Stub>, jobs: Vec<(String, &'static str, &'static str, bool, String)>, picture: Option<&str>, only: &str) -> Vec<String> {
    render_all_in(tmp, bin, stub, jobs, picture, only, &[], false)
}

/// `render_all` with more of the environment set for every snapshot (`POCKETUI_RETRO=cocoa`: Settings → Look → Style →
/// Retro in that palette).
fn render_all_in(tmp: &Path, bin: &Path, stub: Option<&Stub>, jobs: Vec<(String, &'static str, &'static str, bool, String)>, picture: Option<&str>, only: &str, env: &[(&str, &str)], reuse: bool) -> Vec<String> {
    let (tmp, bin, stub) = (tmp.to_path_buf(), bin.to_path_buf(), stub.map(|s| s.path.clone()));
    let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let picture = picture.map(str::to_string);
    let only = only.to_string();
    let work = Arc::new(Mutex::new(jobs));
    let found = Arc::new(Mutex::new(Vec::new()));
    let threads: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get().min(8)))
        .map(|_| {
            let (work, found, tmp, bin, stub, picture, only, env) = (work.clone(), found.clone(), tmp.clone(), bin.clone(), stub.clone(), picture.clone(), only.clone(), env.clone());
            std::thread::spawn(move || loop {
                let Some((name, size, lang, safe, state)) = work.lock().unwrap().pop() else { break };
                // Its own copy of the data folder: some states write into it, and they run side by side.
                let data = tmp.join(format!("data-{name}"));
                copy_dir(&tmp.join("data"), &data);
                let (png, boxes, misses) = (tmp.join(format!("{name}.png")), tmp.join(format!("{name}.box")), tmp.join(format!("{name}.tsv")));
                let mut cmd = Command::new(&bin);
                if safe {
                    cmd.arg("--safe");
                }
                if let Some(path) = &stub {
                    cmd.env("WAYLAND_DISPLAY", path);
                }
                if let Some(p) = &picture {
                    cmd.env("POCKETUI_SNAPSHOT_SIZE", p);
                }
                cmd.envs(env.iter().map(|(k, v)| (k, v)));
                cmd
                    .args(["--snapshot", &state, png.to_str().unwrap()])
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                    .env("POCKETUI_LANG", lang)
                    .env("POCKETUI_TEXT_SIZE", size)
                    .env("POCKETUI_TEXT_BOXES", &boxes)
                    .env("POCKETUI_I18N_MISSES", &misses)
                    .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
                    .env("POCKETUI_DATA", &data);
                let out = if reuse { cmd.snapshot_output() } else { cmd.output() }.expect("run pocket-ui");
                let mut found = found.lock().unwrap();
                let before = found.len();
                if !out.status.success() || !png.exists() {
                    found.push(format!("{state} ({size}, {lang}) didn't render: {}", String::from_utf8_lossy(&out.stderr)));
                    let _ = std::fs::remove_dir_all(&data);
                    let _ = std::fs::remove_file(&png);
                    continue;
                }
                match std::fs::read_to_string(&boxes) {
                    Ok(text) => found.extend(text.lines().filter(|l| !l.is_empty() && (only.is_empty() || l.chars().next().is_some_and(|c| only.contains(c)))).map(|l| format!("{state} ({size}, {lang}): {}", l.replace('\t', " | ")))),
                    Err(_) => found.push(format!("{state} ({size}, {lang}): no record of the painted text (does its snapshot end in write_png?)")),
                }
                if only.contains('X') {
                    if let Ok(text) = std::fs::read_to_string(&misses) {
                        found.extend(text.lines().filter(|l| l.starts_with("X\t")).map(|l| format!("{state} ({size}, {lang}): {}", l.replace('\t', " | "))));
                    }
                }
                let _ = std::fs::remove_dir_all(&data);
                // What was read is not kept: a matrix paints hundreds of pictures (the language tests: 8 runs x 2 languages x every
                // state, up to 1440x1440), and they sat in the temp folder until the test ended, four such tests side by side. 19.11.:
                // the nightly run's /tmp (a tmpfs with a per-user quota) ran full, "write png: Disk quota exceeded". Only the picture of
                // a state with a finding stays, for the red run to keep (scripts/run-tmp.sh).
                let _ = std::fs::remove_file(&boxes);
                let _ = std::fs::remove_file(&misses);
                if found.len() == before {
                    let _ = std::fs::remove_file(&png);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let found = found.lock().unwrap().clone();
    found
}

#[test]
fn in_normal_and_large_text_no_string_runs_into_another_or_off_its_room() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    fake_library(&tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(&tmp);
    let risk: std::collections::HashSet<_> = include_str!("layout-risk-states.txt")
        .lines().map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('#')).collect();
    let all = states();
    if std::env::var_os("POCKETUI_TEST_QUICK").is_none() {
        for state in &risk {
            assert!(all.iter().any(|(_, s)| s == state), "unknown layout risk state: {state}");
        }
    }
    let mut jobs = Vec::new();
    for size in ["normal", "large"] {
        for lang in ["en", "de"] {
            for (i, (safe, state)) in states().into_iter().enumerate() {
                // Every state at the largest size/longest language; the risky layouts also at the other corners.
                if (size == "large" && lang == "de") || risk.contains(state.as_str())
                    || std::env::var_os("POCKETUI_TEST_QUICK").is_some()
                {
                    jobs.push((format!("{size}-{lang}-{i}"), size, lang, safe, state));
                }
            }
        }
    }
    let mut found = render_all(&tmp, &bin, stub.as_ref(), jobs, None, "");
    drop(stub);
    found.sort();
    assert!(
        found.is_empty(),
        "{} problems with Settings → Text size → Normal and Large (O: runs into another string or a hint bar, T: touches the string beside it, E: cut by the side edge, V: cut by the top or bottom edge):\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Settings → Look → Style → Retro paints every page in Pixelify Sans, wider than Barlow: every state in Large text and
/// German, at the Mini V2's size and at 640x480 (the H700 handhelds), with nothing that runs into another string, a hint
/// bar or an edge. Cocoa and Pea share their sizes, so one palette stands for both.
#[test]
fn retro_in_large_german_text_no_string_runs_into_another_or_off_its_room() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    fake_library(&tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(&tmp);
    let mut found = Vec::new();
    // In both of Retro's letters (0.3.2): Departure Mono, the default, and Pixelify Sans.
    for letters in RETRO_LETTERS {
        for picture in [None, Some("640x480")] {
            let jobs = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("retro-{letters}-{}-{i}", picture.unwrap_or("native")), "large", "de", safe, state)).collect();
            let env = [("POCKETUI_RETRO", "cocoa"), ("POCKETUI_RETRO_LETTERS", letters)];
            found.extend(render_all_in(&tmp, &bin, stub.as_ref(), jobs, picture, "", &env, false).into_iter().map(|f| format!("{letters} {}: {f}", picture.unwrap_or("1240x1080"))));
        }
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems with Retro in Large German text (O overlap, T touch, E side edge, V top/bottom edge):\n{}", found.len(), found.join("\n"));
}

/// "How do you like to play?" in Retro, Large text and Spanish on a 1024x768 screen (the Brick, 2026-11-07): the heading
/// "¿Cómo te gusta jugar?" and the line under it touched. Every language, normal and Large, at 1024x768 and 640x480.
#[test]
fn retro_play_question_keeps_its_heading_off_the_line_under_it() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    fake_library(&tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(&tmp);
    let mut found = Vec::new();
    for picture in ["1024x768", "640x480"] {
        let mut jobs = Vec::new();
        for (i, size) in ["normal", "large"].into_iter().enumerate() {
            for lang in ["en", "de", "es", "pt", "fr", "it"] {
                jobs.push((format!("retro-play-{picture}-{lang}-{i}"), size, lang, false, "setup:play".to_string()));
            }
        }
        found.extend(render_all_in(&tmp, &bin, stub.as_ref(), jobs, Some(picture), "", &[("POCKETUI_RETRO", "cocoa")], false).into_iter().map(|f| format!("{picture}: {f}")));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems on the play question in Retro (O overlap, T touch, E side edge, V top/bottom edge):\n{}", found.len(), found.join("\n"));
}

/// The pause menu, its Save/Load slots, Options, quick settings and pocket-core's notes over a game in Retro, as
/// the Retro clip showed them (06.11.2026): "Save & quit" in German ran through the rows' window on 640x480,
/// Load's "Where I quit" ran under the preview window, the game's name was cut short by the battery line. Every one in
/// Large text, German and Spanish, at 1240x1080, 640x480 and 1024x768, behind a long real name (Donkey Kong Country 3's):
/// nothing may run into another string, a hint bar, a window's frame (the pause menu records its windows' lines,
/// `retro::frame_lines_are_no_text`) or an edge.
#[test]
fn retro_pause_menu_in_large_german_and_spanish_text_stays_inside_its_windows() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    fake_library(&tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(&tmp);
    let states = [
        "menu:pocket-core", "menu:pocket-core:2", "menu:pocket-core:3", "menu:pocket-core:5", "menu:pocket-core:0:battery=all",
        "menu:pocket-core:0:disc=1/3", "menu:pocket-core:5:save=full", "menu:retroarch", "menu:ps2", "menu:scummvm:3",
        "slot-save", "slot-load", "slot-auto", "slot-prev", "slot-undo", "slot-earlier", "slot-load:snes:card", "slot-save:psx",
        "options", "game-quick", "game-twin-note", "game-save-warning", "achievements-menu", "players-menu:full",
    ];
    let mut found = Vec::new();
    // In both of Retro's letters (0.3.2).
    for letters in RETRO_LETTERS {
        let game = [("POCKETUI_RETRO", "cocoa"), ("POCKETUI_RETRO_LETTERS", letters), ("POCKETUI_SNAPSHOT_GAME", "snes|Donkey Kong Country 3: Dixie Kong's Double Trouble!|dkc3.sfc")];
        for picture in [None, Some("640x480"), Some("1024x768")] {
            let mut jobs = Vec::new();
            for lang in ["de", "es", "pt", "fr", "it"] {
                for (i, state) in states.iter().enumerate() {
                    jobs.push((format!("retro-pause-{letters}-{}-{lang}-{i}", picture.unwrap_or("native")), "large", lang, false, state.to_string()));
                }
            }
            found.extend(render_all_in(&tmp, &bin, stub.as_ref(), jobs, picture, "", &game, false).into_iter().map(|f| format!("{letters} {}: {f}", picture.unwrap_or("1240x1080"))));
        }
    }
    // And what was cut short there shows whole now: the longest names and Load's "Where I quit", and the game's name
    // beside the battery line.
    let whole = [
        ("640x480", "de", "menu:pocket-core", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Sichern & Ende"),
        ("1024x768", "es", "slot-earlier", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Guardar y salir"),
        ("640x480", "de", "slot-auto", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Wo ich aufhörte"),
        ("640x480", "es", "slot-auto", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Donde lo dejé"),
        ("640x480", "de", "slot-prev", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Das Mal davor"),
        ("1240x1080", "en", "slot-auto", "Donkey Kong Country 3: Dixie Kong's Double Trouble!", "Where I quit"),
        ("1240x1080", "en", "menu:pocket-core:0:battery=all", "Donkey Kong Country 3", "Donkey Kong Country 3"),
    ];
    for (i, (letters, (picture, lang, state, game, want))) in RETRO_LETTERS.into_iter().flat_map(|l| whole.into_iter().map(move |w| (l, w))).enumerate() {
        let (data, seen) = (tmp.join(format!("data-whole-{i}")), tmp.join(format!("whole-{i}.txt")));
        copy_dir(&tmp.join("data"), &data);
        let mut cmd = Command::new(&bin);
        if let Some(stub) = &stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        if picture != "1240x1080" {
            cmd.env("POCKETUI_SNAPSHOT_SIZE", picture);
        }
        let out = cmd
            .args(["--snapshot", state, tmp.join(format!("whole-{i}.png")).to_str().unwrap()])
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW).envs([("POCKETUI_MOCK", "1"), ("POCKETUI_LANG", lang), ("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_RETRO", "cocoa"), ("POCKETUI_RETRO_LETTERS", letters)])
            .env("POCKETUI_SNAPSHOT_GAME", format!("snes|{game}|game.sfc"))
            .env("POCKETUI_VISIBLE_TEXT", &seen)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .output()
            .expect("run pocket-ui");
        let seen = std::fs::read_to_string(&seen).unwrap_or_default();
        if !out.status.success() || !seen.lines().any(|l| l.trim() == want) {
            found.push(format!("{letters} {state} ({picture}, {lang}): \"{want}\" not whole on the picture, which shows:\n{seen}"));
        }
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems in Retro's pause menu (O overlap or a frame's line, T touch, E side edge, V top/bottom edge, or a name cut short):\n{}", found.len(), found.join("\n"));
}

/// Help & tools → Test buttons in Retro, as the Mini V2 showed it (06.11.2026): before the first press the second hint,
/// "…what it does in menus and in games.", ran past the last-press panel's frame and off the screen ("s." was gone), in
/// Medium English; Barlow's narrower letters just fitted. Every case of the page in Large text, English, German and
/// Spanish at 1240x1080, 640x480 and 1024x768, plus the Mini V2's own Medium English: nothing may run into another string,
/// the hint bar, the panel's frame (`retro::frame_lines_are_no_text`) or an edge, and the hint's last words show whole.
#[test]
fn retro_test_buttons_page_keeps_its_hints_inside_the_panel() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    fake_library(&tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(&tmp);
    let states = ["test-buttons:idle", "test-buttons", "test-buttons:bt", "test-buttons:two", "test-buttons:remap", "test-buttons:hold", "test-buttons:unknown", "test-buttons:empty"];
    let retro = [("POCKETUI_RETRO", "cocoa")];
    let mut found = Vec::new();
    for picture in [None, Some("640x480"), Some("1024x768")] {
        let mut jobs = Vec::new();
        for lang in ["en", "de", "es", "pt", "fr", "it"] {
            for (i, state) in states.iter().enumerate() {
                jobs.push((format!("retro-tb-{}-{lang}-{i}", picture.unwrap_or("native")), "large", lang, false, state.to_string()));
            }
        }
        if picture.is_none() {
            jobs.push(("retro-tb-native-en-normal".to_string(), "normal", "en", false, "test-buttons:idle".to_string()));
        }
        found.extend(render_all_in(&tmp, &bin, stub.as_ref(), jobs, picture, "", &retro, false).into_iter().map(|f| format!("{}: {f}", picture.unwrap_or("1240x1080"))));
    }
    // The hint whole: its last line ends with the sentence's last word.
    for (i, (picture, lang, size, end)) in [("1240x1080", "en", "normal", "in games."), ("640x480", "de", "large", "bewirkt."), ("1024x768", "es", "large", "juegos.")].into_iter().enumerate() {
        let (data, seen) = (tmp.join(format!("data-tb-whole-{i}")), tmp.join(format!("tb-whole-{i}.txt")));
        copy_dir(&tmp.join("data"), &data);
        let mut cmd = Command::new(&bin);
        if let Some(stub) = &stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        if picture != "1240x1080" {
            cmd.env("POCKETUI_SNAPSHOT_SIZE", picture);
        }
        let out = cmd
            .args(["--snapshot", "test-buttons:idle", tmp.join(format!("tb-whole-{i}.png")).to_str().unwrap()])
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW).envs([("POCKETUI_MOCK", "1"), ("POCKETUI_LANG", lang), ("POCKETUI_TEXT_SIZE", size), ("POCKETUI_RETRO", "cocoa")])
            .env("POCKETUI_VISIBLE_TEXT", &seen)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .output()
            .expect("run pocket-ui");
        let seen = std::fs::read_to_string(&seen).unwrap_or_default();
        if !out.status.success() || !seen.lines().any(|l| l.trim().ends_with(end)) {
            found.push(format!("test-buttons:idle ({picture}, {lang}, {size}): no line ends with \"{end}\"; the picture shows:\n{seen}"));
        }
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems on Retro's Test buttons page (O overlap or the panel's frame, T touch, E side edge, V top/bottom edge, or a hint cut short):\n{}", found.len(), found.join("\n"));
}

/// A text-fit matrix paints hundreds of pictures; what it has read it removes again. 19.11.2026: the nightly run's four language
/// matrices (8 runs x 2 languages x every state, up to 1440x1440 each) kept every picture until the test ended and filled the
/// per-user quota of the build machine's /tmp ("write png: Disk quota exceeded", French/Italian/Portuguese). Only a state with a finding
/// keeps its picture, for the red run to keep (scripts/run-tmp.sh).
#[test]
fn a_matrix_leaves_no_picture_of_a_state_without_a_finding_in_the_temp_folder() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let jobs: Vec<_> = states().into_iter().take(6).enumerate().map(|(i, (safe, state))| (format!("left-{i}"), "normal", "en", safe, state)).collect();
    let n = jobs.len();
    // "V" with nothing to find at 1024x768 in Normal text: no line, so no picture may stay.
    let found = render_all(tmp.path(), &bin, stub.as_ref(), jobs, Some("1024x768"), "V");
    drop(stub);
    assert!(found.iter().all(|f| !f.contains("didn't render")), "{n} snapshots must render:\n{}", found.join("\n"));
    let left: Vec<String> = std::fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| f.starts_with("left-")).collect();
    // Pictures stay only for the states that had a finding.
    assert!(left.iter().all(|f| f.ends_with(".png")) && left.len() <= found.len(), "left behind after {n} jobs ({} findings): {left:?}", found.len());
}

/// 1024x768 is the shortest screen with a big type: in Large text no heading, line or choice may be
/// cut by the picture's top or bottom edge (`V`: Leave's four choices, the status picker's heading, a keyboard's note
/// were off the picture). The other findings of that size are the size sweep's (scripts/size-sweep.sh).
#[test]
fn at_1024x768_in_large_text_nothing_is_cut_by_the_top_or_bottom_of_the_picture() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let jobs: Vec<_> = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("brick-{i}"), "large", "en", safe, state)).collect();
    let mut found = render_all(tmp.path(), &bin, stub.as_ref(), jobs, Some("1024x768"), "V");
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} strings cut by the top or bottom of a 1024x768 picture in Large text:\n{}", found.len(), found.join("\n"));
}

/// The Brick's default: 1024x768 in Normal text. Every state of tests/i18n-states.txt (English) must show no string that
/// runs into another or into a hint bar (`O`), is cut by the top or bottom of the picture (`V`), is cut by the side edge of
/// what it is painted into (`E`) or is drawn past the right edge of the picture (`X`). A cut with "…" (`C`) is the
/// size sweep's to read (scripts/size-sweep.sh): spines and file names are cut on purpose.
#[test]
fn at_1024x768_in_normal_text_nothing_overlaps_or_runs_off_the_picture() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let jobs: Vec<_> = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("brick-normal-{i}"), "normal", "en", safe, state)).collect();
    let mut found = render_all(tmp.path(), &bin, stub.as_ref(), jobs, Some("1024x768"), "OVEX");
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems at 1024x768 in Normal text (O: runs into another string or a hint bar, V: cut by the top or bottom edge, E: cut by the side edge, X: past the right edge):\n{}", found.len(), found.join("\n"));
}

/// The Anbernic RG CubeXX's square 720x720 panel shows a 1440x1440 page scaled 2:1 (docs/H700-SCALED-LAYOUT.md); the
/// snapshot paints that page itself (`POCKETUI_SNAPSHOT_NATIVE`). Every state of tests/i18n-states.txt (English, Normal)
/// must show no string that runs into another or into a hint bar (`O`), is cut by the top or bottom (`V`) or the side
/// edge (`E`), or is drawn past the right edge (`X`). The square found: the screenshots page's "This is now the game's
/// picture on the shelf" over the list's last row.
#[test]
fn on_the_cubexx_square_nothing_overlaps_or_runs_off_the_picture() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let jobs: Vec<_> = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("cubexx-{i}"), "normal", "en", safe, state)).collect();
    let env = [("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
    let mut found = render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some("1440x1440"), "OVEX", &env, false);
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems on the CubeXX's 1440x1440 page (O: runs into another string or a hint bar, V: cut by the top or bottom edge, E: cut by the side edge, X: past the right edge):\n{}", found.len(), found.join("\n"));
}

/// Type at the Brick's millimetres (`type_scale::density_for`, 05.12.2026) is larger on the dense screens than the design:
/// on the CubeXX's square Body 28 is 40 px in Normal and 45 in Large. Two painters stepped their lines by fixed pixels and
/// ran them into each other there in Large: the empty shelf's "Grab a few free games" over "Or add your own", the Easy
/// look's "1 player or more" over the game's description. The pages with stepped lines under the game's name, on the
/// square (1440x1440 painted for its 720x720) and the RG35XX Plus (1280x960 for its 640x480), Normal and Large: nothing
/// runs into another string, the hints or an edge.
#[test]
fn on_the_dense_screens_type_at_the_bricks_millimetres_keeps_its_lines_apart() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let states = ["starter-home", "starter-home:wifi-off", "shelf:gba:easy", "shelf:gba:shelf", "shelf:gba:split", "setup:first", "setup:first-games", "settings"];
    let mut found = Vec::new();
    for (picture, device) in [("1440x1440", "rgcubexx"), ("1280x960", "rg35xx-plus")] {
        let jobs: Vec<_> = ["normal", "large"]
            .into_iter()
            .flat_map(|size| states.iter().enumerate().map(move |(i, s)| (format!("{device}-{size}-{i}"), size, "en", false, s.to_string())))
            .collect();
        let env = [("POCKETUI_DEVICE", device), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
        found.extend(render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), "OVEX", &env, false).into_iter().map(|f| format!("{device} {f}")));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems at the Brick's millimetres (O: runs into another string or a hint bar, V: cut by the top or bottom edge, E: cut by the side edge, X: past the right edge):\n{}", found.len(), found.join("\n"));
}

/// Settings → RomM with its Download BIOS files row on the 640x480 handhelds (the RG35XX Plus paints 1280x960, and a
/// plain 640x480 picture) and a 1280x720 page, Normal and Large text, English and German: the longest list (Delete art
/// offered too), a row whose line under the list takes two lines, the run with its progress, each result and the "Pair
/// again" state. No string runs into another or the hints, or off the page: with seven or eight rows in Large on 720
/// lines the status panel ran into the footer's second line.
/// Settings → Bluetooth with a paired speaker: its Low latency row (On, and Off with the codec notice) fits in Normal and
/// Large text at 640x480, 1024x768, the Mini V2 and 1280x720, in the Latin-script languages.
#[test]
fn bluetooth_low_latency_row_and_its_notice_fit_normal_and_large() {
    check_settings_setup_textfit(&["bluetooth:audio", "bluetooth:audio-off"]);
}

#[test]
fn romm_page_with_every_row_fits_small_and_short_pages() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let states = ["romm:free", "romm:paired", "romm:bios", "romm:biosbusy", "romm:biosdone", "romm:biosall", "romm:biosnone", "romm:biosread"];
    let mut found = Vec::new();
    for (picture, device) in [("1280x960", Some("rg35xx-plus")), ("640x480", None), ("1280x720", None)] {
        let mut jobs = Vec::new();
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                for (i, s) in states.iter().enumerate() {
                    jobs.push((format!("bios-{picture}-{size}-{lang}-{i}"), size, lang, false, s.to_string()));
                }
            }
        }
        let env: Vec<(&str, &str)> = device.map(|d| vec![("POCKETUI_DEVICE", d), ("POCKETUI_SNAPSHOT_NATIVE", "1")]).unwrap_or_default();
        found.extend(render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), "OVEX", &env, false).into_iter().map(|f| format!("{picture} {f}")));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems on Settings → RomM at 640x480 and 1280x720 (O: runs into another string or a hint bar, V: cut by the top or bottom edge, E: cut by the side edge, X: past the right edge):\n{}", found.len(), found.join("\n"));
}

/// The panels that say "Status" over the page's state (Tailscale, RetroAchievements, RomM, Sync) on the 720x720 square's page
/// (the RG Rotate and the CubeXX: 1440x1440, `type_scale::SQUARE_PAGE`): the state stood a fixed step under the label,
/// so where the type grows the label's hanzi, hangul and Vietnamese marks below the line ran into the state ("状态" into
/// "关", "상태" into "꺼짐", "Trạng thái" into "Tắt" and "Chưa đăng nhập"; 02.12.2026, the release matrices only, which
/// the merge gate leaves out). In the languages with the tallest letters, Normal and Large: no overlap on these pages.
#[test]
fn status_panels_on_the_square_keep_the_state_clear_of_its_label_in_tall_letters() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let pages = ["tailscale", "tailscale:off", "tailscale:loggedout", "tailscale:connected", "tailscale:error", "tailscale:offline",
        "achievements", "achievements:in", "achievements:offline", "achievements:error", "romm", "romm:paired", "romm:error", "romm:busy", "romm:savesread", "romm:justpaired", "romm:big", "romm:free", "sync:off", "sync:busy"];
    let mut jobs = Vec::new();
    for lang in ["zh", "ko", "vi", "ja", "en"] {
        for size in ["normal", "large"] {
            for (i, state) in pages.iter().enumerate() {
                jobs.push((format!("status-{lang}-{size}-{i}"), size, lang, false, state.to_string()));
            }
        }
    }
    let env = [("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
    let mut found = render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some("1440x1440"), "O", &env, false);
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} strings run into another on the square's Status panels:\n{}", found.len(), found.join("\n"));
}

/// The on-screen keyboard's line under the keys on the 720x720 square's page (the RG Rotate's and the CubeXX's keys are
/// taller, `type_scale::keyboard_key`, and end at 865): PC streaming's address put its line at a fixed 800, on the
/// bottom row's "?123", "Delete", "Space" and "Shift" in every language (02.12.2026; the CubeXX test above found it,
/// the gate runs it only as a sample). Every page that types on the keyboard, in the long and the tall languages, Normal
/// and Large: no string runs into a key or off the picture.
#[test]
fn keyboard_lines_on_the_square_stay_under_the_keys() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let pages = ["pc-streaming:address", "tailscale:key", "tailscale:name", "achievements:user", "achievements:password", "romm:typing",
        "romm:code", "pockets:code", "search:typing:mario", "setup:wifi-portal-signin=hotel:ua", "setup:wifi-portal-signin=voucher:ddaaa"];
    let mut jobs = Vec::new();
    for lang in ["en", "de", "es", "zh", "ko", "vi", "ja"] {
        for size in ["normal", "large"] {
            for (i, state) in pages.iter().enumerate() {
                jobs.push((format!("keys-{lang}-{size}-{i}"), size, lang, false, state.to_string()));
            }
        }
    }
    let env = [("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
    // Also cut by the top or bottom of the picture (V) or a side edge (E): pushed under the keys, the line must still show.
    let mut found = render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some("1440x1440"), "OVE", &env, false);
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} strings run into another or off the picture on the square's keyboard pages (O overlap, V top/bottom, E side):\n{}", found.len(), found.join("\n"));
}

/// Lines a page steps a fixed design distance apart (a wrapped note, a heading over its first line) where the type grows
/// past the design: on the 720x720 square's page (RG Rotate, CubeXX: 1440x1440) at Large text, hanzi, hangul, kana and
/// Vietnamese marks of one line ran into the next (the Updates notes, the ports steps, Add games' details, the What's new
/// cards, the starter pack's line, Sync's conflicts), and the Vietnamese pause line at 1240x1080 (02.12.2026, the
/// release matrices only). `Text::line_step` / `Text::lower_under`: in the tall and the long languages, Normal and
/// Large, no line runs into another or off the picture.
#[test]
fn stepped_lines_keep_apart_where_the_type_grows_past_the_design() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let pages = ["updates:card-none", "updates:card-none-offline", "updates:card-refused", "updates:card-older", "updates:no-wifi", "updates:note", "updates:refused",
        "ports-empty:a", "setup:ports-card-empty", "setup:games", "setup:card=lens", "setup:card=pixel_path", "starter", "starter:1", "conflicts:none",
        "big-pause:forgets"];
    let mut found = Vec::new();
    for (picture, env) in [("1440x1440", &[("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")][..]), ("1240x1080", &[][..])] {
        let mut jobs = Vec::new();
        for lang in ["zh", "ja", "ko", "vi", "en", "de"] {
            for size in ["normal", "large"] {
                for (i, state) in pages.iter().enumerate() {
                    jobs.push((format!("stepped-{picture}-{lang}-{size}-{i}"), size, lang, false, state.to_string()));
                }
            }
        }
        found.extend(render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), "O", env, false).into_iter().map(|f| format!("{picture}: {f}")));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} lines run into another:\n{}", found.len(), found.join("\n"));
}

/// The power menu's Sleep line ("… Uses a few percent of the battery an hour.") ended in "…" in Large text: the panel
/// was 960 wide whatever the screen. Where the screen has the room (the 1280-wide pages, the CubeXX's 1440 square) the
/// panel grows to the longest line, so each choice's line shows whole, in Barlow and Retro.
#[test]
fn power_menu_lines_show_whole_in_large_text_where_the_screen_has_room() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path();
    fake_library(tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp);
    let mut found = Vec::new();
    let cases = [
        ("sys:power", "Power button wakes it. Uses a few % battery per hour."),
        ("sys:power-game", "Saves your game and sleeps. Power button wakes it (~a few % battery/hr)."),
    ];
    for (i, ((picture, device), (retro, font), (state, want))) in [("1280x960", ""), ("1440x1440", "rgcubexx")].into_iter()
        .flat_map(|p| [("off", "barlow"), ("cocoa", "retro")].into_iter().map(move |l| (p, l)))
        .flat_map(|(p, l)| cases.into_iter().map(move |c| (p, l, c)))
        .enumerate()
    {
        let (data, seen) = (tmp.join(format!("data-power-{i}")), tmp.join(format!("power-{i}.txt")));
        copy_dir(&tmp.join("data"), &data);
        let mut cmd = Command::new(&bin);
        if let Some(stub) = &stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        if !device.is_empty() {
            cmd.envs([("POCKETUI_DEVICE", device), ("POCKETUI_SNAPSHOT_NATIVE", "1")]);
        }
        let out = cmd
            .args(["--snapshot", state, tmp.join(format!("power-{i}.png")).to_str().unwrap()])
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .envs([("POCKETUI_MOCK", "1"), ("POCKETUI_LANG", "en"), ("POCKETUI_TEXT_SIZE", "large"), ("POCKETUI_RETRO", retro), ("POCKETUI_FONT", font)])
            .env("POCKETUI_SNAPSHOT_SIZE", picture)
            .env("POCKETUI_VISIBLE_TEXT", &seen)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .output()
            .expect("run pocket-ui");
        let seen = std::fs::read_to_string(&seen).unwrap_or_default();
        if !out.status.success() || !seen.lines().any(|l| l.trim() == want) {
            found.push(format!("{state} {picture} {font}: \"{want}\" not whole; the picture shows:\n{seen}"));
        }
    }
    drop(stub);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Native 1024x768 outputs do not use the H700's larger logical canvas. A two-line save note must still clear the keys.
#[test]
fn save_preview_notes_stay_above_the_hints_on_native_and_small_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    // Quiet fake data only; no backend or quantum changes are needed for a layout regression.
    std::fs::write(tmp.path().join("data/sounds.json"), r#"{"on":false,"volume":0}"#).unwrap();
    for dimensions in ["1024x768", "640x480"] {
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                for state in ["slot-save:psx", "slot-load:snes", "slot-auto", "slot-undo", "slot-restart"] {
                    let boxes = tmp.path().join("preview.box");
                    let png = tmp.path().join("preview.png");
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    cmd.args(["--snapshot", state, png.to_str().unwrap()])
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
                        .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                        .env("POCKETUI_DATA", tmp.path().join("data"))
                        .env("POCKETUI_SNAPSHOT_SIZE", dimensions).env("POCKETUI_TEXT_SIZE", size)
                        .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_BOXES", &boxes);
                    if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                    let out = cmd.output().unwrap();
                    assert!(out.status.success(), "{state} {dimensions} {size} {lang}: {}", String::from_utf8_lossy(&out.stderr));
                    let problems = std::fs::read_to_string(&boxes).unwrap();
                    assert!(problems.trim().is_empty(), "{state} {dimensions} {size} {lang}: {problems}");
                }
            }
        }
    }
}

/// Native 1024x768 is shorter than the pages' design (960 and more): the sweep of 2026-11-02 found these pages with a
/// string lying on the hints or on the text above it. In English, German and Spanish none of them may do so any more.
#[test]
fn pages_found_overlapping_at_1024x768_keep_their_lines_apart() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    std::fs::write(tmp.path().join("data/sounds.json"), r#"{"on":false,"volume":0}"#).unwrap();
    let states = [
        "setup:extras", "setup:extras:da", "setup:play", "setup:card=lens", "tailscale:connected", "web:off", "web:waiting",
        "achievements:offline", "sys:time-wrong-wifi", "search:none:qqqq", "curator:history", "curator:history:year",
        "battery:3:samples", "battery:3:sleep", "port-perf:own", "port-perf:busy", "pc-streaming:pin", "slot-undo",
    ];
    for lang in ["en", "de", "es", "pt", "fr", "it"] {
        for state in states {
            let boxes = tmp.path().join("pages.box");
            let png = tmp.path().join("pages.png");
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
            cmd.args(["--snapshot", state, png.to_str().unwrap()])
                .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
                .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                .env("POCKETUI_DATA", tmp.path().join("data"))
                .env("POCKETUI_SNAPSHOT_SIZE", "1024x768").env("POCKETUI_TEXT_SIZE", "normal")
                .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_BOXES", &boxes);
            if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
            let out = cmd.output().unwrap();
            assert!(out.status.success(), "{state} {lang}: {}", String::from_utf8_lossy(&out.stderr));
            let overlaps: Vec<String> = std::fs::read_to_string(&boxes).unwrap().lines().filter(|l| l.starts_with("O\t")).map(str::to_string).collect();
            assert!(overlaps.is_empty(), "{state} {lang}: {overlaps:?}");
        }
    }
}

/// Hiding a label keeps its key and the space between keys: the final START must remain inside the output.
#[test]
fn shelf_hint_keys_stay_on_screen_when_the_last_labels_are_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    std::fs::write(tmp.path().join("data/sounds.json"), r#"{"on":false,"volume":0}"#).unwrap();
    for dimensions in ["1024x768", "640x480"] {
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                for appearance in ["dark", "light"] {
                    let settings_file = tmp.path().join("data/settings.json");
                    let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&settings_file).unwrap()).unwrap();
                    settings["appearance"] = appearance.into();
                    std::fs::write(settings_file, serde_json::to_vec(&settings).unwrap()).unwrap();
                    let boxes = tmp.path().join("hints.box");
                    let png = tmp.path().join("hints.png");
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    cmd.args(["--snapshot", "shelf:snes:shelf:games:0", png.to_str().unwrap()])
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
                        .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                        .env("POCKETUI_DATA", tmp.path().join("data"))
                        .env("POCKETUI_SNAPSHOT_SIZE", dimensions).env("POCKETUI_TEXT_SIZE", size)
                        .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_BOXES", &boxes);
                    if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                    let out = cmd.output().unwrap();
                    assert!(out.status.success(), "{dimensions} {size} {lang} {appearance}: {}", String::from_utf8_lossy(&out.stderr));
                    let problems = std::fs::read_to_string(&boxes).unwrap();
                    assert!(problems.trim().is_empty(), "{dimensions} {size} {lang} {appearance}: {problems}");
                }
            }
        }
    }
}

/// Five built-in stickers plus the player's own: both ends of the scrolling sheet clear the hint bar.
#[test]
fn sticker_sheets_fit_short_outputs_and_scroll_to_the_last_choice() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    std::fs::write(tmp.path().join("data/sounds.json"), r#"{"on":false,"volume":0}"#).unwrap();
    for dimensions in ["1280x720", "1024x768", "640x480"] {
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                for keys in ["", "dddddddd"] {
                    let state = format!("curator:stickers:snes:chrono:{keys}");
                    let boxes = tmp.path().join("stickers.box");
                    let png = tmp.path().join("stickers.png");
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    cmd.args(["--snapshot", &state, png.to_str().unwrap()])
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
                        .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                        .env("POCKETUI_DATA", tmp.path().join("data"))
                        .env("POCKETUI_SNAPSHOT_SIZE", dimensions).env("POCKETUI_TEXT_SIZE", size)
                        .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_BOXES", &boxes);
                    if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                    let out = cmd.output().unwrap();
                    assert!(out.status.success(), "{state} {dimensions} {size} {lang}: {}", String::from_utf8_lossy(&out.stderr));
                    let problems = std::fs::read_to_string(&boxes).unwrap();
                    assert!(problems.trim().is_empty(), "{state} {dimensions} {size} {lang}: {problems}");
                }
            }
        }
    }
}

/// The choice in settings.json is what a start uses (no override here), and the Settings row says it.
#[test]
fn the_text_size_in_settings_json_is_used_and_shown_on_its_row() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let shot = |settings: &str, name: &str| -> String {
        let data = tmp.join(name);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.json"), settings).unwrap();
        let record = tmp.join(format!("{name}.tsv"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        // Look's fifth row, Text size, selected: its value shows as "Groß" or "Normal" between its ‹ ›.
        cmd.args(["--snapshot", "settings:1:4", tmp.join(format!("{name}.png")).to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "de")
            .env_remove("POCKETUI_TEXT_SIZE")
            .env("POCKETUI_I18N_MISSES", &record)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("none.cfg"))
            .env("POCKETUI_DATA", &data);
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd.output().expect("run pocket-ui");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(record).unwrap_or_default()
    };
    // The row's value is painted as its words ("Groß"); the ‹ › around it and the page's angle are drawn, not letters.
    let shows = |record: &str, word: &str| record.lines().any(|l| l == format!("O\t{word}"));
    let large = shot(r#"{"onboarded": true, "text_size": "large"}"#, "large");
    assert!(large.contains("O\tSchriftgröße") && shows(&large, "Groß"), "Large chosen:\n{large}");
    // Medium, the step removed 05.12.2026: a saved "medium" is Large.
    let medium = shot(r#"{"onboarded": true, "text_size": "medium"}"#, "medium");
    assert!(medium.contains("O\tSchriftgröße") && shows(&medium, "Groß") && !shows(&medium, "Mittel"), "Medium saved before:\n{medium}");
    let normal = shot(r#"{"onboarded": true}"#, "normal");
    assert!(normal.contains("O\tSchriftgröße") && !shows(&normal, "Groß"), "nothing chosen: Normal\n{normal}");
    drop(stub);
}

/// New-user test 2026-10-30: in German with Large text only three of the Settings categories fit and nothing said
/// there were more. Since START opens Connections' rows at once (SETTINGS-IA package 2) its seven rows fit at every
/// text size under the symbols at the top: no scroll bar at Large or Normal (`kit::scrollbar` would draw one the
/// moment they did not).
#[test]
fn what_start_opens_fits_without_a_scroll_bar() {
    let _tmp_guard = tempfile::tempdir().unwrap();
    let tmp = _tmp_guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let edge_ink = |size: &str| -> usize {
        let data = tmp.join(format!("data-{size}"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded": true, "text_size": "{size}"}}"#)).unwrap();
        let png = tmp.join(format!("groups-{size}.png"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        cmd.args(["--snapshot", "settings", png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "de")
            .env_remove("POCKETUI_TEXT_SIZE")
            .env("POCKETUI_ES_SYSTEMS", tmp.join("none.cfg"))
            .env("POCKETUI_DATA", &data);
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd.output().expect("run pocket-ui");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let img = pocket_ui::image::load_png(&png).expect("snapshot written");
        // The 4 px track starts 12 px from the edge, below the status pill and above the hint bar.
        let (x0, rows) = (img.w as usize - 12, 120..(img.h as usize / 2));
        rows.map(|y| (x0..x0 + 4).filter(|&x| img.px[y * img.w as usize + x] & 0xffffff != 0).count()).sum()
    };
    assert_eq!(edge_ink("large"), 0, "Large text in German: Connections' seven rows fit, no bar");
    assert_eq!(edge_ink("normal"), 0, "Normal text: all seven fit, no bar");
    drop(stub);
}

/// Real game metadata, rather than short synthetic labels: the first frame must fit, including
/// the selected search result (Marquee) and the two-line game card header.
#[test]
fn long_game_titles_fit_at_rest_in_both_languages_and_large_text() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = wayland(tmp.path());
    let output = std::env::var_os("POCKETUI_TEXT_FIT_OUTPUT").map(PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir_all(dir).unwrap();
    }
    for look in ["dark", "light"] {
        let lib = tmp.path().join(look);
        let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), lib.to_str().unwrap(), look])
            .env("POCKETUI_TEXT_FIT", "1").stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success());
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                for dimensions in ["1240x1080", "1280x960"] {
                    for state in ["switcher", "search:results:pokemon", "search:results:super mario advance", "curator:card:gba:pokemon", "curator:card:gba:super mario", "curator:card:ps2:revenge"] {
                        let name = format!("{look}-{size}-{lang}-{dimensions}-{}", state.replace([':', ' '], "-"));
                        let png = output.as_deref().unwrap_or(tmp.path()).join(format!("{name}.png"));
                        let boxes = tmp.path().join("text.box");
                        let visible = tmp.path().join("visible.txt");
                        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                        cmd.args(["--snapshot", state, png.to_str().unwrap()])
                            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
                            .env("POCKETUI_TEXT_SIZE", size).env("POCKETUI_SNAPSHOT_SIZE", dimensions)
                            .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &visible)
                            .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
                            .env("POCKETUI_DATA", lib.join("data"));
                        if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                        let out = cmd.output().unwrap();
                        assert!(out.status.success() && png.exists(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
                        let painted = std::fs::read_to_string(&visible).expect("visible title record");
                        let expected = if state.contains("super mario") { "Super Mario" } else if state.contains("revenge") { "Burnout Revenge" } else { "Pokemon" };
                        assert!(painted.contains(expected), "{name} did not paint {expected}: {painted}");
                        let problems = std::fs::read_to_string(&boxes).expect("painted text record");
                        assert!(problems.trim().is_empty(), "{name}: {problems}");
                    }
                }
            }
        }
    }
}

/// A real Brick, 2026-11-06: on the first start's "Your games" the hint bar lay on top of the third row ("Box art"), at
/// 1024x768 with 28 games found. At the sizes of every handheld (1024x768 and 640x480 are painted from 768 and 960 lines) and
/// in Normal and Large text (Big text), in English, German and Spanish, with and without games and with the selection
/// on Box art (its line over the rows), every row is on the picture, whole, and no text runs into the hint bar.
#[test]
fn your_games_rows_stay_above_the_hint_bar_on_the_small_screens() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    std::fs::write(tmp.path().join("data/sounds.json"), r#"{"on":false,"volume":0}"#).unwrap();
    // A card with no games at all: the page says how to add some.
    let empty = tmp.path().join("empty-systems.cfg");
    std::fs::write(&empty, "<systemList>\n</systemList>\n").unwrap();
    let rows = [
        ("en", ["Next", "Add more…", "Box art"]),
        ("de", ["Weiter", "Mehr hinzufügen …", "Cover"]),
        ("es", ["Siguiente", "Añadir más…", "Portada"]),
    ];
    let empty_rows = [
        ("en", ["Add games…", "I'll add games later", "Box art"]),
        ("de", ["Spiele hinzufügen …", "Spiele füge ich später hinzu", "Cover"]),
        ("es", ["Añadir juegos…", "Añadiré juegos más tarde", "Portada"]),
    ];
    let mut found = Vec::new();
    for dimensions in ["1024x768", "640x480"] {
        for size in ["normal", "large"] {
            for (library, table) in [(true, &rows), (false, &empty_rows)] {
                for (lang, names) in table {
                    // The first row selected, then Box art (Down twice): the line over the rows comes and goes.
                    for keys in ["", "dd"] {
                        let seen = tmp.path().join("games.txt");
                        let boxes = tmp.path().join("games.box");
                        let png = tmp.path().join("games.png");
                        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                        cmd.args(["--snapshot", &format!("setup:first-games:{keys}"), png.to_str().unwrap()])
                            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
                            .env("POCKETUI_ES_SYSTEMS", if library { tmp.path().join("es_systems.cfg") } else { empty.clone() })
                            .env("POCKETUI_DATA", tmp.path().join("data"))
                            .env("POCKETUI_SNAPSHOT_SIZE", dimensions).env("POCKETUI_TEXT_SIZE", size)
                            .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &seen);
                        if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                        let out = cmd.output().unwrap();
                        let which = format!("{dimensions} {size} {lang} {} keys \"{keys}\"", if library { "with games" } else { "without games" });
                        assert!(out.status.success(), "{which}: {}", String::from_utf8_lossy(&out.stderr));
                        let visible = std::fs::read_to_string(&seen).unwrap_or_default();
                        for name in names {
                            if !visible.lines().any(|l| l.trim() == *name) {
                                found.push(format!("{which}: the row \"{name}\" is not on the picture, which shows:\n{visible}"));
                            }
                        }
                        let problems = std::fs::read_to_string(&boxes).unwrap_or_default();
                        found.extend(problems.lines().filter(|l| l.starts_with("O\t") || l.starts_with("V\t")).map(|l| format!("{which}: {}", l.replace('\t', " | "))));
                    }
                }
            }
        }
    }
    drop(stub);
    assert!(found.is_empty(), "{} problems on \"Your games\" (a row missing, text under the hint bar or cut by the picture's edge):\n{}", found.len(), found.join("\n"));
}

/// The looks every text-fit check below goes through: Barlow with Retro off and on, and Retro in the pixel font it ships
/// with (the widest one: about a fifth wider than Barlow).
// These two independent bug guards paint the same first-start cells. Share only
// their pictures; both keep all their assertions. Other matrices proved unique
// or assert write-back behavior, so they execute the renderer directly.
const FIRST_START_STATES: &[&str] = &["setup:first", "setup:first:device=rp5", "setup:first:device=mini",
    "setup:first:device=nova", "setup:first:device=rp6", "setup:first:device=odin2mini"];

/// Retro's letters (`POCKETUI_RETRO_LETTERS`, 0.3.2): Departure Mono, the default, and Pixelify Sans. The other Retro
/// runs paint the default; `POCKETUI_RETRO_LETTERS=pixelify cargo test --test text_size` runs the whole file in Pixelify.
const RETRO_LETTERS: [&str; 2] = ["departure", "pixelify"];
const BARLOW_LOOKS: [(&str, &str); 2] = [("off", "barlow"), ("cocoa", "barlow")];
const ALL_LOOKS: [(&str, &str); 3] = [("off", "barlow"), ("cocoa", "barlow"), ("cocoa", "retro")];

/// Reuse the text painter's edge/overlap checks for the 0.3.1 sweep's small fixes, at every requested corner.
fn check_settings_setup_textfit(states: &[&str]) {
    check_settings_setup_textfit_faults(states, "OVETX");
}

fn check_settings_setup_textfit_faults(states: &[&str], faults: &str) {
    check_textfit_in(states, faults, &BARLOW_LOOKS);
}

fn check_textfit_in(states: &[&str], faults: &str, looks: &[(&str, &str)]) {
    check_textfit_jobs(states, faults, looks, false);
}

/// `check_textfit_in`, with the states as safe mode (`--safe`) when `safe`.
fn check_textfit_jobs(states: &[&str], faults: &str, looks: &[(&str, &str)], safe: bool) {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
    let stub = wayland(tmp.path());
    let mut found = Vec::new();
    for (style, font) in looks {
        for picture in ["640x480", "1024x768", "1240x1080", "1280x720"] {
            let mut jobs = Vec::new();
            for size in ["normal", "large"] {
                for lang in ["en", "de", "es", "pt", "fr", "it"] {
                    for (i, state) in states.iter().enumerate() {
                        jobs.push((format!("textfit-031-{style}-{font}-{picture}-{size}-{lang}-{i}"), size, lang, safe, state.to_string()));
                    }
                }
            }
            found.extend(render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), faults,
                &[("POCKETUI_RETRO", style), ("POCKETUI_FONT", font)], states == FIRST_START_STATES)
                .into_iter().map(|f| format!("{style}/{font} {picture}: {f}")));
            // A heading made into an ellipsis is still a lost label, even though it no longer crosses the edge.
            for record in std::fs::read_dir(tmp.path()).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|e| e == "tsv") && e.file_name().to_string_lossy().starts_with(&format!("textfit-031-{style}-{font}-{picture}-"))) {
                let text = std::fs::read_to_string(record.path()).unwrap();
                for heading in ["Welcome to your Pocket", "Copy your game files", "Other ways online",
                    "Any game, by its name", "Type part of a game's name.", "Other games in Burnout, in your library"] {
                    if text.lines().any(|l| l == format!("C\t{heading}")) {
                        found.push(format!("{}: heading cut short: {heading}", record.file_name().to_string_lossy()));
                    }
                }
            }
        }
    }
    found.sort();
    assert!(found.is_empty(), "Text clipped on a settings/setup page:\n{}", found.join("\n"));
}

/// Retro/Large/Spanish cut the missing-lights sentence at the screen's right edge.
#[test]
fn textfit_031_missing_lights_note_stays_inside_the_page() {
    check_settings_setup_textfit(&["leds:off:0", "leds:colour:1", "leds:colour-game:2", "leds:battery:0"]);
}

/// The Spanish and German translations of "Copy your game files" ran off their page at Large.
#[test]
fn textfit_031_port_files_heading_stays_inside_the_page() {
    check_settings_setup_textfit(&["port-files:on:wargus.zip", "port-files:off:wargus.zip:6", "setup:ports-shared:rx"]);
}

/// PortMaster games from the card (no Wi-Fi, 23.11.2026): its three steps, the list with its reasons, the long
/// install line and an error stay inside the page in every language, at Large too.
#[test]
fn ports_from_the_card_stay_inside_the_page() {
    check_settings_setup_textfit(&["setup:ports-card-empty", "setup:ports-card-empty-games", "setup:ports-card-found:d", "setup:ports-card-installing", "setup:ports-card-failed"]);
}

/// The captive portal's "Other ways online" heading lost its end in Retro/Large/Spanish.
#[test]
fn textfit_031_other_ways_heading_stays_inside_the_page() {
    check_settings_setup_textfit(&["setup:wifi-portal-sheet:da", "setup:wifi-portal-sheet-nomac:da"]);
}

/// The Players page's Spanish instruction lost its last words at the right edge in Retro/Large.
#[test]
fn textfit_031_players_instruction_stays_inside_the_page() {
    check_settings_setup_textfit(&["players:two", "players:promoted", "players:gap", "players:four", "players:five"]);
}


#[test]
fn textfit_031_welcome_heading_stays_inside_the_page() {
    check_settings_setup_textfit_faults(FIRST_START_STATES, "EX");
}

#[test]
fn textfit_031_empty_search_hints_stay_inside_the_page() {
    check_settings_setup_textfit(&["search:fresh", "search:empty"]);
}

#[test]
fn textfit_031_console_launch_price_label_stays_inside_the_page() {
    check_settings_setup_textfit(&["console:psx:6"]);
}

/// A known system name must show whole, or use a known short system name; dots in the name lose its identity.
fn check_system_names(states: &[(&str, &str, &str)], themes: &[&str]) {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    // Keep NES visible but unselected at every height: selected rows can marquee, and the Split
    // panel names the selected system too. A two-system fixture isolates the list label itself.
    if states.iter().any(|(state, _, _)| *state == "home") {
        let cfg = tmp.path().join("es_systems.cfg");
        let source = std::fs::read_to_string(&cfg).unwrap();
        let systems: String = source.split("<system>")
            .filter(|s| s.starts_with("<name>nes</name>") || s.starts_with("<name>psx</name>"))
            .map(|s| format!("<system>{}</system>", s.split("</system>").next().unwrap())).collect();
        std::fs::write(cfg, format!("<systemList>{systems}</systemList>")).unwrap();
    }
    let stub = wayland(tmp.path());
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
    for theme in themes {
        std::fs::write(tmp.path().join("data/settings.json"), format!(r#"{{"onboarded":true,"theme":"{theme}"}}"#)).unwrap();
        for dimensions in ["1280x720", "1024x768", "640x480", "1240x1080"] {
            for style in ["off", "cocoa"] {
                for size in ["normal", "large"] {
                    for lang in ["en", "de", "es", "pt", "fr", "it"] {
                        for (state, full, short) in states {
                            let visible = tmp.path().join("name.txt");
                            let misses = tmp.path().join("name.tsv");
                            let _ = std::fs::remove_file(&misses);
                            let mut cmd = Command::new(&bin);
                            cmd.args(["--snapshot", state, tmp.path().join("name.png").to_str().unwrap()])
                                .env("POCKETUI_MOCK", "1").env("POCKETUI_SNAPSHOT_SIZE", dimensions)
                                .env("POCKETUI_RETRO", style).env("POCKETUI_FONT", "barlow")
                                .env("POCKETUI_TEXT_SIZE", size).env("POCKETUI_LANG", lang)
                                .env("POCKETUI_VISIBLE_TEXT", &visible).env("POCKETUI_I18N_MISSES", &misses)
                                .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                                .env("POCKETUI_DATA", tmp.path().join("data"));
                            if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                            let out = cmd.output().unwrap();
                            assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
                            let seen = std::fs::read_to_string(&visible).unwrap();
                            assert!(seen.lines().any(|l| l == *full || l == *short),
                                "{state} {theme} {dimensions} {style} {size} {lang}: neither whole name nor short name:\n{seen}");
                            let cuts = std::fs::read_to_string(&misses).unwrap_or_default();
                            assert!(!cuts.lines().any(|l| l == format!("C\t{full}")),
                                "{state} {theme} {dimensions} {style} {size} {lang}: system name cut short");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn textfit_031_system_rows_keep_known_names_whole() {
    check_system_names(&[("home", "Nintendo Entertainment System", "NES")], &["split"]);
}

#[test]
fn textfit_031_console_system_heading_keeps_a_whole_name() {
    check_system_names(&[("console:snes", "Super Nintendo Entertainment System", "SNES"),
        ("console:nes", "Nintendo Entertainment System", "NES")], &["split"]);
}

/// The full info page's series heading ended in dots in Retro/Large/Spanish.
#[test]
fn textfit_031_other_games_in_series_heading_stays_whole() {
    check_settings_setup_textfit(&["curator:card:ps2:revenge:dddddddddd"]);
}

/// 0.3.1 (rest): Settings › Tailscale at Large text on a 1024x768 screen drew the help under the selected row's line and the
/// facts of a connection into each other. Every state of the page, in every look.
#[test]
fn textfit_rest_031_tailscale_help_stays_above_the_footer() {
    check_textfit_in(&["tailscale", "tailscale:off", "tailscale:loggedout", "tailscale:login", "tailscale:connected", "tailscale:busy",
        "tailscale:key", "tailscale:name", "tailscale:error", "tailscale:offline", "tailscale:offline-loggedout", "tailscale:offline-note"],
        "OVETX", &ALL_LOOKS);
}

/// 0.3.1 (rest): on a handheld nobody has played on, the first start's "not tested yet" paragraph and the third row pushed
/// the rows under the hint bar at 1024x768.
#[test]
fn textfit_rest_031_first_start_with_the_untested_hint_keeps_its_rows_above_the_hints() {
    check_textfit_in(FIRST_START_STATES, "OVETX", &ALL_LOOKS);
}

/// 0.3.1 (rest): safe mode's last row, "Power off", ran off the bottom of the picture in German at Large text; and every row
/// can be the selected one on the page, whole, above the hints.
#[test]
fn textfit_rest_031_safe_mode_rows_are_whole_and_reachable() {
    check_textfit_jobs(&["rescue", "rescue:1", "rescue:2", "rescue:3", "rescue:4", "rescue:3:es", "rescue:2:reset"], "OVETX", &ALL_LOOKS, true);
}

/// The page a ROCKNIX with KWin gets (`RescuePage::for_unsupported`): its headline and what-to-do lines and both rows
/// whole, above the hints, in every look at Large text.
#[test]
fn textfit_kwin_page_keeps_its_words_and_rows_whole() {
    check_textfit_jobs(&["rescue-kwin", "rescue-kwin:1"], "OVETX", &ALL_LOOKS, true);
}

/// 0.3.1 (rest): whichever row of safe mode is selected (Down from the top, as the D-pad does), its whole band is on the
/// page, above the hints: the list shows the window round the selection when the five rows don't all fit.
#[test]
fn textfit_rest_031_every_safe_mode_row_can_be_selected_in_full_view() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
    let stub = wayland(tmp.path());
    let mut found = Vec::new();
    for (style, font) in ALL_LOOKS {
        for picture in ["640x480", "1024x768", "1280x720"] {
            for size in ["normal", "large"] {
                for lang in ["en", "de", "es", "pt", "fr", "it"] {
                    for row in 0..5 {
                        let state = format!("rescue:{row}");
                        let probe = tmp.path().join("rescue.probe");
                        let _ = std::fs::remove_file(&probe);
                        let mut cmd = Command::new(&bin);
                        cmd.args(["--safe", "--snapshot", &state, tmp.path().join("rescue.png").to_str().unwrap()])
                            .env("POCKETUI_MOCK", "1").env("POCKETUI_SNAPSHOT_SIZE", picture).env("POCKETUI_LANG", lang)
                            .env("POCKETUI_TEXT_SIZE", size).env("POCKETUI_RETRO", style).env("POCKETUI_FONT", font)
                            .env("POCKETUI_NAV_PROBE", &probe).env("POCKETUI_DATA", tmp.path().join("data"))
                            .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"));
                        if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                        let out = cmd.output().unwrap();
                        let at = format!("{style}/{font} {picture} {size} {lang} row {row}");
                        assert!(out.status.success(), "{at}: {}", String::from_utf8_lossy(&out.stderr));
                        let record = std::fs::read_to_string(&probe).unwrap_or_default();
                        // "x0 y0 x1 y1 <tab> text": the marks the painters left (`nav_probe`).
                        let rects = |mark: &str| -> Vec<Vec<i32>> {
                            record.lines().filter_map(|l| {
                                let v: Vec<&str> = l.splitn(5, '\t').collect();
                                (v.len() == 5 && v[4].starts_with(mark)).then(|| v[..4].iter().map(|n| n.parse().unwrap_or(0)).collect())
                            }).collect()
                        };
                        let (focus, hints) = (rects("‹nav:focus›"), rects("‹nav:hint›"));
                        match (focus.first(), hints.iter().map(|h| h[1]).min()) {
                            (Some(f), Some(hint_top)) if f[1] >= 0 && f[3] <= hint_top => {}
                            (f, h) => found.push(format!("{at}: selected row {f:?} is not whole above the hints at {h:?}")),
                        }
                    }
                }
            }
        }
    }
    drop(stub);
    assert!(found.is_empty(), "{} safe-mode rows out of view:\n{}", found.len(), found.join("\n"));
}

/// The Brick's larger Normal/Medium minimum must keep the short facts, controls and explanatory lines whole.
/// Reuse the snapshot fixture, visible-text record and overlap record used by the other text-fit regressions.
#[cfg(feature = "brick")]
fn check_brick_031_visible(states: &[&str], expected: &[(&str, &[&str])]) {
    check_brick_031_visible_in(states, expected, true);
}

#[cfg(feature = "brick")]
fn check_brick_031_visible_in(states: &[&str], expected: &[(&str, &[&str])], standalone: bool) {
    check_brick_031_visible_fixture(states, expected, standalone, |_| {});
}

#[cfg(feature = "brick")]
fn check_brick_031_visible_fixture(states: &[&str], expected: &[(&str, &[&str])], standalone: bool, prepare: impl FnOnce(&Path)) {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    prepare(tmp.path());
    let stub = wayland(tmp.path());
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
    let mut found = Vec::new();
    for style in ["barlow", "retro"] {
        for size in ["normal", "large"] {
            for (lang, words) in expected {
                for state in states {
                    let seen = tmp.path().join("brick-visible.txt");
                    let boxes = tmp.path().join("brick.box");
                    let mut cmd = Command::new(&bin);
                    cmd.args(["--snapshot", state, tmp.path().join("brick.png").to_str().unwrap()])
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_DEVICE", "brick").env("POCKETUI_BRICK_STANDALONE", if standalone { "1" } else { "" })
                        .env("POCKETUI_SOUND_QUANTUM", "0").env("POCKETUI_LANG", lang)
                        .env("POCKETUI_TEXT_SIZE", size).env("POCKETUI_SNAPSHOT_SIZE", "1024x768")
                        .env("POCKETUI_FONT", style).env("POCKETUI_RETRO", if style == "retro" { "cocoa" } else { "off" })
                        .env("POCKETUI_VISIBLE_TEXT", &seen).env("POCKETUI_TEXT_BOXES", &boxes)
                        .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                        .env("POCKETUI_DATA", tmp.path().join("data"));
                    if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                    let out = cmd.output().unwrap();
                    assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
                    let visible = std::fs::read_to_string(&seen).unwrap();
                    for word in *words {
                        if !visible.lines().any(|line| word.split('|').any(|variant| line == variant.replace("Pocket", "Brick"))) {
                            found.push(format!("{state} {style}/{size}/{lang}: missing whole {word:?}:\n{visible}"));
                        }
                    }
                    let problems = std::fs::read_to_string(&boxes).unwrap();
                    found.extend(problems.lines().filter(|l| l.starts_with("O\t") || l.starts_with("E\t") || l.starts_with("T\t") || l.starts_with("V\t"))
                        .map(|l| format!("{state} {style}/{size}/{lang}: {l}")));
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_system_facts_keep_the_ended_line() {
    check_brick_031_visible(&["home", "shelf:psx:split"],
        &[("en", &["Ended"]), ("de", &["Eingestellt"]), ("es", &["Fin"])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_home_keeps_its_whole_hints() {
    // The one hint bar (a pill, 32 px type on the Brick) has room for three hints beside 1024 px at Normal
    // (`brick_settings_walk::the_bricks_larger_type_keeps_homes_whole_hint_bar`); with Large letters, Retro's wide ones or
    // German it lets whole hints go, the least needed first (`kit::top_hints`). Here: whichever stay are whole, and
    // nothing runs into the bar or off the picture.
    check_brick_031_visible(&["home"], &[("en", &[]), ("de", &[]), ("es", &[])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_info_keeps_rating_and_save_labels_whole() {
    check_brick_031_visible(&["info:split:snes:chrono"],
        &[("en", &["None. Press Y|None · Y", "Save slots", "Not yet"]), ("de", &["Keine. Drück Y|Keine · Y", "Spielstände", "Noch nicht"]),
          ("es", &["Ninguna. Pulsa Y|Ninguna · Y", "Ranuras", "Aún no"])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_credits_keep_the_source_line_whole() {
    check_brick_031_visible(&["console:gb:credits:8"],
        &[("en", &["Facts: Wikidata (CC0), Wikipedia · summaries written for pocket-ui"]),
          ("de", &["Fakten: Wikidata (CC0), Wikipedia · Kurztexte für pocket-ui geschrieben"]),
          ("es", &["Datos: Wikidata (CC0), Wikipedia · resúmenes escritos para pocket-ui"])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_password_note_stays_whole() {
    check_brick_031_visible(&["achievements:password"],
        &[("en", &["Used once to sign in, never stored. The Pocket saves only a token."]),
          ("de", &["Passwort einmal zur Anmeldung; gespeichert wird nur der Schlüssel."]),
          ("es", &["Se envía una vez al entrar; solo se guarda la clave, nunca la contraseña."])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_pixel_path_grades_stay_clear_of_the_selected_explanation() {
    check_brick_031_visible(&["pixel-path:gba", "pixel-path:snes:2", "pixel-path:patched", "pixel-path:compromised",
        "pixel-path:pal", "pixel-path:bluetooth"], &[("en", &[]), ("de", &[]), ("es", &[])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_extras_without_wifi_keeps_the_explanation_whole() {
    // The NextUI profile has no network page; the standalone card offers Wi-Fi setup instead.
    check_brick_031_visible_in(&["setup:extras", "setup:extras:da"],
        &[("en", &["No Wi-Fi on this handheld, so downloads aren't available."]),
          ("de", &["Kein WLAN: Downloads sind nicht verfügbar."]),
          ("es", &["Sin Wi-Fi, las descargas no están disponibles."])], false);
    check_brick_031_visible(&["setup:extras"],
        &[("en", &["Connect to Wi-Fi first to use these."]),
          ("de", &["Verbinde dich zuerst mit dem WLAN, um sie zu nutzen."]),
          ("es", &["Conéctate primero a Wi-Fi para usarlos."])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_performance_readings_keep_a_gap_after_their_labels() {
    check_brick_031_visible(&["perf", "perf:3", "perf:1:veryquiet", "perf:2:veryquiet"],
        &[("en", &[]), ("de", &[]), ("es", &[])]);
}

#[cfg(feature = "brick")]
#[test]
fn textfit_brick_031_info_keeps_the_year_beside_a_favourite() {
    check_brick_031_visible(&["info:split:snes:chrono"],
        &[("en", &["Super Nintendo · 1995"]), ("de", &["Super Nintendo · 1995"]), ("es", &["Super Nintendo · 1995"])]);
    check_brick_031_visible(&["info:split:nes:final"],
        &[("en", &["Nintendo Entertainment System · 1990|NES · 1990"]), ("de", &["Nintendo Entertainment System · 1990|NES · 1990"]), ("es", &["Nintendo Entertainment System · 1990|NES · 1990"])]);
    check_brick_031_visible_fixture(&["info:split:nes:final"],
        &[("en", &["Nintendo Entertainment System · 1990|NES · 1990", "Favourite"]),
          ("de", &["Nintendo Entertainment System · 1990|NES · 1990", "Favorit"]),
          ("es", &["Nintendo Entertainment System · 1990|NES · 1990", "Favorito"])], true, |tmp| {
            let file = tmp.join("data/favorites.json");
            let mut favorites: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            let path = std::fs::read_dir(tmp.join("roms/nes")).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "nes")).unwrap();
            favorites.as_array_mut().unwrap().push(serde_json::json!({"system": "nes", "name": "Final Fantasy III", "path": path}));
            std::fs::write(file, serde_json::to_vec(&favorites).unwrap()).unwrap();
        });
}

/// Every Extras row's explanation is painted whole, never cut with "…" (09.11.: on the Brick's 1024x768 Box art's two
/// paragraphs ended in "no account i…" beside the hint pill, because the footer allowed four lines). Each row in turn,
/// online (`extras-portmaster-installed` starts on the PortMaster row) and offline, in Barlow and Retro, normal and Large.
/// Returns the problems found; `rows` is how many rows the device lists.
fn extras_explanations_whole(device: &str, standalone: bool, sizes: &[&str], rows: usize) -> Vec<String> {
    const BOX_ART: &str = "Real box art for your games, fetched free online. Box art downloads free online: no account, only game titles sent. Off skips auto downloads.";
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let stub = wayland(tmp.path());
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
    let mut found = Vec::new();
    for (start, online) in [("extras-portmaster-installed", true), ("extras-portmaster-installed-offline", false)] {
        for row in 0..rows {
            // From the PortMaster row (2): up to Box art and Pictures, down to the rest.
            let keys = if row < 2 { "u".repeat(2 - row) } else { "d".repeat(row - 2) };
            let state = format!("setup:{start}:{keys}");
            // Barlow, and Retro in both of its letters: Departure Mono (the default since 0.3.2) and Pixelify Sans.
            for (retro, letters) in [("off", "departure"), ("cocoa", "departure"), ("cocoa", "pixelify")] {
                for &picture in sizes {
                    let (snapshot, text_size) = picture.split_once('/').unwrap();
                    for lang in ["en", "de", "es", "pt", "fr", "it"] {
                        let seen = tmp.path().join("extras-visible.txt");
                        let mut cmd = Command::new(&bin);
                        cmd.args(["--snapshot", &state, tmp.path().join("extras.png").to_str().unwrap()])
                            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_DEVICE", device)
                            .env("POCKETUI_BRICK_STANDALONE", if standalone { "1" } else { "" })
                            .env("POCKETUI_SOUND_QUANTUM", "0").env("POCKETUI_LANG", lang)
                            .env("POCKETUI_TEXT_SIZE", text_size).env("POCKETUI_SNAPSHOT_SIZE", snapshot)
                            .env("POCKETUI_FONT", if retro == "off" { "barlow" } else { "retro" }).env("POCKETUI_RETRO", retro)
                            .env("POCKETUI_RETRO_LETTERS", letters)
                            .env("POCKETUI_VISIBLE_TEXT", &seen)
                            .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                            .env("POCKETUI_DATA", tmp.path().join("data"));
                        if let Some(s) = &stub { cmd.env("WAYLAND_DISPLAY", &s.path); }
                        let out = cmd.output().unwrap();
                        let at = format!("{state} {retro}/{letters}/{picture}/{lang}");
                        if !out.status.success() { found.push(format!("{at}: {}", String::from_utf8_lossy(&out.stderr))); continue; }
                        let visible = std::fs::read_to_string(&seen).unwrap();
                        if visible.contains('…') {
                            found.push(format!("{at}: an explanation ends in \"…\":\n{visible}"));
                        }
                        let words = visible.split_whitespace().collect::<Vec<_>>().join(" ");
                        if lang == "en" && row == 0 && online && !words.contains(BOX_ART) {
                            found.push(format!("{at}: Box art's explanation is not whole:\n{visible}"));
                        }
                    }
                }
            }
        }
    }
    found
}

#[test]
fn textfit_extras_explanations_stay_whole_on_rocknix_640x480() {
    let found = extras_explanations_whole("rg35xx-plus", false, &["640x480/normal", "640x480/large"], 4);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[cfg(feature = "brick")]
#[test]
fn textfit_extras_explanations_stay_whole_on_the_trimui_card() {
    let found = extras_explanations_whole("brick", true, &["1024x768/normal", "1024x768/large", "640x480/normal", "640x480/large"], 5);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Brazilian Portuguese (pt-BR) and French run longer than English: every state of tests/i18n-states.txt in Normal and Large text at
/// the 640x480 handhelds, the Brick's 1024x768 and the CubeXX's square 720x720 (its 1440x1440 page), in Barlow, and in Large
/// Retro (Departure Mono, the widest) at the first two. Nothing may run into another string or a hint bar (`O`), be cut by
/// the top or bottom (`V`) or the side edge (`E`), or be drawn past the right edge (`X`) that English, rendered the same
/// way, does not run into as well: Large text at 1024x768 has pages the English already fills to the hint bar (the
/// size sweep's, scripts/size-sweep.sh), and the language may not add one. A release check, like the 720x720 explorer: about
/// 14,000 snapshots per language (`cargo test --release --test text_size portuguese -- --ignored`, `... french ...`).
#[test]
#[ignore = "release check: the Portuguese text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large"]
fn portuguese_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    language_matrix("pt", "Portuguese");
}

/// Full 6-language Cartesian matrix runs on release checks (`POCKETUI_FULL_MATRIX=1`); nightly runs longest Latin
/// (`de`/`pt`) and CJK (`ja`) across the three representative aspect ratios (`640x480`, `1024x768`, `720x720`).
fn full_matrix() -> bool {
    std::env::var_os("POCKETUI_FULL_MATRIX").is_some_and(|v| v == "1")
}

/// The same for French, whose `?` `!` `:` `;` `%` follow their word after a no-break space: "W" (a word broken) also catches a
/// line cut between a word and its mark or inside « ».
#[test]
#[ignore = "release check: the French text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large"]
fn french_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    if !full_matrix() {
        eprintln!("SKIPPED: French matrix runs with POCKETUI_FULL_MATRIX=1 (nightly runs longest Latin de/pt + ja)");
        return;
    }
    language_matrix("fr", "French");
}

/// Italian runs about a fifth longer than English: the same matrix and rules as Portuguese's
/// (`cargo test --release --test text_size italian -- --ignored`).
#[test]
#[ignore = "release check: the Italian text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large"]
fn italian_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    if !full_matrix() {
        eprintln!("SKIPPED: Italian matrix runs with POCKETUI_FULL_MATRIX=1 (nightly runs longest Latin de/pt + ja)");
        return;
    }
    language_matrix("it", "Italian");
}

/// Korean while `ko.tsv` is still empty: every line of the German table (the complete one) as made-up Korean, words of
/// real Korean sentences, about one syllable for two English letters (Korean lines run about as wide as English: a
/// syllable is a whole em), the placeholders, numbers, key names (A, SELECT) and names with a dash or dot (Wi-Fi,
/// pocket-ui) kept as they are. Painted through `POCKETUI_I18N_TABLE`, so the matrix sees Korean on every page before a
/// translator has written a line.
fn korean_placeholder_table(dir: &Path) -> PathBuf {
    const SENTENCES: &str = "설정에서 언어를 바꿀 수 있습니다 게임을 계속하려면 버튼을 누르세요 저장된 게임이 없습니다 와이파이에 연결되지 않았습니다 \
        화면 밝기와 소리를 조절합니다 최근에 플레이한 게임 업데이트를 내려받는 중입니다 카드에 남은 공간이 부족합니다 \
        컨트롤러를 다시 연결해 주세요 이 게임의 업적을 확인하세요 즐겨찾기에 추가했습니다 다음에 다시 시도해 주세요 \
        선반에 표지를 정리합니다 배터리가 얼마 남지 않았습니다 새 버전을 설치하고 다시 시작합니다";
    let words: Vec<&str> = SENTENCES.split_whitespace().collect();
    let mut next = 0;
    let keep = |w: &str| {
        let core = w.trim_matches(|c: char| ".,:;?!()\"'".contains(c));
        core.is_empty()
            || core.contains(['{', '\\'])
            || core.chars().any(|c| c.is_ascii_digit() || !c.is_alphanumeric() && c != '\'' && c != '’')
            || core.len() > 1 && core.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || core == "A" || core == "B" || core == "X" || core == "Y"
    };
    let mut korean = |letters: usize| {
        let mut out: Vec<&str> = Vec::new();
        let mut syllables = 0;
        let want = (letters + 1) / 2;
        while syllables < want.max(1) {
            let w = words[next % words.len()];
            next += 1;
            syllables += w.chars().count();
            out.push(w);
        }
        out.join(" ")
    };
    let mut table = String::from("# Korean placeholder lines for the layout matrix (tests/text_size.rs), not a translation.\n");
    let german = std::fs::read_to_string(Path::new(&ROOT).join("assets/i18n/de.tsv")).unwrap();
    for line in german.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let Some((en, _)) = line.split_once('\t') else { continue };
        let source = en.strip_prefix('!').unwrap_or(en);
        let mut said = Vec::new();
        for part in source.split("\\n") {
            let mut out: Vec<String> = Vec::new();
            let mut run = 0;
            for w in part.split(' ') {
                if keep(w) {
                    if run > 0 {
                        out.push(korean(run));
                        run = 0;
                    }
                    out.push(w.to_string());
                } else {
                    run += w.chars().filter(|c| c.is_alphabetic()).count();
                    if w.ends_with(['.', '?', '!', ':']) {
                        out.push(korean(run) + &w[w.len() - 1..]);
                        run = 0;
                    }
                }
            }
            if run > 0 {
                out.push(korean(run));
            }
            said.push(out.join(" "));
        }
        table += &format!("{en}\t{}\n", said.join("\\n"));
    }
    let path = dir.join("ko-placeholder.tsv");
    std::fs::write(&path, table).unwrap();
    path
}

/// The text-fit matrix (`language_matrix`) in Korean: hangul from the shipped fonts (Noto Sans KR in Barlow, Galmuri11 in
/// Retro) must not run into anything English doesn't (`cargo test --release --test text_size korean -- --ignored`). With
/// `ko.tsv`'s own lines once Korean is complete (`Lang::complete`); before, the nightly run skips it (22.11.2026: 478
/// findings of placeholder lines kept the night red), and `KO_PLACEHOLDER_MATRIX=1` runs it with
/// `korean_placeholder_table`'s lines by hand.
#[test]
#[ignore = "release check: the Korean text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large (complete Korean only)"]
fn korean_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    let placeholder = std::env::var_os("KO_PLACEHOLDER_MATRIX").is_some_and(|v| v == "1");
    if !placeholder && !full_matrix() {
        eprintln!("SKIPPED: Korean matrix runs with POCKETUI_FULL_MATRIX=1 (nightly runs longest Latin de/pt + CJK ja)");
        return;
    }
    match korean_matrix(pocket_ui::i18n::Lang::Ko.complete(), placeholder) {
        None => eprintln!("SKIPPED: Korean is not complete yet (ko.tsv, Lang::complete); KO_PLACEHOLDER_MATRIX=1 runs the matrix with placeholder lines"),
        Some(false) => language_matrix("ko", "Korean"),
        Some(true) => {
            let tmp = tempfile::tempdir().unwrap();
            let table = korean_placeholder_table(tmp.path());
            language_matrix_with("ko", "Korean (placeholder lines)", &[("POCKETUI_I18N_TABLE", &format!("ko:{}", table.display()))]);
        }
    }
}

/// Which Korean matrix runs: `None` none (Korean not complete, no placeholder run asked for), `Some(false)` with
/// `ko.tsv`'s lines, `Some(true)` with placeholder lines.
fn korean_matrix(complete: bool, placeholder: bool) -> Option<bool> {
    match (complete, placeholder) {
        (_, true) => Some(true),
        (true, false) => Some(false),
        (false, false) => None,
    }
}

/// The nightly run takes the Korean matrix by itself once `complete: true` is set, with the real lines; until then it
/// is skipped (not red), and a placeholder run is only by hand.
#[test]
fn the_korean_matrix_waits_for_a_complete_korean_and_then_uses_its_own_lines() {
    assert_eq!(korean_matrix(false, false), None);
    assert_eq!(korean_matrix(true, false), Some(false));
    assert_eq!(korean_matrix(false, true), Some(true));
    assert_eq!(korean_matrix(true, true), Some(true));
    assert_eq!(korean_matrix(pocket_ui::i18n::Lang::Ko.complete(), false).is_some(), pocket_ui::i18n::Lang::Ko.complete());
}

/// The placeholder table is Korean, parses, and keeps what a translation keeps (the placeholders, the key names).
#[test]
fn the_korean_placeholder_lines_are_korean_and_keep_their_placeholders() {
    let tmp = tempfile::tempdir().unwrap();
    let path = korean_placeholder_table(tmp.path());
    // For renders by hand: `KO_PLACEHOLDER_OUT=<file>` keeps a copy.
    if let Some(out) = std::env::var_os("KO_PLACEHOLDER_OUT") {
        std::fs::copy(&path, out).unwrap();
    }
    let table = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<(&str, &str)> = table.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).collect();
    assert!(lines.len() > 3000, "{}", lines.len());
    let holes = |s: &str| {
        let mut h: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(n, _)| n.to_string()).collect();
        h.sort();
        h
    };
    for (en, ko) in &lines {
        assert_eq!(holes(en), holes(ko), "{en:?} -> {ko:?}");
    }
    // Korean nearly everywhere: only lines of nothing but kept words (names with a dash, keys, numbers) stay as they are.
    let korean = lines.iter().filter(|(_, ko)| ko.chars().any(|c| ('가'..='힣').contains(&c))).count();
    assert!(korean * 100 >= lines.len() * 97, "{korean} of {} lines Korean", lines.len());
    let logout = lines.iter().find(|(en, _)| *en == "Press A again to log out. B keeps you signed in.").map(|(_, ko)| *ko).expect("a line of de.tsv");
    assert!(logout.contains(" A ") && logout.contains(" B "), "the keys stay: {logout}");
}

/// Chinese while `zh.tsv` is still empty, as `korean_placeholder_table`: every line of the German table as made-up
/// Simplified Chinese from real sentences, two hanzi for five English letters (a hanzi is a whole em, Chinese runs
/// narrower than English), no spaces between them (Chinese has none: `line_units` breaks between any two), the
/// placeholders, numbers, key names and names with a dash or dot kept with a space around them.
fn chinese_placeholder_table(dir: &Path) -> PathBuf {
    const SENTENCES: &str = "在设置中可以更改语言按任意键继续游戏没有已保存的游戏未连接到无线网络调整屏幕亮度和声音最近玩过的游戏正在下载更新\
        存储卡剩余空间不足请重新连接控制器查看这个游戏的成就已添加到收藏请稍后再试整理书架上的封面电池电量不足安装新版本后重新启动";
    let hanzi: Vec<char> = SENTENCES.chars().filter(|c| !c.is_whitespace()).collect();
    let mut next = 0;
    let keep = |w: &str| {
        let core = w.trim_matches(|c: char| ".,:;?!()\"'".contains(c));
        core.is_empty()
            || core.contains(['{', '\\'])
            || core.chars().any(|c| c.is_ascii_digit() || !c.is_alphanumeric() && c != '\'' && c != '’')
            || core.len() > 1 && core.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || core == "A" || core == "B" || core == "X" || core == "Y"
    };
    let mut chinese = |letters: usize| {
        let want = (letters * 2).div_ceil(5).max(1);
        let s: String = (0..want).map(|i| hanzi[(next + i) % hanzi.len()]).collect();
        next += want;
        s
    };
    let mark = |c: char| match c {
        '.' => "。",
        '?' => "？",
        '!' => "！",
        _ => "：",
    };
    let mut table = String::from("# Chinese placeholder lines for the layout matrix (tests/text_size.rs), not a translation.\n");
    let german = std::fs::read_to_string(Path::new(&ROOT).join("assets/i18n/de.tsv")).unwrap();
    for line in german.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let Some((en, _)) = line.split_once('\t') else { continue };
        let source = en.strip_prefix('!').unwrap_or(en);
        let mut said = Vec::new();
        for part in source.split("\\n") {
            let mut out: Vec<String> = Vec::new();
            let mut run = 0;
            for w in part.split(' ') {
                if keep(w) {
                    if run > 0 {
                        out.push(chinese(run));
                        run = 0;
                    }
                    out.push(w.to_string());
                } else {
                    run += w.chars().filter(|c| c.is_alphabetic()).count();
                    if let Some(end) = w.chars().last().filter(|c| ".?!:".contains(*c)) {
                        out.push(chinese(run) + mark(end));
                        run = 0;
                    }
                }
            }
            if run > 0 {
                out.push(chinese(run));
            }
            // Hanzi runs side by side without a space; a kept word (a key, a number, a name) has one on each side.
            let mut joined = String::new();
            for w in out {
                let cjk = |c: Option<char>| c.is_some_and(|c| ('\u{3000}'..='\u{9fff}').contains(&c) || ('\u{ff01}'..='\u{ff60}').contains(&c));
                if !joined.is_empty() && !(cjk(joined.chars().last()) && cjk(w.chars().next())) {
                    joined.push(' ');
                }
                joined += &w;
            }
            said.push(joined);
        }
        table += &format!("{en}\t{}\n", said.join("\\n"));
    }
    let path = dir.join("zh-placeholder.tsv");
    std::fs::write(&path, table).unwrap();
    path
}

/// The text-fit matrix in Simplified Chinese: hanzi from the shipped font files (Noto Sans SC in Barlow, Fusion Pixel in
/// Retro), lines broken between hanzi, must not run into anything English doesn't (`cargo test --release --test text_size
/// chinese -- --ignored`). With `zh.tsv`'s own lines once Chinese is complete (before, `ZH_MATRIX=1` by hand); else
/// skipped, and `ZH_PLACEHOLDER_MATRIX=1` runs it with `chinese_placeholder_table`'s lines.
#[test]
#[ignore = "release check: the Chinese text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large (complete Chinese only)"]
fn chinese_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    let placeholder = std::env::var_os("ZH_PLACEHOLDER_MATRIX").is_some_and(|v| v == "1");
    // `ZH_MATRIX=1`: zh.tsv's own lines before Chinese is switched on (complete).
    let real = std::env::var_os("ZH_MATRIX").is_some_and(|v| v == "1");
    if !placeholder && !real && !full_matrix() {
        eprintln!("SKIPPED: Chinese matrix runs with POCKETUI_FULL_MATRIX=1 (nightly runs longest Latin de/pt + CJK ja)");
        return;
    }
    match korean_matrix(pocket_ui::i18n::Lang::Zh.complete() || real, placeholder) {
        None => eprintln!("SKIPPED: Chinese is not complete yet (zh.tsv, Lang::complete); ZH_PLACEHOLDER_MATRIX=1 runs the matrix with placeholder lines"),
        Some(false) => language_matrix("zh", "Chinese"),
        Some(true) => {
            let tmp = tempfile::tempdir().unwrap();
            let table = chinese_placeholder_table(tmp.path());
            language_matrix_with("zh", "Chinese (placeholder lines)", &[("POCKETUI_I18N_TABLE", &format!("zh:{}", table.display()))]);
        }
    }
}

/// The text-fit matrix in Vietnamese: Latin letters with stacked marks (Barlow; Retro in Departure Mono, the 76 added
/// letters), Vietnamese runs longer than English. With `vi.tsv`'s lines once Vietnamese is complete; before, `VI_MATRIX=1`
/// by hand, else skipped.
#[test]
#[ignore = "release check: the Vietnamese text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large (complete Vietnamese only)"]
fn vietnamese_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    let real = std::env::var_os("VI_MATRIX").is_some_and(|v| v == "1");
    if !real && !full_matrix() {
        eprintln!("SKIPPED: Vietnamese matrix runs with POCKETUI_FULL_MATRIX=1 (nightly runs longest Latin de/pt + CJK ja)");
        return;
    }
    if pocket_ui::i18n::Lang::Vi.complete() || real {
        language_matrix("vi", "Vietnamese");
    } else {
        eprintln!("SKIPPED: Vietnamese is not complete yet (vi.tsv, Lang::complete); VI_MATRIX=1 runs the matrix with its lines");
    }
}

/// The text-fit matrix in Japanese: kanji and kana in their Japanese forms (Noto Sans JP, Fusion Pixel ja), lines broken
/// between them with kinsoku. With `ja.tsv`'s lines once Japanese is complete; before, `JA_MATRIX=1` by hand.
#[test]
#[ignore = "release check: the Japanese text-fit matrix, 640x480, 1024x768 and 720x720, Normal and Large (complete Japanese only)"]
fn japanese_in_normal_and_large_text_nothing_overlaps_or_runs_off_the_picture() {
    let real = std::env::var_os("JA_MATRIX").is_some_and(|v| v == "1");
    if pocket_ui::i18n::Lang::Ja.complete() || real {
        language_matrix("ja", "Japanese");
    } else {
        eprintln!("SKIPPED: Japanese is not complete yet (ja.tsv, Lang::complete); JA_MATRIX=1 runs the matrix with its lines");
    }
}

/// The placeholder table is Chinese without spaces between hanzi, parses, and keeps the placeholders and the key names.
#[test]
fn the_chinese_placeholder_lines_are_chinese_and_keep_their_placeholders() {
    let tmp = tempfile::tempdir().unwrap();
    let path = chinese_placeholder_table(tmp.path());
    if let Some(out) = std::env::var_os("ZH_PLACEHOLDER_OUT") {
        std::fs::copy(&path, out).unwrap();
    }
    let table = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<(&str, &str)> = table.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).collect();
    assert!(lines.len() > 3000, "{}", lines.len());
    let holes = |s: &str| {
        let mut h: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(n, _)| n.to_string()).collect();
        h.sort();
        h
    };
    let han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
    for (en, zh) in &lines {
        assert_eq!(holes(en), holes(zh), "{en:?} -> {zh:?}");
        let chars: Vec<char> = zh.chars().collect();
        assert!(!chars.windows(3).any(|w| han(w[0]) && w[1] == ' ' && han(w[2])), "no space between hanzi: {zh}");
    }
    let chinese = lines.iter().filter(|(_, zh)| zh.chars().any(han)).count();
    assert!(chinese * 100 >= lines.len() * 97, "{chinese} of {} lines Chinese", lines.len());
    let logout = lines.iter().find(|(en, _)| *en == "Press A again to log out. B keeps you signed in.").map(|(_, zh)| *zh).expect("a line of de.tsv");
    assert!(logout.contains(" A ") && logout.contains(" B "), "the keys stay: {logout}");
}

fn language_matrix(language: &'static str, name: &str) {
    language_matrix_with(language, name, &[]);
}

/// `language_matrix` with `extra` set for every snapshot (both languages').
fn language_matrix_with(language: &'static str, name: &str, extra: &[(&str, &str)]) {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let cubexx = [("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
    let retro = [("POCKETUI_RETRO", "cocoa")];
    // (label, picture, text size, environment, which findings count)
    let runs: [(&str, &str, &str, &[(&str, &str)], &str); 8] = [
        ("640x480", "640x480", "normal", &[], "OVEXW"),
        ("640x480", "640x480", "large", &[], "OVEXW"),
        ("1024x768", "1024x768", "normal", &[], "OVEXW"),
        ("1024x768", "1024x768", "large", &[], "OVEXW"),
        ("720x720", "1440x1440", "normal", &cubexx, "OVEXW"),
        ("720x720", "1440x1440", "large", &cubexx, "OVEXW"),
        ("Retro 640x480", "640x480", "large", &retro, ""),
        ("Retro 1024x768", "1024x768", "large", &retro, ""),
    ];
    let mut found = Vec::new();
    for (label, picture, size, env, only) in runs {
        let env: Vec<(&str, &str)> = env.iter().chain(extra).copied().collect();
        let render = |lang: &'static str| {
            let jobs: Vec<_> = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("{lang}-{label}-{size}-{i}"), size, lang, safe, state)).collect();
            render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), only, &env, false)
        };
        // A finding is the state; where English has a fault of its own on the same page, the language's is not new.
        let fault = |line: &str| line.split_once(" (").map(|(state, _)| state.to_string());
        let english: std::collections::HashSet<String> = render("en").iter().filter_map(|l| fault(l)).collect();
        found.extend(render(language).into_iter().filter(|l| !fault(l).is_some_and(|f| english.contains(&f))).map(|f| format!("{label}: {f}")));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems in {name} that English hasn't (O overlap, T touch, E side edge, V top/bottom edge, X past the right edge, W a word broken):\n{}", found.len(), found.join("\n"));
}

/// German and Spanish run longer than English too: every state of tests/i18n-states.txt in Large text at every panel size
/// pocket-ui paints (640x480 handhelds, the Brick's 1024x768, the CubeXX's square 720x720 as its 1440x1440 page, 1280x720),
/// and Portuguese and French at 1280x720 (their other sizes are the matrices above). Same findings. English is rendered
/// too and reported as `en` (a state where English itself breaks is no baseline that hides the other languages' faults).
/// 0.4.2 found a 720-line page cut at Large text only in the
/// release's full gate; this is part of the pre-release step (scripts/pre-release.sh), before any export.
#[test]
#[ignore = "release check: Large text in German, Spanish, Portuguese and French on every panel size"]
fn every_language_in_large_text_on_every_panel_size_nothing_overlaps_or_runs_off_the_picture() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let cubexx = [("POCKETUI_DEVICE", "rgcubexx"), ("POCKETUI_SNAPSHOT_NATIVE", "1")];
    // (label, picture, environment, languages)
    let runs: Vec<(&str, &str, &[(&str, &str)], &[&'static str])> = if full_matrix() {
        vec![
            ("640x480", "640x480", &[], &["de", "es"]),
            ("1024x768", "1024x768", &[], &["de", "es"]),
            ("720x720", "1440x1440", &cubexx, &["de", "es"]),
            ("1280x720", "1280x720", &[], &["de", "es", "pt", "fr", "it"]),
        ]
    } else {
        vec![
            ("640x480", "640x480", &[], &["de"]),
            ("1024x768", "1024x768", &[], &["de"]),
            ("720x720", "1440x1440", &cubexx, &["de"]),
        ]
    };
    let mut found = Vec::new();
    for (label, picture, env, langs) in runs {
        let render = |lang: &'static str| {
            let jobs: Vec<_> = states().into_iter().enumerate().map(|(i, (safe, state))| (format!("every-{lang}-{label}-{i}"), "large", lang, safe, state)).collect();
            render_all_in(tmp.path(), &bin, stub.as_ref(), jobs, Some(picture), "OVEXW", env, false)
        };
        for &lang in std::iter::once(&"en").chain(langs) {
            found.extend(render(lang).into_iter().map(|f| format!("{lang} {label}: {f}")));
        }
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems at Large text, English's own included (O overlap, T touch, E side edge, V top/bottom edge, X past the right edge, W a word broken):\n{}", found.len(), found.join("\n"));
}

/// "Your year on pocket-ui" (docs/HISTORY.md): every card of a full year, a new player's three, the empty one and a month,
/// with nothing that runs into another string or the hint bar, touches its neighbour, is cut by an edge, or stays English.
/// In the gate: every language and both text sizes at 640x480 (the H700's small screen), and German, Japanese and
/// Vietnamese (the longest and the CJK lines) in Large on every other screen. `POCKETUI_YEAR_FULL=1`: every language and
/// size on every screen.
#[test]
fn your_year_cards_fit_every_screen_language_and_text_size() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let states: Vec<String> = (0..10)
        .map(|i| format!("curator:review:year:{i}"))
        .chain((0..3).map(|i| format!("curator:review:short:{i}")))
        .chain(["curator:review:zero".to_string(), "curator:review:month:0".to_string()])
        .collect();
    let full = std::env::var_os("POCKETUI_YEAR_FULL").is_some();
    let mut found = Vec::new();
    for screen in ["640x480", "1024x768", "1280x720", "720x720", "1240x1080", "1920x1080"] {
        let mut jobs = Vec::new();
        for size in ["normal", "large"] {
            for lang in ["en", "de", "es", "pt", "fr", "it", "ja", "ko", "zh", "vi"] {
                if !(full || screen == "640x480" || (size == "large" && matches!(lang, "de" | "ja" | "vi"))) {
                    continue;
                }
                for (i, state) in states.iter().enumerate() {
                    jobs.push((format!("year-{screen}-{size}-{lang}-{i}"), size, lang, false, state.clone()));
                }
            }
        }
        found.extend(render_all(tmp.path(), &bin, stub.as_ref(), jobs, Some(screen), "OTEVX"));
    }
    drop(stub);
    found.sort();
    assert!(found.is_empty(), "{} problems on the year's cards (O over another string or the hint bar, T touching, E/V cut by an edge, X English left):\n{}", found.len(), found.join("\n"));
}

/// Renders each job `(name, state, size)` at 640x480 on the RG40XX V (4", the panel whose type is the Brick's millimetres
/// without growth) with `env`, and returns each one's navigation record (`POCKETUI_NAV_PROBE`): `(x0, y0, x1, y1, string)`.
fn nav_records(tmp: &Path, jobs: Vec<(String, String, &'static str)>, env: &[(&str, &str)]) -> std::collections::HashMap<String, Vec<(i32, i32, i32, i32, String)>> {
    fake_library(tmp);
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp);
    let (stub_path, tmp) = (stub.as_ref().map(|s| s.path.clone()), tmp.to_path_buf());
    let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let work = Arc::new(Mutex::new(jobs));
    let found = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let threads: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get().min(8)))
        .map(|_| {
            let (work, found, tmp, bin, stub_path, env) = (work.clone(), found.clone(), tmp.clone(), bin.clone(), stub_path.clone(), env.clone());
            std::thread::spawn(move || loop {
                let Some((name, state, size)) = work.lock().unwrap().pop() else { break };
                let data = tmp.join(format!("data-{name}"));
                copy_dir(&tmp.join("data"), &data);
                let (png, nav) = (tmp.join(format!("{name}.png")), tmp.join(format!("{name}.nav")));
                let (state, safe) = match state.strip_prefix("safe ") { Some(s) => (s.to_string(), true), None => (state, false) };
                let mut cmd = Command::new(&bin);
                if safe {
                    cmd.arg("--safe");
                }
                if let Some(path) = &stub_path {
                    cmd.env("WAYLAND_DISPLAY", path);
                }
                cmd.envs(env.iter().map(|(k, v)| (k, v)));
                let out = cmd
                    .args(["--snapshot", &state, png.to_str().unwrap()])
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                    .env("POCKETUI_LANG", "en").env("POCKETUI_DEVICE", "rg40xx-v").env("POCKETUI_SNAPSHOT_SIZE", "640x480")
                    .env("POCKETUI_SNAPSHOT_WIFI", "1")
                    .env("POCKETUI_TEXT_SIZE", size)
                    .env("POCKETUI_NAV_PROBE", &nav)
                    .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
                    .env("POCKETUI_DATA", &data)
                    .output()
                    .expect("run pocket-ui");
                let record: Vec<(i32, i32, i32, i32, String)> = std::fs::read_to_string(&nav).unwrap_or_default().lines().filter_map(|l| {
                    let mut f = l.splitn(5, '\t');
                    let n: Vec<i32> = f.by_ref().take(4).filter_map(|v| v.parse().ok()).collect();
                    Some((*n.first()?, *n.get(1)?, *n.get(2)?, *n.get(3)?, f.next()?.to_string()))
                }).collect();
                if !out.status.success() || !nav.exists() {
                    found.lock().unwrap().insert(format!("failed {name}"), vec![(0, 0, 0, 0, format!("{state} ({size}) didn't render or left no record of its text: {}", String::from_utf8_lossy(&out.stderr)))]);
                }
                let _ = std::fs::remove_dir_all(&data);
                let _ = std::fs::remove_file(&png);
                let _ = std::fs::remove_file(&nav);
                found.lock().unwrap().insert(name, record);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    drop(stub);
    let found = found.lock().unwrap().clone();
    let failed: Vec<&str> = found.iter().filter(|(k, _)| k.starts_with("failed ")).flat_map(|(_, v)| v.iter().map(|r| r.4.as_str())).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    found
}

/// The ink height of `s` in a record (its first painting), if it is there.
fn ink_height(record: &[(i32, i32, i32, i32, String)], s: &str) -> Option<i32> {
    record.iter().find(|r| r.4 == s).map(|r| r.3 - r.1)
}

/// On a 4" 640x480 handheld (the RG40XX V) in Large text the top of Settings stayed as in Normal (the L1 and R1 keys
/// and the category symbols were fixed pixels, the Wi-Fi symbol was drawn at the design's size beside a clock that grew),
/// and Box art & downloads and PortMaster games stood a size under the Settings list they open from: in Large about
/// as the list in Normal, which read as pages that ignore the text size. Normal and Large of each: the keys at the top
/// of Settings grow with the text, and the rows of Box art & downloads (with Wi-Fi and the ScreenScraper rows, nine
/// of them) and PortMaster games are painted no smaller than the Settings list's.
#[test]
fn settings_chrome_and_the_pages_under_games_grow_with_large_text() {
    let tmp = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for size in ["normal", "large"] {
        for (key, state) in [("settings", "settings:5"), ("playing", "settings:4"), ("extras", "setup:extras-art-error"), ("ports", "setup:ports")] {
            jobs.push((format!("{key}-{size}"), state.to_string(), size));
        }
    }
    let records = nav_records(tmp.path(), jobs, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
    let get = |name: &str| records.get(name).unwrap_or_else(|| panic!("{name}: no record"));
    let key = |name: &str| get(name).iter().find(|r| r.4.starts_with("‹nav:hint›L1\t")).map(|r| r.3 - r.1).unwrap_or_else(|| panic!("{name}: no L1 key"));
    assert!(key("settings-large") > key("settings-normal"), "the L1 key at the top of Settings grows with Large: {} px, Normal {} px", key("settings-large"), key("settings-normal"));
    for size in ["normal", "large"] {
        let settings = get(&format!("settings-{size}"));
        // Names with capitals and no descenders: their ink is the type's cap height.
        let games = ink_height(settings, "Game check").expect("Settings › Games has Game check");
        let playing = get(&format!("playing-{size}"));
        // Keep the same reference word across menu moves. Different glyphs can round a pixel apart.
        let list = ink_height(playing, "Emulators").expect("Settings › Playing has Emulators");
        assert!((games - list).abs() <= 1, "{size}: Games and Playing use the same list size");
        let extras = ink_height(get(&format!("extras-{size}")), "Pictures").expect("Box art & downloads has Pictures");
        assert!(extras >= list - 1, "{size}: Box art & downloads' rows ({extras} px) as large as the Settings list's ({list} px)");
        let ports = get(&format!("ports-{size}"));
        let port = ports.iter().find(|r| r.4 == "2048").map(|r| r.3 - r.1).expect("PortMaster games lists 2048");
        assert!(port * 100 >= list * 95, "{size}: PortMaster games' rows ({port} px) about as large as the Settings list's ({list} px)");
    }
}

/// Every page in Normal and Large on a 4" 640x480 handheld: a page whose reading type (strings under 44 px of ink, the
/// size Large stops growing at) doesn't grow clearly from Normal to Large ignores the text size. Large is 15 % over
/// Normal for lists, titles and hints, while the small notes keep the Large they had (`type_scale::old_large_sized`); with
/// the ink of a small string losing up to a pixel to rounding, a page of mostly notes measures about 1.08, so a page's
/// median must be at least 1.07. Exceptions, by design:
/// the charge screen (its own loop before any setting is read), what pocket-core paints over the game, and the Curator's
/// shelves of printed title cards (pictures of a fixed size, as a case's spine), and Pixel Path's About sheet, whose long
/// paragraph steps its type down to stay whole in its fixed sheet.
#[test]
#[ignore = "release check: every state in Normal and Large at 640x480 (about 2000 snapshots)"]
fn every_page_grows_its_text_from_normal_to_large() {
    const FIXED: [&str; 5] = ["charge", "game-save-warning", "game-twin-note", "curator:hub", "curator:home"];
    let tmp = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for (i, (safe, state)) in states().into_iter().enumerate() {
        if FIXED.iter().any(|f| state.starts_with(f)) || state.starts_with("pixel-path:") && state.ends_with(":about") {
            continue;
        }
        let state = if safe { format!("safe {state}") } else { state };
        for size in ["normal", "large"] {
            jobs.push((format!("{i}-{size}"), state.clone(), size));
        }
    }
    let names: Vec<(usize, String)> = jobs.iter().filter(|j| j.2 == "normal").map(|j| (j.0.split('-').next().unwrap().parse().unwrap(), j.1.clone())).collect();
    let records = nav_records(tmp.path(), jobs, &[]);
    let mut flat = Vec::new();
    for (i, state) in names {
        let (Some(n), Some(l)) = (records.get(&format!("{i}-normal")), records.get(&format!("{i}-large"))) else { continue };
        let once = |rec: &[(i32, i32, i32, i32, String)], s: &str| rec.iter().filter(|r| r.4 == s).count() == 1;
        let mut ratios: Vec<f32> = n.iter()
            .filter(|r| !r.4.starts_with('‹') && r.4.chars().filter(|c| c.is_alphabetic()).count() >= 2 && r.3 - r.1 < 44 && once(n, &r.4) && once(l, &r.4))
            .filter_map(|r| ink_height(l, &r.4).map(|h| h as f32 / (r.3 - r.1).max(1) as f32))
            .collect();
        if ratios.is_empty() {
            continue;
        }
        ratios.sort_by(f32::total_cmp);
        let median = ratios[ratios.len() / 2];
        if median < 1.07 {
            flat.push(format!("{state}: its strings are {median:.2} times as high in Large ({} strings)", ratios.len()));
        }
    }
    assert!(flat.is_empty(), "{} pages whose text doesn't grow with Large at 640x480:\n{}", flat.len(), flat.join("\n"));
}

/// Positive-effect check for TextSize::Large: rendered glyph ink heights must measurably grow from Normal to Large on
/// representative screens (Settings, Box art & downloads, the hint bar, and a game card), not merely avoid overlaps.
#[test]
fn large_text_measurably_grows_rendered_glyphs_on_settings_extras_hints_and_game_card() {
    let tmp = tempfile::tempdir().unwrap();
    let pages = [
        ("settings", "settings"),
        ("settings_games", "settings:5"),
        ("extras", "setup:extras"),
        ("game_card", "info:split:snes:chrono"),
    ];
    let mut jobs = Vec::new();
    for size in ["normal", "large"] {
        for (key, state) in pages {
            jobs.push((format!("{key}-{size}"), state.to_string(), size));
        }
    }
    let records = nav_records(tmp.path(), jobs, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
    let get = |name: &str| records.get(name).unwrap_or_else(|| panic!("{name}: no nav record"));
    let once = |rec: &[(i32, i32, i32, i32, String)], s: &str| rec.iter().filter(|r| r.4 == s).count() == 1;

    for (key, state) in pages {
        let normal = get(&format!("{key}-normal"));
        let large = get(&format!("{key}-large"));
        let pairs: Vec<(&str, i32, i32)> = normal.iter()
            .filter(|r| !r.4.starts_with('‹') && r.4.chars().filter(|c| c.is_alphabetic()).count() >= 2 && r.3 - r.1 < 44 && once(normal, &r.4) && once(large, &r.4))
            .filter_map(|r| ink_height(large, &r.4).map(|lh| (r.4.as_str(), (r.3 - r.1).max(1), lh)))
            .collect();
        assert!(pairs.len() >= 3, "{state}: expected at least 3 matched reading strings, got {:?}", pairs);
        let mut ratios: Vec<f32> = pairs.iter().map(|&(_, nh, lh)| lh as f32 / nh as f32).collect();
        ratios.sort_by(f32::total_cmp);
        let median = ratios[ratios.len() / 2];
        let grew = pairs.iter().filter(|&&(_, nh, lh)| lh > nh).count();
        assert!(
            median >= 1.07 && grew * 2 > pairs.len(),
            "{state}: Large text did not measurably grow glyphs (median ratio {median:.3}, grew {grew}/{}): {:?}",
            pairs.len(), pairs
        );
    }

    // Hint bar: strings painted inside the ‹hints› band must also grow strictly from Normal to Large.
    let hint_strings = |rec: &[(i32, i32, i32, i32, String)]| -> Vec<(String, i32)> {
        let band = rec.iter().find(|r| r.4.starts_with("‹hints")).expect("‹hints› band missing");
        rec.iter()
            .filter(|r| !r.4.starts_with('‹') && r.4.chars().filter(|c| c.is_alphabetic()).count() >= 2 && r.1 >= band.1 && r.3 <= band.3)
            .map(|r| (r.4.clone(), r.3 - r.1))
            .collect()
    };
    for key in ["settings", "extras"] {
        let nh = hint_strings(get(&format!("{key}-normal")));
        let lh = hint_strings(get(&format!("{key}-large")));
        let matched: Vec<(&str, i32, i32)> = nh.iter()
            .filter_map(|(s, h)| lh.iter().find(|(ls, _)| ls == s).map(|(_, l)| (s.as_str(), *h, *l)))
            .collect();
        assert!(!matched.is_empty(), "{key}: no hint-bar labels matched between Normal ({nh:?}) and Large ({lh:?})");
        assert!(
            matched.iter().all(|&(_, n, l)| l > n),
            "{key}: hint-bar labels did not strictly grow in Large: {matched:?}"
        );
    }
}

/// Positive-effect check for Appearance::Light: switching from Dark to Light must clearly raise the rendered background
/// luminance on every checked screen.
#[test]
fn light_appearance_clearly_raises_rendered_background_luminance() {
    let tmp = tempfile::tempdir().unwrap();
    fake_library(tmp.path());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp.path());
    let pages = ["settings", "setup:extras", "info:split:snes:chrono", "shelf:gba:shelf"];
    let mean_luma = |png: &Path| -> f32 {
        let img = pocket_ui::image::load_image(png).unwrap_or_else(|| panic!("failed to decode {}", png.display()));
        assert!(!img.px.is_empty(), "empty image {}", png.display());
        let sum: f64 = img.px.iter().map(|&p| {
            let r = ((p >> 16) & 0xff) as f64;
            let g = ((p >> 8) & 0xff) as f64;
            let b = (p & 0xff) as f64;
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }).sum();
        (sum / img.px.len() as f64) as f32
    };
    for (i, state) in pages.iter().enumerate() {
        let mut lumas = [0.0f32; 2];
        for (idx, appearance) in ["dark", "light"].iter().enumerate() {
            let data = tmp.path().join(format!("luma-{i}-{appearance}"));
            copy_dir(&tmp.path().join("data"), &data);
            let mut settings: serde_json::Value = std::fs::read_to_string(data.join("settings.json"))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            settings["onboarded"] = true.into();
            settings["motion"] = "off".into();
            settings["appearance"] = (*appearance).into();
            std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
            let png = tmp.path().join(format!("luma-{i}-{appearance}.png"));
            let mut cmd = Command::new(&bin);
            if let Some(s) = &stub {
                cmd.env("WAYLAND_DISPLAY", &s.path);
            }
            let out = cmd
                .args(["--snapshot", state, png.to_str().unwrap()])
                .env("POCKETUI_MOCK", "1")
                .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                .env("POCKETUI_LANG", "en")
                .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
                .env("POCKETUI_ES_SYSTEMS", tmp.path().join("es_systems.cfg"))
                .env("POCKETUI_DATA", &data)
                .output()
                .expect("run pocket-ui");
            assert!(out.status.success(), "{state} ({appearance}) failed: {}", String::from_utf8_lossy(&out.stderr));
            lumas[idx] = mean_luma(&png);
            let _ = std::fs::remove_dir_all(&data);
            let _ = std::fs::remove_file(&png);
        }
        let (dark, light) = (lumas[0], lumas[1]);
        assert!(
            light - dark >= 70.0 && light > 130.0 && dark < 110.0,
            "{state}: Appearance Light did not clearly raise rendered luminance (dark={dark:.1}, light={light:.1}, delta={:.1})",
            light - dark
        );
    }
    drop(stub);
}
