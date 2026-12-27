//! Native-size outcomes for escaped bugs. No device or real game core required.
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

fn render(root: &Path, state: &str, size: &str, name: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
        .args(["--snapshot", state]).arg(root.join(format!("{name}.png")))
        .env("WAYLAND_DISPLAY", root.join("wayland"))
        .env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "en")
        .env("POCKETUI_DEVICE", "miniv2").env("POCKETUI_TEXT_SIZE", "normal")
        .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_DATA", root.join("data"))
        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"))
        .env("POCKETUI_VISIBLE_TEXT", root.join("visible.txt"))
        .env("POCKETUI_TEXT_BOXES", root.join("boxes.tsv"))
        .output().unwrap();
    assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    (String::from_utf8(out.stdout).unwrap(), fs::read_to_string(root.join("visible.txt")).unwrap())
}

#[test]
fn pause_at_640_after_provisional_800_paints_and_accepts_navigation_without_raise_timeout() {
    let tmp = tempfile::tempdir().unwrap();
    let _compositor = compositor(tmp.path());
    let (_, visible) = render(tmp.path(), "menu:pocket-core:0:startup-resize", "640x480", "pause");
    assert!(visible.contains("Continue"), "the frame admitted without waiting must contain the usable menu: {visible}");
    assert!(visible.to_lowercase().contains("quit"), "the quit action must also be visible: {visible}");
}

#[test]
fn every_cabinet_shelf_has_a_visible_case_title_showcase_and_hints_at_native_1024() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    let evidence = std::env::var_os("POCKETUI_ESCAPED_EVIDENCE").map(std::path::PathBuf::from);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
    let mut xml = String::from("<systemList>");
    let systems = [("gba", "Game Boy Advance", "gba"), ("gbc", "Game Boy Color", "gbc"),
        ("nes", "Nintendo Entertainment System", "nes"), ("psx", "PlayStation", "bin"),
        ("snes", "Super Nintendo", "sfc")];
    for (id, full, ext) in systems {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("Fixture {id}.{ext}")), "x").unwrap();
        xml += &format!("<system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension></system>", dir.display());
    }
    xml += "</systemList>";
    fs::write(root.join("es_systems.cfg"), xml).unwrap();
    let _compositor = compositor(&root);
    for appearance in ["dark", "light"] {
        fs::write(root.join("data/settings.json"), format!(r#"{{"appearance":"{appearance}","onboarded":true,"motion":"off"}}"#)).unwrap();
        for (index, (id, full, _)) in systems.iter().enumerate() {
            let (stdout, visible) = render(&root, &format!("cabinet:{}", "d".repeat(index)), "1024x768", &format!("{appearance}-{id}"));
            if let Some(dir) = &evidence {
                fs::create_dir_all(dir).unwrap();
                fs::copy(root.join(format!("{appearance}-{id}.png")), dir.join(format!("{appearance}-{id}.png"))).unwrap();
            }
            assert!(visible.contains(full) && visible.contains(&format!("Fixture {id}")), "selected shelf and title: {visible}");
            assert!(visible.contains("Play") && visible.contains("Details"), "usable hints: {visible}");
            let line = stdout.lines().find(|l| l.starts_with("cabinet-outcome ")).expect("painted geometry");
            let field = |name: &str| line.split_whitespace().find_map(|p| p.strip_prefix(&format!("{name}="))).unwrap();
            let nums = |name| field(name).split(',').map(|v| v.parse::<i32>().unwrap()).collect::<Vec<_>>();
            let case = nums("case");
            let shelf = nums("shelf");
            let hints = nums("hints")[0];
            // At 1024x768 the title block lifts 26 px (meta baseline y = 166) and the scene starts at 181.
            assert!(case[0] >= 0 && case[0] + case[2] <= 1024 && case[1] >= 181 && case[1] + case[3] <= shelf[0], "case clear of title and shelf: {line}");
            assert!(case[3] >= 120 && nums("showcase")[0] >= 150 && field("tv") == "true", "a usable showcase, not a tiny chip: {line}");
            assert!(shelf[0] > case[1] && shelf[1] <= hints, "selected case compartment above hints: {line}");
            let faults = fs::read_to_string(root.join("boxes.tsv")).unwrap();
            assert!(faults.is_empty(), "{appearance}/{id}: visible text overlaps or is clipped:\n{faults}");
            let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(root.join(format!("{appearance}-{id}.png"))).unwrap()));
            let reader = decoder.read_info().unwrap();
            assert_eq!((reader.info().width, reader.info().height), (1024, 768), "native panel pixels");
        }
    }
}

#[path = "../src/test_clock.rs"]
mod test_clock;

