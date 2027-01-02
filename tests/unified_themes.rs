//! End-to-end verification of the unified 16-theme list across Barlow and Retro:
//! 1. `Style` sits directly above `Theme` in `Settings › Look` with clean text fit across
//!    Normal/Large text, Barlow/Retro (Departure & Pixelify), EN/DE, and 640x480 / 720x720 / 1280x720.
//! 2. Newly unified palettes render their real pixels: `Pea` in Barlow, `Indigo Cube` in Retro,
//!    and `Firefly` in both Barlow and Retro.
//! 3. Legacy `settings.json` files (`"warm"` in Barlow, `"warm"` + `"retro_colours": "pea"` in Retro,
//!    and unified `"colours": "indigo-cube"` in Retro) migrate cleanly in the real binary.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

struct WaylandStub {
    child: std::process::Child,
    sock: PathBuf,
}

impl WaylandStub {
    fn start(dir: &Path) -> Option<Self> {
        if !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())) {
            return None;
        }
        let sock = dir.join("wl");
        let child = Command::new("python3")
            .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), sock.to_str().unwrap()])
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !sock.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(sock.exists(), "wayland-stub.py did not create socket");
        Some(Self { child, sock })
    }
}

impl Drop for WaylandStub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn make_fixture(dir: &Path) {
    let snes = dir.join("roms/snes");
    std::fs::create_dir_all(&snes).unwrap();
    std::fs::write(snes.join("Chrono Trigger (USA).sfc"), b"x").unwrap();
    std::fs::write(snes.join("Super Metroid (USA).sfc"), b"x").unwrap();
    let cfg = dir.join("es_systems.cfg");
    std::fs::write(
        &cfg,
        format!(
            "<systemList><system><name>snes</name><fullname>Super Nintendo</fullname><path>{}</path><extension>.sfc</extension></system></systemList>",
            snes.display()
        ),
    )
    .unwrap();
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), r#"{"theme":"shelf","onboarded":true,"appearance":"dark"}"#).unwrap();
}

struct Shot {
    rgb: Vec<u8>,
    visible: String,
    boxes: String,
}

fn render(dir: &Path, data: &Path, wl: Option<&Path>, state: &str, tag: &str, env: &[(&str, &str)]) -> Shot {
    let png = dir.join(format!("{tag}.png"));
    let vis = dir.join(format!("{tag}.vis"));
    let boxes = dir.join(format!("{tag}.boxes"));
    let bin = env!("CARGO_BIN_EXE_pocket-ui");
    let mut cmd = Command::new(bin);
    cmd.args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_SOUND_QUANTUM", "0")
        .env("POCKETUI_DATA", data)
        .env("POCKETUI_ES_SYSTEMS", dir.join("es_systems.cfg"))
        .env("POCKETUI_VISIBLE_TEXT", &vis)
        .env("POCKETUI_TEXT_BOXES", &boxes);
    if let Some(wl) = wl {
        cmd.env("WAYLAND_DISPLAY", wl);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "snapshot {tag} ({state}) failed: {}", String::from_utf8_lossy(&out.stderr));

    let file = std::fs::File::open(&png).unwrap();
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());

    Shot {
        rgb: buf,
        visible: std::fs::read_to_string(&vis).unwrap_or_default(),
        boxes: std::fs::read_to_string(&boxes).unwrap_or_default(),
    }
}

fn box_faults(boxes: &str) -> Vec<&str> {
    boxes.lines().filter(|l| l.starts_with(['E', 'O', 'V', 'W', 'T'])).collect()
}

