//! Real pixel tests for Living Cases (tilt glint & playtime patina) and Record-Store Divider Tabs
//! + Cloth Bookmark Ribbons across small & large screens (`640x480`, `720x720`, `1280x720`),
//! `Normal` & `Large` text, `Retro` & `Barlow`, `Dark` & `Light`.

use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::time::Duration;

use pocket_ui::cabinet_art::{self as art, Look, Pic, Turn};
use pocket_ui::case_patina::{self, PatinaTier};
use pocket_ui::gfx::Canvas;
use pocket_ui::media::{self, Medium};
use pocket_ui::shelf_tabs;
use pocket_ui::text::Text;

struct Compositor(Child);
impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn compositor(root: &Path) -> Compositor {
    let socket = root.join("wayland");
    let child = Command::new("python3")
        .args(["-I", concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/wayland-stub.py")])
        .arg(&socket)
        .spawn()
        .unwrap();
    let stub = Compositor(child);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !socket.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists(), "Wayland stub listening");
    stub
}

fn read_png_rgb(path: &Path) -> (u32, u32, Vec<u32>) {
    let file = fs::File::open(path).expect("open snapshot png");
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().expect("png info");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let bytes = &buf[..info.buffer_size()];
    let mut px = Vec::with_capacity((info.width * info.height) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for c in bytes.chunks_exact(4) {
                px.push(((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32));
            }
        }
        png::ColorType::Rgb => {
            for c in bytes.chunks_exact(3) {
                px.push(((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32));
            }
        }
        other => panic!("unexpected png color type: {other:?}"),
    }
    (info.width, info.height, px)
}

fn near_color(px: u32, target: u32, tol: i32) -> bool {
    let dr = ((px >> 16 & 0xff) as i32 - (target >> 16 & 0xff) as i32).abs();
    let dg = ((px >> 8 & 0xff) as i32 - (target >> 8 & 0xff) as i32).abs();
    let db = ((px & 0xff) as i32 - (target & 0xff) as i32).abs();
    dr <= tol && dg <= tol && db <= tol
}

#[test]
fn tilt_glint_moves_rendered_pixels_across_turn_angles() {
    let mut text = Text::new();
    let look = Look { color: 0x263858, band: 0x1c2840, plastic: 0x202028, tape: false };
    let spine = media::spine(&mut text, Medium::Ps1, 2.0, look, "Einhander");
    let front = media::front(&mut text, Medium::Ps1, 2.0, look, "Einhander", None, None, "PS1");

    let (w, h) = (360usize, 320usize);
    let render = |turned: f32, with_glint: bool| -> Vec<u32> {
        let mut buf = vec![0x14100eu32; w * h];
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        let turn = Turn { cx: 180.0, cy: 160.0, scale: 2.0, turned, shade: 256 };
        let glint = if with_glint {
            case_patina::tilt_glint(Medium::Ps1, false, turned, false)
        } else {
            None
        };
        art::draw_turning_glint(&mut c, &spine, &front, Medium::Ps1.size(), turn, glint, (0, h as i32));
        buf
    };

    let mut centroids = Vec::new();
    for turned in [0.25f32, 0.50, 0.75] {
        let plain = render(turned, false);
        let lit = render(turned, true);
        let mut sum_x = 0.0f64;
        let mut count = 0usize;
        for y in 0..h {
            for x in 0..w {
                let p0 = plain[y * w + x];
                let p1 = lit[y * w + x];
                if p0 != p1 {
                    // Glint must brighten pixels rather than darken them.
                    let l0 = (p0 >> 16 & 0xff) + (p0 >> 8 & 0xff) + (p0 & 0xff);
                    let l1 = (p1 >> 16 & 0xff) + (p1 >> 8 & 0xff) + (p1 & 0xff);
                    assert!(l1 >= l0, "glint must brighten pixel at ({x},{y})");
                    sum_x += x as f64;
                    count += 1;
                }
            }
        }
        assert!(count > 120, "glint at turned={turned} must light up a visible streak (got {count} px)");
        centroids.push(sum_x / count as f64);
    }
    assert!(
        centroids[0] < centroids[1] && centroids[1] < centroids[2],
        "glint streak centroid must travel across the case as angle changes: {centroids:?}"
    );
}

#[test]
fn playtime_patina_changes_edge_pixels_on_cardboard_and_never_when_sealed() {
    let mut text = Text::new();
    let look = Look { color: 0x3b2c52, band: 0x2a1f3d, plastic: 0x222228, tape: false };
    let base_front = media::front(&mut text, Medium::Snes, 2.0, look, "Chrono Trigger", None, None, "SNES");
    let base_spine = media::spine(&mut text, Medium::Snes, 2.0, look, "Chrono Trigger");

    let mut loved_front = base_front.clone();
    let mut classic_front = base_front.clone();
    let mut sealed_front = base_front.clone();
    case_patina::apply_front(&mut loved_front, PatinaTier::of(Medium::Snes, 20 * 3600, false), 0x1234);
    case_patina::apply_front(&mut classic_front, PatinaTier::of(Medium::Snes, 60 * 3600, false), 0x1234);
    case_patina::apply_front(&mut sealed_front, PatinaTier::of(Medium::Snes, 80 * 3600, true), 0x1234);

    let diff = |a: &Pic, b: &Pic| a.px.iter().zip(&b.px).filter(|(x, y)| x != y).count();
    let loved_px = diff(&base_front, &loved_front);
    let classic_px = diff(&base_front, &classic_front);
    let sealed_px = diff(&base_front, &sealed_front);

    assert!(loved_px > 40, "20h cardboard front must show gentle edge patina (got {loved_px} px)");
    assert!(classic_px > loved_px, "60h classic front must have richer patina than 20h (got {classic_px} vs {loved_px})");
    assert_eq!(sealed_px, 0, "sealed game must never receive playtime patina");

    let mut classic_spine = base_spine.clone();
    case_patina::apply_spine(&mut classic_spine, PatinaTier::of(Medium::Snes, 60 * 3600, false), 0x1234);
    assert!(diff(&base_spine, &classic_spine) > 12, "60h cardboard spine must show subtle cap/edge patina");
}

#[test]
fn shelf_divider_tabs_and_bookmarks_render_cleanly_on_small_and_large_screens() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    let snes_dir = root.join("snes");
    fs::create_dir_all(&snes_dir).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();

    let titles = [
        "ActRaiser",
        "Aladdin",
        "Castlevania IV",
        "Chrono Trigger",
        "Contra III",
        "Donkey Kong Country",
        "EarthBound",
        "F-Zero",
        "Kirby Super Star",
        "Mega Man X",
        "Secret of Mana",
        "Star Fox",
        "Super Mario World",
        "Super Metroid",
        "Yoshi's Island",
        "Zelda A Link to the Past",
    ];
    for t in titles {
        fs::write(snes_dir.join(format!("{t}.sfc")), "rom").unwrap();
    }
    let xml = format!(
        "<systemList><system><name>snes</name><fullname>Super Nintendo</fullname><path>{}</path><extension>.sfc</extension></system></systemList>",
        snes_dir.display()
    );
    fs::write(root.join("es_systems.cfg"), xml).unwrap();
    fs::write(root.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();

    // Mark Chrono Trigger as Playing (20h) and Super Metroid / ActRaiser as Completed (60h).
    let ct_path = snes_dir.join("Chrono Trigger.sfc");
    let ar_path = snes_dir.join("ActRaiser.sfc");
    let sm_path = snes_dir.join("Super Metroid.sfc");
    let library_json = serde_json::json!({
        "version": 2,
        "games": {
            ar_path.to_string_lossy().to_string(): {
                "status": "completed",
                "status_set": true,
                "secs": 60 * 3600
            },
            ct_path.to_string_lossy().to_string(): {
                "status": "playing",
                "status_set": true,
                "secs": 20 * 3600
            },
            sm_path.to_string_lossy().to_string(): {
                "status": "completed",
                "status_set": true,
                "secs": 55 * 3600
            }
        }
    });
    fs::write(root.join("data/library.json"), serde_json::to_string_pretty(&library_json).unwrap()).unwrap();

    let _compositor = compositor(&root);

    // Test 640x480 Large, 720x720 Large, and 1280x720 Normal in Dark + Light.
    for (size, text_size, appearance, font) in [
        ("640x480", "large", "dark", "retro"),
        ("720x720", "large", "dark", "retro"),
        ("1280x720", "normal", "dark", "retro"),
        ("1280x720", "normal", "light", "barlow"),
    ] {
        fs::write(
            root.join("data/settings.json"),
            format!(r#"{{"appearance":"{appearance}","font":"{font}","theme":"shelf","onboarded":true}}"#),
        )
        .unwrap();
        let shot = root.join(format!("shelf-{size}-{text_size}-{appearance}-{font}.png"));
        let out = Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
            .args(["--snapshot", "shelf:snes:shelf:games:3"])
            .arg(&shot)
            .env("WAYLAND_DISPLAY", root.join("wayland"))
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_DEVICE", "miniv2")
            .env("POCKETUI_TEXT_SIZE", text_size)
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_DATA", root.join("data"))
            .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "snapshot {size} {text_size} {appearance} {font} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let (w, h, px) = read_png_rgb(&shot);
        assert!(w > 0 && h > 0);
        // Restrict pixel check to the shelf strip (lower half of screen) so header/front never confound counts.
        let shelf_px = &px[(h as usize / 2) * (w as usize)..];
        let active_cream = if appearance == "light" { shelf_tabs::TAB_CREAM_LIGHT_ACTIVE } else { shelf_tabs::TAB_CREAM_DARK_ACTIVE };
        let active_cap = if appearance == "light" { shelf_tabs::TAB_ACTIVE_CAP_LIGHT } else { shelf_tabs::TAB_ACTIVE_CAP_DARK };
        let tab_body_px = shelf_px.iter().filter(|&&p| near_color(p, active_cream, 4)).count();
        let tab_cap_px = shelf_px.iter().filter(|&&p| near_color(p, active_cap, 10)).count();
        let gold_px = shelf_px.iter().filter(|&&p| near_color(p, shelf_tabs::RIBBON_COMPLETED, 16)).count();
        let playing_px = shelf_px.iter().filter(|&&p| near_color(p, shelf_tabs::RIBBON_PLAYING, 16)).count();
        assert!(
            tab_body_px > 200,
            "{size} {text_size} {appearance} {font}: expected visible active cream divider tab pixels (got {tab_body_px})"
        );
        assert!(
            tab_cap_px > 12,
            "{size} {text_size} {appearance} {font}: expected visible active divider cap pixels (got {tab_cap_px})"
        );
        assert!(
            gold_px > 8,
            "{size} {text_size} {appearance} {font}: expected visible antique-gold completed bookmark ribbon pixels (got {gold_px})"
        );
        assert!(
            playing_px > 8,
            "{size} {text_size} {appearance} {font}: expected visible tangerine playing bookmark ribbon pixels (got {playing_px})"
        );
    }
}
