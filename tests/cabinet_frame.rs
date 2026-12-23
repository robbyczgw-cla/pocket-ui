//! The Cabinet's frame stands still (the hand test 16.11.2026 on the Mini V2: it jumped around):
//! walking from shelf to shelf, the top board and the TV's place on it are the same on every shelf, at every look size;
//! only the shelves move. A handheld system's game shows on its handheld in the TV's place, the others on the TV.
//! Each frame clears its page once (a second clear was a millisecond a frame on the Brick).
use std::{fs, path::Path, process::{Child, Command}, time::Duration};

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

/// The painted geometry after `keys` (`cabinet_snapshot_outcome`): the line's fields by name.
fn outcome(root: &Path, keys: &str, size: &str) -> std::collections::HashMap<String, String> {
    outcome_on(root, keys, "miniv2", Some(size), false)
}

/// `outcome` as `device` shows it, at its own screen's size where `size` is None; `open`: the recent games' cases stand
/// open, their game out of their right side (`POCKETUI_SNAPSHOT_FROZEN=all`, the data folder `library` made for it).
fn outcome_on(root: &Path, keys: &str, device: &str, size: Option<&str>, open: bool) -> std::collections::HashMap<String, String> {
    let size = size.unwrap_or(device);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", &format!("cabinet:{keys}")]).arg(root.join(format!("shot-{device}-{size}-{}-{}.png", keys.len(), open as u8)))
        .env("WAYLAND_DISPLAY", root.join("wayland"))
        .env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_PNG", "0")
        .env("POCKETUI_DEVICE", device).env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_DATA", root.join(if open { "data-open" } else { "data" }))
        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"));
    if size != device {
        cmd.env("POCKETUI_SNAPSHOT_SIZE", size);
    } else {
        cmd.env_remove("POCKETUI_SNAPSHOT_SIZE");
    }
    if open {
        cmd.env("POCKETUI_SNAPSHOT_FROZEN", "all");
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{size} {keys}: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let line = stdout.lines().find(|l| l.starts_with("cabinet-outcome ")).unwrap_or_else(|| panic!("{size} {keys}: no geometry: {stdout}"));
    line.split_whitespace().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn the_top_board_and_the_tvs_place_are_the_same_on_every_shelf_and_handhelds_show_their_handheld() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
    fs::write(root.join("data/settings.json"), r#"{"appearance":"dark","onboarded":true}"#).unwrap();
    // Short and tall shelves, carts, discs, boxes, the PSP's UMD and the DS's card box: (system, name, extension, handheld).
    let systems = [
        ("gb", "Game Boy", "gb", true), ("gba", "Game Boy Advance", "gba", true), ("nds", "Nintendo DS", "nds", true),
        ("nes", "Nintendo Entertainment System", "nes", false), ("ps2", "PlayStation 2", "iso", false),
        ("psp", "PlayStation Portable", "cso", true), ("psx", "PlayStation", "bin", false), ("snes", "Super Nintendo", "sfc", false),
        ("gamegear", "Game Gear", "gg", true), ("arcade", "Arcade", "zip", false),
    ];
    let mut xml = String::from("<systemList>");
    for (id, full, ext, _) in systems {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("Fixture {id}.{ext}")), "x").unwrap();
        xml += &format!("<system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension></system>", dir.display());
    }
    fs::write(root.join("es_systems.cfg"), xml + "</systemList>").unwrap();
    let _compositor = compositor(&root);
    // The looks' sizes: the H700's 640 x 480 (laid out at twice its size), the Brick, the Mini V2, the Smart Pro, a TV.
    let sizes = ["640x480", "1024x768", "1240x1080", "1280x720", "1920x1080"];
    let jobs: Vec<(&str, usize)> = sizes.iter().flat_map(|&size| (0..systems.len()).map(move |k| (size, k))).collect();
    let mut results: Vec<std::collections::HashMap<String, String>> = Vec::with_capacity(jobs.len());
    for chunk in jobs.chunks(4) {
        let root_ref = &root;
        std::thread::scope(|s| {
            let handles: Vec<_> = chunk.iter().map(|&(size, k)| s.spawn(move || outcome(root_ref, &"d".repeat(k), size))).collect();
            for h in handles {
                results.push(h.join().unwrap());
            }
        });
    }
    let mut by_size = results.into_iter();
    let mut handhelds = Vec::new();
    for size in sizes {
        let mut first: Option<(String, String)> = None;
        // The systems stand in the library's order (by name); each shelf's own system says which preview it gets.
        for k in 0..systems.len() {
            let f = by_size.next().unwrap();
            let frame = (f["board"].clone(), f["place"].clone());
            assert_ne!(frame.1, "none", "{size}, shelf {k}: the TV (or handheld) is there");
            // Dense 1080-line screens: the TV half a template pixel over the next whole one (chosen 01.12.2026: 4.5 on the
            // RG556 and the Pocket 5; the Mini V2's 3.5, a step back so the console beside it leaves the case its room).
            let want = match size { "1920x1080" => Some((365, 320)), "1240x1080" => Some((284, 249)), _ => None };
            if let Some((tw, th)) = want {
                let p: Vec<i32> = frame.1.split(',').map(|n| n.parse().unwrap()).collect();
                assert_eq!((p[2], p[3]), (tw, th), "{size}, shelf {k}: the TV's size");
            }
            // The page is cleared once a frame: the Cabinet clears and paints all of it itself, and Home's clear before it
            // cost the Brick a millisecond a frame for nothing (docs/TRIMUI-BRICK.md).
            let (cleared, page) = f["cleared"].split_once('/').unwrap();
            let (cleared, page) = (cleared.parse::<u64>().unwrap(), page.parse::<u64>().unwrap());
            assert!(cleared <= page, "{size}, shelf {k}: the frame cleared {cleared} pixels, the page has {page}: cleared twice");
            match &first {
                None => first = Some(frame),
                Some(first) => assert_eq!(&frame, first, "{size}, shelf {k}: the top board or the TV's place moved"),
            }
            // Which preview: a handheld for the handheld systems, the TV for the others (the Mini V2's size).
            if size == "1240x1080" && f["handheld"] == "true" {
                handhelds.push(k);
            }
        }
    }
    let want = systems.iter().filter(|s| s.3).count();
    assert_eq!(handhelds.len(), want, "one handheld per handheld system: shelves {handhelds:?}");
}

