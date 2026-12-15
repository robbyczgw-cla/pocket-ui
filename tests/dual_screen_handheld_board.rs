//! What stands on the Cabinet's top board while a two-screen handheld's lower desk shows the selection's hardware
//! (`App::deck_shows_console`, docs/ANDROID-DUAL-SCREEN.md). A handheld game's handheld stands on the desk below with the
//! game's picture in its own display: the board above shows nothing for it, no TV and no second handheld (a photo of the
//! Retroid Pocket Duo showed a 90s tube TV on the board for a DS game). A home console's game keeps its era TV above, its
//! console below. With one screen nothing changes: the handheld stands on the board in the TV's place.
//!
//! Every handheld system and the home consoles are walked shelf by shelf in the evening, with and without the desk; the
//! board's place is compared pixel for pixel with the same frame where Settings › Look › Cozy extras › TV on the cabinet
//! is off, so no TV, handheld or shadow can stand there unseen by the state. Needs python3 for scripts/wayland-stub.py.
use std::{collections::HashMap, fs, path::Path, process::{Child, Command}, time::Duration};

struct Compositor(Child);
impl Drop for Compositor {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

fn compositor(root: &Path) -> Compositor {
    let socket = root.join("wayland");
    let child = Command::new("python3").args(["-I", concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/wayland-stub.py")])
        .arg(&socket).spawn().unwrap();
    let stub = Compositor(child);
    test_clock::wait_for(|| socket.exists(), Duration::from_secs(2), "Wayland stub listening");
    stub
}

/// Every system whose games bring their handheld to the board (`cabinet_tv::handheld`): (id, name, extension).
const HANDHELDS: [(&str, &str, &str); 13] = [
    ("nds", "Nintendo DS", "nds"), ("3ds", "Nintendo 3DS", "3ds"), ("gb", "Game Boy", "gb"), ("gbc", "Game Boy Color", "gbc"),
    ("gba", "Game Boy Advance", "gba"), ("psp", "PlayStation Portable", "iso"), ("psvita", "PlayStation Vita", "vpk"),
    ("gamegear", "Game Gear", "gg"), ("atarilynx", "Atari Lynx", "lnx"), ("ngpc", "Neo Geo Pocket Color", "ngc"),
    ("wonderswan", "WonderSwan", "ws"), ("pokemini", "Pokemon Mini", "min"), ("j2me", "J2ME", "jar"),
];
/// Home consoles: their era TV stays on the board.
const HOMES: [(&str, &str, &str); 6] = [
    ("snes", "Super Nintendo", "sfc"), ("n64", "Nintendo 64", "z64"), ("psx", "PlayStation", "bin"),
    ("ps2", "PlayStation 2", "iso"), ("megadrive", "Mega Drive", "md"), ("nes", "Nintendo Entertainment System", "nes"),
];
const SIZE: (usize, usize) = (1920, 1080);

fn library(root: &Path) {
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
    let mut xml = String::from("<systemList>");
    for (id, full, ext) in HANDHELDS.iter().chain(HOMES.iter()) {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        for g in 0..2 {
            fs::write(dir.join(format!("Fixture {id} {g}.{ext}")), "x").unwrap();
        }
        xml += &format!("<system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension></system>", dir.display());
    }
    fs::write(root.join("es_systems.cfg"), xml + "</systemList>").unwrap();
}

type Line = HashMap<String, String>;

/// The Cabinet after `keys` (`--snapshot cabinet:<keys>`) at the room's clock `time`: the outcome line after every key and
/// the last frame's pixels. `desk`: a lower output whose deck shows the console; `tv`: Cozy extras › TV on the cabinet.
fn run(root: &Path, id: &str, keys: &str, time: &str, desk: bool, tv: bool) -> (Vec<Line>, Vec<u8>) {
    let data = root.join(format!("data-{id}"));
    fs::create_dir_all(&data).unwrap();
    fs::copy(root.join("data/curator.json"), data.join("curator.json")).unwrap();
    let extras = if tv { "" } else { r#","extras":{"cabinet_tv":false}"# };
    fs::write(data.join("settings.json"), format!(r#"{{"appearance":"dark","onboarded":true{extras}}}"#)).unwrap();
    let png = root.join(format!("shot-{id}.png"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", &format!("cabinet:{keys}")]).arg(&png)
        .env("WAYLAND_DISPLAY", root.join("wayland"))
        .env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "en").env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_ROOM_TIME", time)
        .env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", SIZE.0, SIZE.1)).env("POCKETUI_DATA", &data)
        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"))
        .env("POCKETUI_SNAPSHOT_OUTCOME_EACH", "1")
        .env_remove("POCKETUI_SECOND_OUTPUT");
    if desk {
        cmd.env("POCKETUI_SECOND_OUTPUT", "DSI-2");
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{id}: {}", String::from_utf8_lossy(&out.stderr));
    let lines = String::from_utf8(out.stdout).unwrap().lines().filter(|l| l.starts_with("cabinet-outcome "))
        .map(|l| l.split_whitespace().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
        .collect();
    let mut reader = png::Decoder::new(fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width as usize, info.height as usize), SIZE);
    let bpp = info.color_type.samples();
    let rgb = buf.chunks_exact(bpp).flat_map(|p| p[..3].to_vec()).collect();
    (lines, rgb)
}

fn rect(v: &str) -> Option<(usize, usize, usize, usize)> {
    let n: Vec<i64> = v.split(',').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (n.len() == 4).then(|| (n[0].max(0) as usize, n[1].max(0) as usize, n[2].max(0) as usize, n[3].max(0) as usize))
}

fn is_handheld(system: &str) -> bool {
    HANDHELDS.iter().any(|(id, ..)| *id == system)
}

#[test]
fn a_handheld_game_on_the_lower_desk_leaves_the_board_above_free_and_home_consoles_keep_their_tv() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    library(&root);
    let _compositor = compositor(&root);
    let all = HANDHELDS.len() + HOMES.len();
    // Down every shelf and back up: every system's first game is selected at least once, the walk crossing from home
    // consoles to handhelds and back in one run (a running TV must not stay behind on a handheld's shelf).
    let walk = format!("{}{}", "d".repeat(all + 2), "u".repeat(all + 2));
    // In the evening: the TV's glow is painted only with the TV (`drawn`).
    let (desk, _) = run(&root, "walk-desk", &walk, "21:30", true, true);
    let (alone, _) = run(&root, "walk-alone", &walk, "21:30", false, true);
    assert_eq!(desk.len(), walk.len() + 1, "one outcome a key and the last frame's");
    let mut failures = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let field = |l: &Line, k: &str| l.get(k).cloned().unwrap_or_default();
    for (n, (d, a)) in desk.iter().zip(&alone).enumerate() {
        let system = field(d, "system");
        assert_eq!(system, field(a, "system"), "key {n}: both walks select the same");
        seen.insert(system.clone());
        // The board's places are the frame's, the same on every shelf with or without the desk: nothing moves with the
        // selection (the case out of the shelf, the era lamp, the seasons' pieces keep clear of them).
        for k in ["tv", "place", "console_place", "case_room"] {
            if field(d, k) != field(&desk[0], k) || field(d, k) != field(a, k) {
                failures.push(format!("key {n} {system}: {k} {} with the desk, {} alone, {} at the start", field(d, k), field(a, k), field(&desk[0], k)));
            }
        }
        if !HOMES.iter().any(|(id, ..)| *id == system) && !is_handheld(&system) {
            continue;
        }
        let want = if is_handheld(&system) {
            // Below on the desk: nothing above. Alone: its handheld in the TV's place.
            [("drawn", field(d, "drawn") == "none"), ("handheld", field(d, "handheld") == "false"),
             ("alone drawn", field(a, "drawn") != "none"), ("alone handheld", field(a, "handheld") == "true")]
        } else {
            // The era TV above (no console beside it: that stands below), alone the TV and its console.
            [("drawn", field(d, "drawn") != "none"), ("handheld", field(d, "handheld") == "false"),
             ("console", field(d, "console") == "none"), ("alone drawn", field(a, "drawn") != "none" && field(a, "handheld") == "false")]
        };
        for (what, ok) in want {
            if !ok {
                failures.push(format!("key {n} {system}: {what} (desk: drawn={} handheld={} console={}; alone: drawn={} handheld={})",
                    field(d, "drawn"), field(d, "handheld"), field(d, "console"), field(a, "drawn"), field(a, "handheld")));
            }
        }
    }
    for (id, ..) in HANDHELDS.iter().chain(HOMES.iter()) {
        assert!(seen.contains(*id), "{id}: never selected in the walk ({seen:?})");
    }
    assert!(failures.is_empty(), "{} frames:\n{}", failures.len(), failures.join("\n"));

    // The pixels: each system's frame reached along the walk, with the desk, against the same frame without the TV, by
    // day (after dark the TV extra dims the whole room a little whatever stands on the board, `App::tv_dark`, so the frame
    // without it is lighter everywhere). The board from the console's place to the screen's right edge, from well over
    // the TV down to under the board, where a TV's or a handheld's shadow falls.
    let first = |system: &str| desk.iter().position(|l| field(l, "system") == system).unwrap();
    let place = rect(&field(&desk[0], "place")).expect("the TV's place");
    let left = rect(&field(&desk[0], "console_place")).map_or(place.0, |c| c.0).min(place.0);
    let (top, bottom) = (place.1.saturating_sub(place.3 / 2), (place.1 + place.3 * 3 / 2).min(SIZE.1));
    let mut crossed = 0;
    let systems: Vec<&str> = HANDHELDS.iter().chain(HOMES.iter()).map(|(id, ..)| *id).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().min(4)) {
            let (root, walk, systems, next, results, first) = (&root, &walk, &systems, &next, &results, &first);
            s.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&system) = systems.get(i) else { break };
                let keys = &walk[..first(system) + 1];
                let (_, with) = run(root, &format!("{system}-tv"), keys, "12:00", true, true);
                let (_, without) = run(root, &format!("{system}-no-tv"), keys, "12:00", true, false);
                let diff: Vec<(usize, usize)> = (top..bottom).flat_map(|y| (left..SIZE.0).map(move |x| (x, y)))
                    .filter(|&(x, y)| { let p = (y * SIZE.0 + x) * 3; with[p..p + 3] != without[p..p + 3] }).collect();
                // Where they differ (x0, y0, x1, y1), for the message.
                let bbox = diff.iter().fold(None, |b: Option<(usize, usize, usize, usize)>, &(x, y)| {
                    Some(b.map_or((x, y, x, y), |(x0, y0, x1, y1)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y))))
                });
                results.lock().unwrap().push((system, keys.len(), diff.len(), bbox));
            });
        }
    });
    for (system, keys, changed, bbox) in results.into_inner().unwrap() {
        if is_handheld(system) {
            // Reached past a home console's shelf (its TV on the board) in the same run: nothing of that TV stays.
            if desk[..keys - 1].iter().any(|l| HOMES.iter().any(|(id, ..)| field(l, "system") == *id)) {
                crossed += 1;
            }
            assert_eq!(changed, 0, "{system} with the desk: {changed} pixels of a TV or handheld on the board above, in {bbox:?} (board {left}..{}, {top}..{bottom})", SIZE.0);
        } else {
            assert!(changed > 5000, "{system} with the desk: its TV is gone from the board ({changed} pixels)");
        }
    }
    assert!(crossed > 0, "no handheld's frame came after a home console's in one run");
}

#[path = "../src/test_clock.rs"]
mod test_clock;
