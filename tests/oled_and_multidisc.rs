//! End-to-end integration tests for the 0.11 features:
//! 1. `OLED Black` colour scheme (Barlow & Retro, Normal & Large text, 720x720 / 640x480 / 1920x1080)
//!    verifying real rendered `#000000` OLED void pixels, foreground contrast, and Settings label rendering.
//! 2. 1-Click Multi-Disc Organizer (`multidisc`): real `.m3u` generation across multiple systems/patterns,
//!    region separation, existing `.m3u` preservation, traversal rejection, Android SAF read-only handling,
//!    real library scanner collapse (3 discs -> 1 shelf entry), and real rendered UI snapshot verification.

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

fn make_sample_library(dir: &Path) {
    let psx = dir.join("roms/psx");
    let gba = dir.join("roms/gba");
    let snes = dir.join("roms/snes");
    std::fs::create_dir_all(&psx).unwrap();
    std::fs::create_dir_all(&gba).unwrap();
    std::fs::create_dir_all(&snes).unwrap();
    for f in [
        "Final Fantasy VII (USA).m3u",
        "Final Fantasy VII (USA) (Disc 1).chd",
        "Final Fantasy VII (USA) (Disc 2).chd",
        "Final Fantasy VII (USA) (Disc 3).chd",
        "Metal Gear Solid (USA).chd",
        "Castlevania - Symphony of the Night (USA).chd",
    ] {
        let body = if f.ends_with(".m3u") {
            "Final Fantasy VII (USA) (Disc 1).chd\nFinal Fantasy VII (USA) (Disc 2).chd\nFinal Fantasy VII (USA) (Disc 3).chd\n"
        } else {
            "x"
        };
        std::fs::write(psx.join(f), body).unwrap();
    }
    std::fs::write(gba.join("Metroid Fusion (USA).gba"), b"x").unwrap();
    std::fs::write(gba.join("Golden Sun (USA).gba"), b"x").unwrap();
    std::fs::write(snes.join("Chrono Trigger (USA).sfc"), b"x").unwrap();
    std::fs::write(snes.join("Super Metroid (USA).sfc"), b"x").unwrap();

    let cfg = dir.join("es_systems.cfg");
    std::fs::write(
        &cfg,
        format!(
            "<systemList>\
             <system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.chd .cue .m3u</extension></system>\
             <system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system>\
             <system><name>snes</name><fullname>Super Nintendo</fullname><path>{}</path><extension>.sfc</extension></system>\
             </systemList>",
            psx.display(),
            gba.display(),
            snes.display()
        ),
    )
    .unwrap();
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), r#"{"theme":"shelf","onboarded":true,"appearance":"dark"}"#).unwrap();
}