/// A library of `games` games each of `systems` (id, full name, extension) under `root`, with the settings a test needs;
/// and a second data folder (`data-open`) where each system's last game was played, for its case to stand open (its
/// Continue shelf comes first).
fn library(root: &Path, systems: &[(&str, &str, &str)], games: usize) {
    let mut recents = Vec::new();
    let mut xml = String::from("<systemList>");
    for (id, full, ext) in systems {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        for g in 0..games {
            fs::write(dir.join(format!("Fixture {id} {g:02}.{ext}")), "x").unwrap();
        }
        let last = dir.join(format!("Fixture {id} {:02}.{ext}", games - 1));
        recents.push(format!(r#"{{"system":"{id}","name":"Fixture {id} {:02}","path":"{}","last_played":{},"play_secs":60}}"#,
            games - 1, last.display(), 1_700_000_000 - recents.len() as u64));
        xml += &format!("<system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension></system>", dir.display());
    }
    fs::write(root.join("es_systems.cfg"), xml + "</systemList>").unwrap();
    for data in ["data", "data-open"] {
        fs::create_dir_all(root.join(data)).unwrap();
        fs::write(root.join(data).join("curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
        fs::write(root.join(data).join("settings.json"), r#"{"appearance":"light","onboarded":true}"#).unwrap();
    }
    fs::write(root.join("data-open/recents.json"), format!("[{}]", recents.join(","))).unwrap();
}

/// The RG Rotate's and the RG CubeXX's 720x720 square (laid out at 1440x1440; on the Rotate:
/// the TV could be larger: a TV of 180x158 of the panel beside the Mega Drive box with half the showcase empty).
/// Where no console fits beside it (a SNES box in the library, the widest case), its TV stands 7 template pixels, 497 of
/// the 1440 lines (it had 316, a quarter of the width), and a handheld game's handheld in its place 6, a box of 486x426
/// (the TV seven, the handhelds six); where the console fits beside the old TV, it stays, and the TV at least as big as before (316). The same place on every
/// shelf, never up in the title block (a library of short boxes), and the case out of a full shelf, its rightmost game
/// selected, keeps 64 px clear of the TV (28 elsewhere; open, its game out beside it, 60: the game's reach is an estimate)
/// and 28 of the console (open 24).
#[test]
fn on_the_720_square_the_tv_is_bigger_and_the_rightmost_case_keeps_clear_of_it() {
    let rect = |v: &str| -> Option<Vec<i32>> { (v != "none").then(|| v.split(',').map(|n| n.parse().unwrap()).collect()) };
    const GAMES: usize = 40;
    // A handheld, the Mega Drive's tall box, a disc case and the SNES box, its cartridge out beside it.
    let wide = [("gba", "Game Boy Advance", "gba"), ("megadrive", "Mega Drive", "md"), ("psx", "PlayStation", "bin"), ("snes", "Super Nintendo", "sfc")];
    // Without the SNES box the Mega Drive's console stands beside the TV.
    let narrow = [("megadrive", "Mega Drive", "md"), ("psx", "PlayStation", "bin")];
    // Short boxes only: the showcase is taller than the room under the title block, the TV stays under it.
    let short = [("n64", "Nintendo 64", "z64"), ("snes", "Super Nintendo", "sfc")];
    for (lib, console, least) in [(&wide[..], Some(false), 497), (&narrow[..], Some(true), 316), (&short[..], None, 316)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_owned();
        library(&root, lib, GAMES);
        let _compositor = compositor(&root);
        let last = |d: usize| "d".repeat(d) + &"r".repeat(GAMES - 1);
        let mut jobs: Vec<(&str, usize, String, bool)> = Vec::new();
        for device in ["rgrotate", "rgcubexx"] {
            for k in 0..lib.len() {
                for (keys, open) in [("d".repeat(k), false), (last(k), false), (last(k + 1), true)] {
                    jobs.push((device, k, keys, open));
                }
            }
        }
        let mut outcomes: Vec<std::collections::HashMap<String, String>> = Vec::with_capacity(jobs.len());
        for chunk in jobs.chunks(4) {
            let root_ref = &root;
            std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|(device, _, keys, open)| {
                        let (device, keys, open) = (*device, keys.as_str(), *open);
                        s.spawn(move || outcome_on(root_ref, keys, device, None, open))
                    })
                    .collect();
                for h in handles {
                    outcomes.push(h.join().unwrap());
                }
            });
        }
        let mut by_job = jobs.into_iter().zip(outcomes);
        for _device in ["rgrotate", "rgcubexx"] {
            // Per data folder: the open one's Continue shelf makes the cabinet taller.
            let mut first: [Option<Vec<i32>>; 2] = [None, None];
            for _ in 0..lib.len() * 3 {
                let ((device, k, keys, open), f) = by_job.next().unwrap();
                let what = format!("{device}, {}, keys {keys}, open {open}", lib[k].0);
                let place = rect(&f["place"]).unwrap_or_else(|| panic!("{what}: no TV"));
                assert!(place[3] >= least, "{what}: the TV {place:?} under {least} lines");
                match &first[open as usize] {
                    None => first[open as usize] = Some(place.clone()),
                    Some(p) => assert_eq!(&place, p, "{what}: the TV's place moved"),
                }
                let cn = rect(&f["console_place"]);
                if let Some(console) = console {
                    assert_eq!(cn.is_some(), console, "{what}: the console's place {cn:?}");
                }
                // Under the title block and the shelf's position (the scene's top, 214 of 1440 lines).
                assert!(place[1] >= 214, "{what}: the TV {place:?} up in the title block");
                // The GBA's handheld in the TV's place, painted within it; the others' TV.
                assert_eq!(f["handheld"] == "true", lib[k].0 == "gba", "{what}: handheld={}", f["handheld"]);
                let drawn = rect(&f["drawn"]).unwrap_or_else(|| panic!("{what}: nothing painted in the TV's place"));
                assert!(drawn[0] >= place[0] && drawn[0] + drawn[2] <= place[0] + place[2], "{what}: painted {drawn:?} out of the place {place:?}");
                if f["handheld"] == "true" && least == 497 {
                    // A template pixel smaller than the TV: the GBA, wider than tall, fills the box's width.
                    assert!(drawn[2] <= 486 && drawn[3] <= 426 && drawn[2] >= 440, "{what}: the handheld {drawn:?} not in the 486x426 box");
                }
                let case = rect(&f["case"]).unwrap();
                assert_eq!(f["ajar"] != "none", open, "{what}: the case open? ajar={}", f["ajar"]);
                let right = rect(&f["ajar"]).map_or(case[0] + case[2], |a| (a[0] + a[2]).max(case[0] + case[2]));
                // An open case's game keeps clear by its estimated reach (`ajar_reach`), drawn a few pixels further.
                let clear = if open { 60 } else { 64 };
                assert!(place[0] - right >= clear, "{what}: the case {case:?} (ajar {}) {} px from the TV {place:?}", f["ajar"], place[0] - right);
                if let Some(cn) = cn {
                    assert!(cn[0] - right >= clear - 36, "{what}: the case {case:?} {} px from the console {cn:?}", cn[0] - right);
                }
                assert!(place[1] > 0 && place[1] + place[3] <= f["board"].parse::<i32>().unwrap(), "{what}: the TV {place:?} over the board");
            }
        }
    }
}