#[test]
fn look_style_above_theme_fits_cleanly_and_renders_unified_palettes() {
    let tmp = tempfile::tempdir().unwrap();
    make_fixture(tmp.path());
    let stub = WaylandStub::start(tmp.path());
    let wl = stub.as_ref().map(|s| s.sock.as_path());
    let data = tmp.path().join("data");

    // 1. Style (row 2) above Theme (row 3), clean text fit across sizes, styles, fonts and EN/DE.
    let fit_matrix = [
        ("fit-retro-express-640-de", "settings:1:3", "640x480", "large", "de", "night-express", "departure", "night-express", "Nachtexpress"),
        ("fit-barlow-express-640-en", "settings:1:3", "640x480", "large", "en", "off", "departure", "night-express", "Night Express"),
        ("fit-barlow-640-en", "settings:1:3", "640x480", "normal", "en", "off", "departure", "pea", "Pea"),
        ("fit-barlow-720-de", "settings:1:3", "720x720", "large", "de", "off", "departure", "firefly", "Glühwürmchen"),
        ("fit-retro-dep-720-de", "settings:1:3", "720x720", "large", "de", "indigo-cube", "departure", "indigo-cube", "Indigo Cube"),
        ("fit-retro-pix-1280-en", "settings:1:2", "1280x720", "large", "en", "firefly", "pixelify", "firefly", "Firefly"),
    ];
    for (tag, state, size, text_size, lang, retro, letters, colours, expect_theme) in fit_matrix {
        let shot = render(
            tmp.path(),
            &data,
            wl,
            state,
            tag,
            &[
                ("POCKETUI_SNAPSHOT_SIZE", size),
                ("POCKETUI_TEXT_SIZE", text_size),
                ("POCKETUI_LANG", lang),
                ("POCKETUI_COLOURS", colours),
                ("POCKETUI_RETRO", retro),
                ("POCKETUI_RETRO_LETTERS", letters),
            ],
        );
        let faults = box_faults(&shot.boxes);
        assert!(faults.is_empty(), "{tag}: text-fit faults: {faults:?}");
        assert!(shot.visible.contains(expect_theme), "{tag}: expected theme {expect_theme:?} in visible text:\n{}", shot.visible);
        let style_word = if lang == "de" { "Stil" } else { "Style" };
        let theme_word = if lang == "de" { "Design" } else { "Theme" };
        let style_pos = shot.visible.find(style_word).unwrap_or_else(|| panic!("{tag}: missing {style_word:?}"));
        let theme_pos = shot.visible.find(theme_word).unwrap_or_else(|| panic!("{tag}: missing {theme_word:?}"));
        assert!(style_pos < theme_pos, "{tag}: Style must appear above Theme in visible text:\n{}", shot.visible);
    }

    // 2. Real pixel checks: Barlow Pea dark void (0x182010), Retro Indigo Cube dark void (0x15103a),
    //    and Firefly in both Barlow and Retro (0x19152e).
    let pixel_cases = [
        ("px-barlow-pea", "off", "pea", [0x18u8, 0x20, 0x10]),
        ("px-retro-indigo", "indigo-cube", "indigo-cube", [0x15, 0x10, 0x3a]),
        ("px-barlow-firefly", "off", "firefly", [0x19, 0x15, 0x2e]),
        ("px-retro-firefly", "firefly", "firefly", [0x19, 0x15, 0x2e]),
    ];
    for (tag, retro, colours, want_rgb) in pixel_cases {
        let shot = render(
            tmp.path(),
            &data,
            wl,
            "settings:1:3",
            tag,
            &[
                ("POCKETUI_SNAPSHOT_SIZE", "640x480"),
                ("POCKETUI_COLOURS", colours),
                ("POCKETUI_RETRO", retro),
            ],
        );
        assert_eq!(&shot.rgb[0..3], &want_rgb, "{tag}: top-left void pixel mismatch");
    }

    // 3. Real settings.json migration in the binary (no POCKETUI_COLOURS / POCKETUI_RETRO overrides).
    let migration_cases = [
        ("mig-barlow-warm", r#"{"theme":"shelf","onboarded":true,"font":"barlow","colours":"warm","retro_colours":"pea"}"#, "Cocoa", [0x00u8, 0x00, 0x00]),
        ("mig-retro-pea", r#"{"theme":"shelf","onboarded":true,"font":"retro","colours":"warm","retro_colours":"pea"}"#, "Pea", [0x18, 0x20, 0x10]),
        ("mig-retro-indigo", r#"{"theme":"shelf","onboarded":true,"font":"retro","colours":"indigo-cube"}"#, "Indigo Cube", [0x15, 0x10, 0x3a]),
    ];
    for (tag, json, expect_label, want_rgb) in migration_cases {
        let d = tmp.path().join(tag);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), json).unwrap();
        let shot = render(
            tmp.path(),
            &d,
            wl,
            "settings:1:3",
            tag,
            &[("POCKETUI_SNAPSHOT_SIZE", "640x480"), ("POCKETUI_LANG", "en")],
        );
        assert!(shot.visible.contains(expect_label), "{tag}: expected {expect_label:?} in:\n{}", shot.visible);
        assert_eq!(&shot.rgb[0..3], &want_rgb, "{tag}: void pixel mismatch for migrated settings.json");
    }
}

/// Find the complete engine and tender from the window artwork anywhere on the
/// screen. No assumption about where a case, the curtains or the TV stand.
fn engine_visible(shot: &Shot, view: &[u8], nose: usize, rail: usize, width: usize, scale: usize) -> bool {
    let art = pocket_ui::system_art::decode(view).unwrap();
    let mut rows = Vec::new();
    for y in rail - 14..rail {
        let mut row = Vec::new();
        for x in nose - 28..nose {
            let pixel = art.px[y * art.w as usize + x].to_be_bytes();
            for _ in 0..scale {
                row.extend_from_slice(&pixel[1..]);
            }
        }
        rows.push(row);
    }
    let stride = width * 3;
    let end = shot.rgb.len() - (rows.len() * scale - 1) * stride - rows[0].len();
    (0..=end).step_by(3).any(|start| {
        start % stride + rows[0].len() <= stride
            && rows.iter().enumerate().all(|(i, row)| {
                (0..scale).all(|j| {
                    let at = start + (i * scale + j) * stride;
                    shot.rgb[at..at + row.len()] == *row
                })
            })
    })
}

#[test]
fn night_express_keeps_the_engine_clear_in_both_styles_and_when_undecorated() {
    let tmp = tempfile::tempdir().unwrap();
    make_fixture(tmp.path());
    let stub = WaylandStub::start(tmp.path());
    let wl = stub.as_ref().map(|s| s.sock.as_path());
    let data = tmp.path().join("data");
    let snes = tmp.path().join("roms/snes");
    for i in 0..24 {
        std::fs::write(snes.join(format!("Station {i:02}.sfc")), b"x").unwrap();
    }
    let night = include_bytes!("../assets/media/room/express/night-640.png");
    let day = include_bytes!("../assets/media/room/express/day-640.png");
    for (mode, style, view) in [("dark", "retro", night.as_slice()), ("light", "barlow", day.as_slice())] {
        let shot = |look: &str, state: &str, deco| {
            let settings = serde_json::json!({"theme":look,"colours":"night-express","font":style,"appearance":mode,
                "seasons":"off","onboarded":true, "extras":{"decorations":deco,"time_of_day_light":false,"evening_tv_glow":false}});
            std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
            let tag = format!("express-{look}-{mode}-{deco}-{}", state.split(':').next().unwrap());
            let shot = render(
                tmp.path(),
                &data,
                wl,
                state,
                &tag,
                &[
                    ("POCKETUI_SNAPSHOT_SIZE", "640x480"),
                    ("POCKETUI_TEXT_SIZE", "large"),
                    ("POCKETUI_MOCK_NOW", "1796501100"),
                    ("POCKETUI_LANG", "en"),
                ],
            );
            assert!(
                engine_visible(&shot, view, 221, 23, 640, 2),
                "{tag}: part of the locomotive is hidden"
            );
            shot
        };
        let on = shot("cabinet", "shelf:snes:cabinet:games:19", true);
        let off = shot("cabinet", "shelf:snes:cabinet:games:19", false);
        assert!(
            on.rgb.iter().zip(&off.rgb).filter(|(a, b)| a != b).count() > 1000,
            "{mode}: lamp did not disappear"
        );
        let shelf = shot("shelf", "shelf:snes:shelf:games:0", true);
        assert!(shelf.visible.contains("Chrono Trigger"), "{}", shelf.visible);
        // The selected spine starts at x=36. The panel just to its left
        // must continue into the gap below it, down to the board.
        for y in 410..420 {
            let row = &shelf.rgb[y * 640 * 3..][..640 * 3];
            assert_eq!(row[20 * 3..21 * 3], row[48 * 3..49 * 3], "{mode}: page colour under the lifted spine at {y}");
        }
        let desk = shot("cabinet", "second:game:snes:chrono:device=rgdsplus", true);
        assert!(desk.visible.contains("Chrono Trigger"), "{}", desk.visible);
    }
}

#[test]
fn night_express_and_both_arrows_fit_the_selected_theme_row_in_every_language() {
    use pocket_ui::i18n::{tr_in, Lang};

    let tmp = tempfile::tempdir().unwrap();
    make_fixture(tmp.path());
    let stub = WaylandStub::start(tmp.path());
    let wl = stub.as_ref().map(|s| s.sock.as_path());
    let data = tmp.path().join("data");
    for lang in Lang::ALL {
        let shot = render(
            tmp.path(),
            &data,
            wl,
            "settings:1:3",
            &format!("express-{}", lang.code()),
            &[
                ("POCKETUI_SNAPSHOT_SIZE", "640x480"),
                ("POCKETUI_TEXT_SIZE", "large"),
                ("POCKETUI_LANG", lang.code()),
                ("POCKETUI_COLOURS", "night-express"),
                ("POCKETUI_RETRO", "night-express"),
                ("POCKETUI_RETRO_LETTERS", "departure"),
            ],
        );
        // The footer also names the theme. Only the selected row has arrows.
        let name = tr_in(lang, "Night Express");
        let text = shot.visible.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains(&format!("‹ {name} ›")), "{lang:?}: {text}");
    }
}