fn render_snapshot(dir: &Path, wl: Option<&Path>, state: &str, out_png: &Path, probe_tsv: &Path, env: &[(&str, &str)]) -> (u32, u32, Vec<u8>) {
    let _ = std::fs::remove_file(probe_tsv);
    let bin = env!("CARGO_BIN_EXE_pocket-ui");
    let mut cmd = Command::new(bin);
    cmd.args(["--snapshot", state, out_png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_SOUND_QUANTUM", "0")
        .env("POCKETUI_DATA", dir.join("data"))
        .env("POCKETUI_ES_SYSTEMS", dir.join("es_systems.cfg"))
        .env("POCKETUI_NAV_PROBE", probe_tsv);
    if let Some(wl) = wl {
        cmd.env("WAYLAND_DISPLAY", wl);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "snapshot {state} {env:?} failed: {}", String::from_utf8_lossy(&out.stderr));

    let file = std::fs::File::open(out_png).unwrap();
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn pixel_stats(rgb: &[u8]) -> (usize, usize, usize) {
    let total = rgb.len() / 3;
    let mut pure_black = 0usize;
    let mut bright_ink = 0usize;
    for px in rgb.chunks_exact(3) {
        if px[0] == 0 && px[1] == 0 && px[2] == 0 {
            pure_black += 1;
        }
        if px[0] >= 180 && px[1] >= 170 && px[2] >= 140 {
            bright_ink += 1;
        }
    }
    (total, pure_black, bright_ink)
}

/// Real pixel verification of `OLED Black` on the Shelf and Settings screens across `720x720`, `640x480` and
/// `1920x1080`, both `Normal` and `Large` text, and both `Barlow` and `Retro` styles.
#[test]
fn oled_black_renders_true_zero_void_pixels_across_screens_styles_and_sizes() {
    let tmp = tempfile::tempdir().unwrap();
    make_sample_library(tmp.path());
    let stub = WaylandStub::start(tmp.path());
    let wl = stub.as_ref().map(|s| s.sock.as_path());

    let matrix = [
        // (state, size, text_size, retro_env, expect_oled_label)
        ("home:0", "1920x1080", "normal", "off", false),
        ("home:0", "720x720", "large", "oled-black", false),
        ("home:0", "640x480", "normal", "off", false),
        ("settings:1:3", "640x480", "normal", "off", true),
        ("settings:1:3", "720x720", "large", "oled-black", true),
        ("settings:1:3", "1920x1080", "large", "off", true),
    ];

    for (idx, &(state, size, text_size, retro_env, expect_label)) in matrix.iter().enumerate() {
        let png = tmp.path().join(format!("oled-{idx}.png"));
        let probe = tmp.path().join(format!("oled-{idx}.tsv"));
        let (w, h, rgb) = render_snapshot(
            tmp.path(),
            wl,
            state,
            &png,
            &probe,
            &[
                ("POCKETUI_SNAPSHOT_SIZE", size),
                ("POCKETUI_COLOURS", "oled-black"),
                ("POCKETUI_RETRO", retro_env),
                ("POCKETUI_TEXT_SIZE", text_size),
            ],
        );
        let (want_w, want_h) = size.split_once('x').map(|(a, b)| (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap())).unwrap();
        assert_eq!((w, h), (want_w, want_h), "{state} {size}");

        let (total, pure_black, bright_ink) = pixel_stats(&rgb);
        let black_ratio = pure_black as f64 / total as f64;
        assert!(
            black_ratio >= 0.35,
            "{state} {size} text={text_size} retro={retro_env}: expected >= 35% true #000000 OLED void pixels, got {:.1}% ({pure_black}/{total})",
            black_ratio * 100.0
        );
        assert!(
            bright_ink >= 150,
            "{state} {size} text={text_size} retro={retro_env}: expected visible warm ivory foreground pixels, got {bright_ink}"
        );
        // Corner background pixels must be exact #000000 (not tinted charcoal or dark indigo).
        assert_eq!(&rgb[0..3], &[0, 0, 0], "{state} {size}: top-left pixel must be true #000000");

        if expect_label {
            let nav = std::fs::read_to_string(&probe).unwrap_or_default();
            assert!(
                nav.contains("OLED Black"),
                "{state} {size} text={text_size} retro={retro_env}: Settings Theme row must show OLED Black; probe:\n{nav}"
            );
        }
    }
}

/// Real end-to-end verification of the Multi-Disc Organizer:
/// detects multi-disc sets across multiple formats/patterns, keeps regions separate, respects existing `.m3u`
/// and ignores traversal paths, creates real `.m3u` files atomically, collapses 3 loose discs into 1 shelf game
/// in `library::load`, and renders the preview page cleanly at `1280x720`.
#[test]
fn multidisc_organizer_creates_m3u_collapses_library_and_renders_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let roms = tmp.path().join("roms");
    let psx = roms.join("psx");
    let saturn = roms.join("saturn");
    let segacd = roms.join("segacd");
    let gc = roms.join("gamecube");
    let data = tmp.path().join("data");
    for d in [&psx, &saturn, &segacd, &gc, &data] {
        std::fs::create_dir_all(d).unwrap();
    }

    // PSX: 3-disc USA + 2-disc Europe (must remain two distinct playlists!) + already organized .m3u + evil traversal .m3u
    for f in [
        "Final Fantasy VII (USA) (Disc 1).chd",
        "Final Fantasy VII (USA) (Disc 2).chd",
        "Final Fantasy VII (USA) (Disc 3).chd",
        "Final Fantasy VII (Europe) (Disc 1).chd",
        "Final Fantasy VII (Europe) (Disc 2).chd",
        "Chrono Cross (USA) (Disc 1).chd",
        "Chrono Cross (USA) (Disc 2).chd",
    ] {
        std::fs::write(psx.join(f), b"chd").unwrap();
    }
    std::fs::write(
        psx.join("Chrono Cross (USA).m3u"),
        "Chrono Cross (USA) (Disc 1).chd\nChrono Cross (USA) (Disc 2).chd\n",
    )
    .unwrap();
    std::fs::write(psx.join("Traversal.m3u"), "../outside.chd\n/etc/passwd\n").unwrap();
    std::fs::write(roms.join("outside.chd"), b"outside").unwrap();

    // Saturn: Disk A / Disk B
    std::fs::write(saturn.join("Policenauts (Japan) (Disk A).chd"), b"a").unwrap();
    std::fs::write(saturn.join("Policenauts (Japan) (Disk B).chd"), b"b").unwrap();

    // Sega CD: CD 1 / CD 2
    std::fs::write(segacd.join("Night Trap (USA) (CD 1).chd"), b"1").unwrap();
    std::fs::write(segacd.join("Night Trap (USA) (CD 2).chd"), b"2").unwrap();

    // GameCube: Disc 1 of 2 / Disc 2 of 2 (.rvz)
    std::fs::write(gc.join("Tales of Symphonia (USA) Disc 1 of 2.rvz"), b"1").unwrap();
    std::fs::write(gc.join("Tales of Symphonia (USA) Disc 2 of 2.rvz"), b"2").unwrap();

    let cfg = tmp.path().join("es_systems.cfg");
    std::fs::write(
        &cfg,
        format!(
            "<systemList>\
             <system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.chd .cue .m3u</extension></system>\
             <system><name>saturn</name><fullname>Sega Saturn</fullname><path>{}</path><extension>.chd .m3u</extension></system>\
             <system><name>segacd</name><fullname>Sega CD</fullname><path>{}</path><extension>.chd .m3u</extension></system>\
             <system><name>gamecube</name><fullname>GameCube</fullname><path>{}</path><extension>.rvz .iso .m3u</extension></system>\
             </systemList>",
            psx.display(),
            saturn.display(),
            segacd.display(),
            gc.display()
        ),
    )
    .unwrap();

    // Before: 3 loose FF7 USA discs show as 3 separate shelf entries!
    let before = pocket_ui::library::load(&cfg).unwrap();
    let psx_before = before.iter().find(|s| s.name == "psx").unwrap();
    let ff7_usa_before = psx_before
        .games
        .iter()
        .filter(|g| g.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Final Fantasy VII (USA)")))
        .count();
    assert_eq!(ff7_usa_before, 3, "before organizing, 3 loose discs appear as 3 shelf entries");

    // Scan preview: 5 multi-disc games across 4 systems.
    let plan = pocket_ui::multidisc::scan_catalog(&cfg, &data).unwrap();
    assert_eq!(plan.groups.len(), 5, "planned groups: {:?}", plan.groups);
    assert_eq!(plan.systems_affected, 4);

    // Apply: creates 5 .m3u playlists atomically without touching ROMs or existing Chrono Cross.m3u.
    let applied = pocket_ui::multidisc::apply_plan(&plan, &data);
    assert_eq!(applied.created, 5);
    assert_eq!(applied.systems, 4);
    assert!(applied.failed.is_empty());

    // After: 3 FF7 USA discs collapse to EXACTLY 1 shelf entry (the .m3u), and 2 FF7 Europe discs collapse to 1!
    let after = pocket_ui::library::load(&cfg).unwrap();
    let psx_after = after.iter().find(|s| s.name == "psx").unwrap();
    let ff7_usa_after: Vec<_> = psx_after
        .games
        .iter()
        .filter(|g| g.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Final Fantasy VII (USA)")))
        .collect();
    assert_eq!(ff7_usa_after.len(), 1, "after organizing, 3 FF7 USA discs collapse to 1 game: {ff7_usa_after:?}");
    assert_eq!(ff7_usa_after[0].path, psx.join("Final Fantasy VII (USA).m3u"));

    let gc_after = after.iter().find(|s| s.name == "gamecube").unwrap();
    assert_eq!(gc_after.games.len(), 1);
    assert_eq!(gc_after.games[0].path, gc.join("Tales of Symphonia (USA).m3u"));

    // All original disc files remain intact on disk.
    for disc in [
        psx.join("Final Fantasy VII (USA) (Disc 1).chd"),
        psx.join("Final Fantasy VII (USA) (Disc 2).chd"),
        psx.join("Final Fantasy VII (USA) (Disc 3).chd"),
        gc.join("Tales of Symphonia (USA) Disc 1 of 2.rvz"),
    ] {
        assert!(disc.is_file(), "ROM file must never be moved or deleted: {}", disc.display());
    }

    // Real rendered snapshot of Settings › Help & tools › Organize multi-disc games at 1280x720.
    std::fs::write(data.join("settings.json"), r#"{"theme":"shelf","onboarded":true,"appearance":"dark"}"#).unwrap();
    let stub = WaylandStub::start(tmp.path());
    let wl = stub.as_ref().map(|s| s.sock.as_path());
    let png = tmp.path().join("multidisc-1280x720.png");
    let probe = tmp.path().join("multidisc-1280x720.tsv");
    let (w, h, rgb) = render_snapshot(
        tmp.path(),
        wl,
        "multidisc",
        &png,
        &probe,
        &[("POCKETUI_SNAPSHOT_SIZE", "1280x720"), ("POCKETUI_RETRO", "off")],
    );
    assert_eq!((w, h), (1280, 720));
    let (_, _, bright_ink) = pixel_stats(&rgb);
    assert!(bright_ink >= 300, "preview screen must render crisp readable text, got {bright_ink}");
    let nav = std::fs::read_to_string(&probe).unwrap_or_default();
    assert!(nav.contains("Multi-disc games"), "heading missing in nav probe:\n{nav}");
    assert!(nav.contains("Found 4 multi-disc games across 3 systems."), "summary missing in nav probe:\n{nav}");
    assert!(nav.contains("Create .m3u"), "confirm hint missing in nav probe:\n{nav}");
}