/// The Cabinet has no Search row: Up on the top shelf opens the search (SELECT does too, and the bar says so). An "UP
/// Search" hint showed only where a fifth hint fitted (cut on 34 of 60 measured bars), so the shelf counter says it: the top
/// shelf reads "▲ Search  1 / 5", whole and clear of the game's name and its line, in every language, text size and screen;
/// the shelves below keep "2 / 5" alone. `POCKETUI_TEST_QUICK` (the merge gate's sample): 640x480 and 1024x768, English,
/// German, French and Japanese.
#[test]
fn the_cabinet_top_shelf_counter_names_search_on_every_screen_size_and_language() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
    let mut xml = String::from("<systemList>");
    for (id, full, ext) in [("gba", "Game Boy Advance", "gba"), ("gbc", "Game Boy Color", "gbc"),
        ("nes", "Nintendo Entertainment System", "nes"), ("psx", "PlayStation", "bin"), ("snes", "Super Nintendo", "sfc")] {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("Fixture {id}.{ext}")), "x").unwrap();
        xml += &format!("<system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension></system>", dir.display());
    }
    xml += "</systemList>";
    fs::write(root.join("es_systems.cfg"), xml).unwrap();
    fs::write(root.join("data/settings.json"), r#"{"appearance":"dark","onboarded":true,"motion":"off"}"#).unwrap();
    let _compositor = compositor(&root);
    let quick = std::env::var_os("POCKETUI_TEST_QUICK").is_some();
    let langs: &[&str] = if quick { &["en", "de", "fr", "ja"] } else { &["en", "de", "es", "pt", "fr", "it", "ko", "zh", "vi", "ja"] };
    let sizes: &[&str] = if quick { &["640x480", "1024x768"] } else { &["640x480", "720x720", "1024x768", "1240x1080", "1920x1080"] };
    for &lang in langs {
        let word = if lang == "en" {
            "Search".to_string()
        } else {
            let table = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/i18n/").to_string() + lang + ".tsv").unwrap();
            table.lines().find_map(|l| l.strip_prefix("Search\t")).expect("Search is translated").to_string()
        };
        for &text_size in &["normal", "large"] {
            for &size in sizes {
                let shot = |state: &str, name: &str| {
                    let out = Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
                        .args(["--snapshot", state]).arg(root.join(format!("{name}.png")))
                        .env("WAYLAND_DISPLAY", root.join("wayland"))
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", lang)
                        .env("POCKETUI_DEVICE", "miniv2").env("POCKETUI_TEXT_SIZE", text_size)
                        .env("POCKETUI_FONTS_DIR", concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts"))
                        .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_DATA", root.join("data"))
                        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"))
                        .env("POCKETUI_VISIBLE_TEXT", root.join("visible.txt"))
                        .env("POCKETUI_TEXT_BOXES", root.join("boxes.tsv"))
                        .env("POCKETUI_NAV_PROBE", root.join("probe.tsv"))
                        .output().unwrap();
                    assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
                    let faults = fs::read_to_string(root.join("boxes.tsv")).unwrap();
                    assert!(faults.is_empty(), "{lang} {text_size} {size} {state}: visible text overlaps or is clipped:\n{faults}");
                    fs::read_to_string(root.join("visible.txt")).unwrap()
                };
                let top = shot("cabinet:", "top");
                // The word is the counter's own (not the hint bar's "SELECT Search"): on the count's line, just
                // left of it, with the drawn "▲" in front of it (native panels, where the record is in screen pixels).
                let read_probe = || -> Vec<([i32; 4], String)> { fs::read_to_string(root.join("probe.tsv")).unwrap().lines().filter_map(|l| {
                    let v: Vec<&str> = l.splitn(5, '\t').collect();
                    let n = |i: usize| v.get(i).and_then(|n| n.parse().ok());
                    Some(([n(0)?, n(1)?, n(2)?, n(3)?], v.get(4)?.to_string()))
                }).collect() };
                let probe = read_probe();
                let name = format!("{lang} {text_size} {size}");
                let count = probe.iter().find(|(_, s)| s == "1 / 5").unwrap_or_else(|| panic!("{name}: no shelf count: {top}")).0;
                let cue = probe.iter().find(|(b, s)| *s == word && b[1] < count[3] && b[3] > count[1])
                    .unwrap_or_else(|| panic!("{name}: no {word:?} on the count's line {count:?}: {probe:?}")).0;
                assert!(cue[2] < count[0] && count[0] - cue[2] < (count[3] - count[1]) * 3, "{name}: {word:?} {cue:?} stands just left of the count {count:?}");
                let (w, h) = size.split_once('x').map(|(w, h)| (w.parse::<i32>().unwrap(), h.parse::<i32>().unwrap())).unwrap();
                if h > 720 {
                    let png = png::Decoder::new(std::io::BufReader::new(fs::File::open(root.join("top.png")).unwrap()));
                    let mut reader = png.read_info().unwrap();
                    let mut buf = vec![0; reader.output_buffer_size()];
                    let info = reader.next_frame(&mut buf).unwrap();
                    let ch = info.color_type.samples();
                    let luma = |x: i32, y: i32| { let i = (y as usize * w as usize + x as usize) * ch; buf[i] as i32 + buf[i + 1] as i32 + buf[i + 2] as i32 };
                    let area: Vec<(i32, i32)> = (cue[0] - 30..cue[0]).flat_map(|x| (cue[1]..cue[3]).map(move |y| (x, y))).collect();
                    let wall = area.iter().map(|&(x, y)| luma(x, y)).min().unwrap();
                    let lit = area.iter().filter(|&&(x, y)| luma(x, y) - wall > 120).count();
                    assert!(lit >= 10, "{name}: no \"▲\" left of {word:?} {cue:?} ({lit} lit pixels)");
                }
                assert!(top.contains("Fixture gba"), "{lang} {text_size} {size}: the game's name stays: {top}");
                let second = shot("cabinet:d", "second");
                // Alone on the count's line: the hint bar's "SELECT Search" (every shelf) is not the counter's word.
                let probe = read_probe();
                let count = probe.iter().find(|(_, s)| s == "2 / 5").unwrap_or_else(|| panic!("{name}: no count on the second shelf: {second}")).0;
                assert!(!probe.iter().any(|(b, s)| *s == word && b[1] < count[3] && b[3] > count[1]), "{name}: the second shelf has its count alone: {second}");
            }
        }
    }
}