#[test]
fn shape_shadow_and_mask_blending_match_reference_and_stay_within_picture_budget() {
    use pocket_ui::cabinet_art::{blit, Pic, ShapeShadow};
    use pocket_ui::gfx::{mix, mix_each, mix_run, Canvas};
    // Verify SIMD mask/mix paths bit-for-bit across uniform, all-nonzero, and zero-preserving coverage patterns.
    let base: Vec<u32> = (0..32u32).map(|i| 0xff00_0000 | (i * 8) << 16 | (255 - i * 8) << 8 | (i * 19 & 0xff)).collect();
    for color in [0x0000_0000u32, 0x00ab_cdefu32, 0x00ff_ffffu32] {
        for t in [0u32, 1, 17, 114, 128, 254, 255] {
            let mut got = base.clone();
            mix_run(&mut got, color, t);
            for (&g, &a) in got.iter().zip(&base) {
                assert_eq!(g, mix(a, color, t), "mix_run {a:08x} -> {color:06x} by {t}");
            }
        }
        let all_nz: Vec<u8> = (0..32u8).map(|i| 1 + (i.wrapping_mul(7) % 254)).collect();
        let mut got = base.clone();
        mix_each(&mut got, color, &all_nz);
        for ((&g, &a), &k) in got.iter().zip(&base).zip(&all_nz) {
            assert_eq!(g, mix(a, color, k as u32), "mix_each {a:08x} -> {color:06x} by {k}");
        }
        let mixed: [u8; 32] = [
            0, 0, 0, 0, 0, 0, 0, 0,
            114, 114, 114, 114, 114, 114, 114, 114,
            1, 17, 64, 128, 192, 240, 254, 255,
            0, 1, 0, 128, 0, 255, 17, 0,
        ];
        let mut buf = base.clone();
        Canvas::new(&mut buf, 32, 1).mask_screen(0, 0, 32, 1, &mixed, color);
        for (i, ((&g, &a), &k)) in buf.iter().zip(&base).zip(&mixed).enumerate() {
            let want = if k == 0 { a } else { mix(a, color, k as u32) };
            assert_eq!(g, want, "mask_screen col {i} color {color:06x} cov {k}");
        }
    }
    if cfg!(debug_assertions) {
        return;
    }
    let (w, h) = (240i32, 330i32);
    let px = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let corner = (x < 9 || x >= w - 9) && (y < 9 || y >= h - 9) && (x.min(w - 1 - x) + y.min(h - 1 - y) < 9);
            let hole = x > w / 3 && x < w / 2 && y > h / 2 && y < h / 2 + 7;
            if corner || hole { 0 } else { 0xff00_0000 | (i as u32).wrapping_mul(2_654_435_761) >> 8 & 0xff_ffff }
        })
        .collect();
    let pic = Pic::of(w, h, px);
    let shadow = ShapeShadow::of(&pic, 6, 8, 14);
    let (pw, ph) = (640u32, 480u32);
    let mut buf = vec![0x30_2418u32; (pw * ph) as usize];
    let measure = |buf: &mut [u32], paint: &mut dyn FnMut(&mut Canvas)| {
        let t0 = pocket_ui::run_ahead::thread_cpu_ms();
        for _ in 0..8 {
            let mut c = Canvas::screen(buf, (pw, ph), 2);
            paint(&mut c);
        }
        (pocket_ui::run_ahead::thread_cpu_ms() - t0) * 1000.0 / 8.0
    };
    {
        let mut c = Canvas::screen(&mut buf, (pw, ph), 2);
        blit(&mut c, &pic, 901, 301, 256, (0, 960));
        shadow.paint(&mut c, 901, 301, 0.45, (0, 960));
    }
    let (mut pic_us, mut shadow_us) = (f64::MAX, f64::MAX);
    for _ in 0..15 {
        pic_us = pic_us.min(measure(&mut buf, &mut |c| blit(c, &pic, 901, 301, 256, (0, 960))));
        shadow_us = shadow_us.min(measure(&mut buf, &mut |c| shadow.paint(c, 901, 301, 0.45, (0, 960))));
    }
    println!("x86/host shadow {shadow_us:.1} us ({:.2}x its picture), picture {pic_us:.1} us", shadow_us / pic_us);
    assert!(shadow_us <= pic_us * 3.0, "the shadow {shadow_us:.1} us, its picture {pic_us:.1} us: {:.2}x", shadow_us / pic_us);
}

#[path = "../src/test_clock.rs"]
mod test_clock;
