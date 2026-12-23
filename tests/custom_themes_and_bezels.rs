//! Integration & security tests for Custom Themes (`themes/*.json`), automatic WCAG-AA contrast guard,
//! Community Bezels (`frames/`) with alpha-hole detection, and hardened Web-Companion upload endpoints.

use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use pocket_ui::bezel;
use pocket_ui::cabinet_art;
use pocket_ui::custom_theme::{self, WallpaperFit};
use pocket_ui::palette::{self, contrast, Colours};
use pocket_ui::settings::Settings;
use pocket_ui::video::Rect;
use pocket_ui::web::api::{self, Conn, Ctx, Tailnet};
use pocket_ui::web::files::Roots;
use pocket_ui::web::http::{self, Request, Response};
use pocket_ui::web::net::{SelfNode, Whois};
use pocket_ui::web::{Edit, Prefs, Shared};

struct DummyTailnet;
impl Tailnet for DummyTailnet {
    fn whois(&self, _peer: SocketAddr) -> Option<Whois> { None }
    fn self_node(&self) -> Option<SelfNode> { None }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pocket-ui-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_rgb_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        let data: Vec<u8> = std::iter::repeat_n(rgb, (w * h) as usize).flatten().collect();
        wr.write_image_data(&data).unwrap();
    }
    out
}

fn make_bezel_png(w: u32, h: u32, hole: Option<Rect>) -> Vec<u8> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let inside = hole.is_some_and(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h);
            let i = ((y * w + x) * 4) as usize;
            if inside {
                rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba[i..i + 4].copy_from_slice(&[42, 34, 28, 255]);
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&rgba).unwrap();
    }
    out
}

/// Prevents the exact-boundary `files::RESERVED` unit test from colliding with parallel upload tests
/// in the same test binary.
static SPACE_TEST_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

struct WebHarness {
    root: std::path::PathBuf,
    ctx: Ctx,
    edits: Arc<Mutex<Vec<Edit>>>,
    cookie: String,
    csrf: String,
}

impl WebHarness {
    fn new(tag: &str) -> Self {
        let root = temp_dir(tag);
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let es_systems = root.join("es_systems.cfg");
        std::fs::write(&es_systems, "<systemList></systemList>").unwrap();
        let shared = Shared::new(data_dir.clone(), es_systems, Prefs { enabled: true, trust_tailnet: false });
        *shared.listening.lock().unwrap() = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)];
        let edits: Arc<Mutex<Vec<Edit>>> = Arc::new(Mutex::new(Vec::new()));
        let edits_cb = edits.clone();
        *shared.edits.lock().unwrap() = Some(Box::new(move |edit, reply| {
            if reply.claim() {
                edits_cb.lock().unwrap().push(edit);
                let _ = reply.send(Ok(()));
                true
            } else {
                false
            }
        }));
        let token = shared.sessions.lock().unwrap().pair("TestBrowser").unwrap();
        let session_id = shared.sessions.lock().unwrap().check(&token).unwrap().id.clone();
        let csrf = shared.sessions.lock().unwrap().csrf(&format!("b:{session_id}")).expect("csrf token");
        let cookie = format!("{}={token}", pocket_ui::web::auth::COOKIE);
        let roots = Roots {
            roms: root.join("roms"),
            bios: root.join("roms/bios"),
            ports: root.join("roms/ports"),
            screenshots: root.join("shots"),
            states: root.join("states"),
            saves: None,
            uploads: root.join("roms/.pocket-ui-uploads"),
        };
        let ctx = Ctx::new(shared, roots, Box::new(DummyTailnet));
        Self { root, ctx, edits, cookie, csrf }
    }

    fn send(&self, method: &str, target: &str, extra_headers: &[(&str, &str)], body: &[u8]) -> Response {
        let _space_read = SPACE_TEST_LOCK.read().unwrap_or_else(|e| e.into_inner());
        let mut raw = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in extra_headers {
            raw.push_str(&format!("{k}: {v}\r\n"));
        }
        raw.push_str("\r\n");
        let mut full = raw.into_bytes();
        full.extend_from_slice(body);
        let mut reader = BufReader::new(&full[..]);
        let req: Request = http::read_head(&mut reader).expect("valid request head");
        let conn = Conn {
            peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51234),
            local: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            accepted: Instant::now(),
            lan: true,
        };
        api::respond(&self.ctx, &conn, &req, &mut reader)
    }

    fn auth_post(&self, target: &str, content_type: &str, body: &[u8]) -> Response {
        self.send(
            "POST",
            target,
            &[
                ("Cookie", &self.cookie),
                ("X-CSRF-Token", &self.csrf),
                ("Content-Type", content_type),
                ("Origin", "http://127.0.0.1:8080"),
            ],
            body,
        )
    }

    fn auth_get(&self, target: &str) -> Response {
        self.send("GET", target, &[("Cookie", &self.cookie)], b"")
    }
}

impl Drop for WebHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn response_json(resp: &Response) -> serde_json::Value {
    let mut buf = Vec::new();
    http::write_response(&mut buf, resp, false).unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    serde_json::from_slice(&buf[split..]).unwrap()
}

#[test]
fn custom_theme_partial_override_generation_cache_and_wood_wallpaper() {
    let root = temp_dir("theme-cache");
    let themes_dir = root.join("themes");
    let cedar_dir = themes_dir.join("midnight-cedar");
    std::fs::create_dir_all(&cedar_dir).unwrap();
    std::fs::write(
        cedar_dir.join("theme.json"),
        br##"{
            "version": 1,
            "name": "Midnight Cedar",
            "author": "Community",
            "base": "cocoa",
            "dark": {
                "void": "#120d0a",
                "spine": "#261c15",
                "label": "#f2e6d0",
                "ink": "#1a120d",
                "chalk": "#e8dac5",
                "amber": "#e8a444"
            },
            "cabinet": {
                "wood_dark": "#5c341f",
                "wood_light": "#c89b6e",
                "stain": 160,
                "wood_texture": "wood.png"
            },
            "wallpaper": {
                "image": "wallpaper.png",
                "fit": "cover",
                "dim": 0.45
            }
        }"##,
    )
    .unwrap();
    std::fs::write(cedar_dir.join("wood.png"), make_rgb_png(32, 32, [160, 88, 42])).unwrap();
    std::fs::write(cedar_dir.join("wallpaper.png"), make_rgb_png(128, 72, [45, 72, 110])).unwrap();

    let dirs = vec![themes_dir.clone()];
    let summaries = custom_theme::list_summaries(&dirs);
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].slug, "midnight-cedar");
    assert_eq!(summaries[0].name, "Midnight Cedar");
    assert!(summaries[0].has_wood && summaries[0].has_wallpaper);

    let loaded = custom_theme::load_theme(&dirs, "midnight-cedar").expect("loads custom theme");
    assert_eq!(loaded.scheme.dark.void, 0x120d0a);
    assert_eq!(loaded.scheme.dark.amber, 0xe8a444);
    assert_eq!(loaded.scheme.light.void, Colours::Cocoa.scheme().light.void, "partial override inherits base light");

    // Verify lock-free generation cache and page_key invalidation in a clean thread.
    let loaded_clone = loaded.clone();
    std::thread::spawn(move || {
        palette::set_colours(Colours::Cocoa);
        palette::set_blend(0);
        let base_key = palette::page_key();
        let base_gen = palette::theme_gen();
        let plain_comp = cabinet_art::compartment(160, 80, 1);

        palette::set_custom_theme(Some(loaded_clone.clone()));
        assert!(palette::has_custom_theme());
        assert_eq!(palette::active_theme_label(), "Midnight Cedar");
        assert_eq!(palette::custom_theme_slug().as_deref(), Some("midnight-cedar"));
        assert_eq!(palette::pal().void, 0x120d0a);
        assert_eq!(palette::pal().amber, 0xe8a444);
        assert_eq!(palette::scheme().wood, [0x5c341f, 0xc89b6e]);
        assert!(palette::theme_gen() > base_gen, "generation must advance");
        let k1 = palette::page_key();
        assert_ne!(k1, base_key, "custom theme page_key must differ from built-in");
        assert!(palette::era_now().is_none(), "wallpaper replaces era room");

        // Reloading the same theme bumps generation and changes page_key so wood/backdrop caches invalidate.
        palette::set_custom_theme(Some(loaded_clone.clone()));
        let k2 = palette::page_key();
        assert_ne!(k2, k1, "reloaded custom theme must invalidate page_key");

        // Custom wood.png visibly changes cabinet compartment rendering.
        let custom_comp = cabinet_art::compartment(160, 80, 1);
        assert_ne!(plain_comp.px, custom_comp.px, "custom wood texture must render on compartments");

        // Wallpaper renders cleanly with uniform band below uniform_from.
        let wp = palette::custom_wallpaper().expect("wallpaper loaded");
        let rendered = custom_theme::render_wallpaper(&wp, 320, 240, palette::pal().void, Some(180));
        assert_eq!((rendered.w, rendered.h), (320, 240));
        assert!(rendered.px[180 * 320..].iter().all(|&p| (p & 0x00ff_ffff) == palette::pal().void));
        assert!(rendered.px[..100 * 320].iter().any(|&p| (p & 0x00ff_ffff) != palette::pal().void));
        assert_eq!(wp.fit, WallpaperFit::Cover);

        // Switching back to built-in clears custom theme.
        palette::set_colours(Colours::Pea);
        assert!(!palette::has_custom_theme());
        assert_eq!(palette::active_theme_label(), "Pea");
        assert_eq!(palette::pal().void, Colours::Pea.scheme().dark.void);
    })
    .join()
    .unwrap();

    // Settings JSON roundtrip: omitted when None, preserved when Some.
    let default_s = Settings::default();
    let default_json = serde_json::to_string(&default_s).unwrap();
    assert!(!default_json.contains("custom_theme"), "default settings.json omits custom_theme");
    let mut with_custom = Settings::default();
    with_custom.custom_theme = Some("midnight-cedar".into());
    let custom_json = serde_json::to_string(&with_custom).unwrap();
    assert!(custom_json.contains("\"custom_theme\":\"midnight-cedar\""));
    let parsed: Settings = serde_json::from_str(&custom_json).unwrap();
    assert_eq!(parsed.custom_theme.as_deref(), Some("midnight-cedar"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn wcag_aa_contrast_guard_repairs_bad_themes_and_preserves_good_colours() {
    // Yellow-on-white light + dark-on-dark dark must both be repaired to >= 4.5:1.
    let bad_json = br##"{
        "version": 1,
        "name": "Blinding Yellow",
        "base": "cocoa",
        "dark": {
            "void": "#050505",
            "chalk": "#101010",
            "text": "#121212",
            "dust": "#0d0d0d",
            "label": "#181818",
            "ink": "#1f1f1f",
            "select": "#1a1a1a",
            "pill": "#121212",
            "soft": "#161616"
        },
        "light": {
            "void": "#ffffff",
            "chalk": "#ffff00",
            "text": "#ffff22",
            "dust": "#ffee44",
            "label": "#ffffff",
            "ink": "#ffff00",
            "select": "#ffffdd",
            "pill": "#fcfcfc",
            "soft": "#ffff33"
        },
        "cabinet": {
            "card": "#ffffff",
            "card_ink": "#ffff55"
        }
    }"##;
    let repaired = custom_theme::parse_theme_json("blinding-yellow", bad_json).expect("parses and repairs");
    assert!(!repaired.adjustments.is_empty(), "must report WCAG-AA repairs");
    for (mode, p) in [("dark", &repaired.scheme.dark), ("light", &repaired.scheme.light)] {
        for (name, fg, bg) in [
            ("chalk/void", p.chalk, p.void),
            ("text/void", p.text, p.void),
            ("dust/void", p.dust, p.void),
            ("ink/label", p.ink, p.label),
            ("ink/select", p.ink, p.select),
            ("soft/pill", p.soft, p.pill),
            ("chip/pill", p.chip, p.pill),
            ("chalk/spine", p.chalk, p.spine),
            ("dust/spine", p.dust, p.spine),
            ("chalk/keycap", p.chalk, p.keycap),
            ("text/band", p.text, p.band),
            ("on_alert/alert", p.on_alert, p.alert),
            ("split_dim/split_bg", p.split_dim, p.split_bg),
        ] {
            let ratio = contrast(fg, bg);
            assert!(ratio >= custom_theme::WCAG_AA_MIN, "{mode} {name} only {ratio:.2}:1");
        }
    }
    assert!(contrast(repaired.scheme.card_ink, repaired.scheme.card) >= custom_theme::WCAG_AA_MIN);

    // Already WCAG-AA compliant custom colours remain untouched.
    let good_json = br##"{
        "version": 1,
        "name": "Crisp Forest",
        "base": "cocoa",
        "dark": {
            "void": "#0d1610",
            "chalk": "#e2f0e4",
            "amber": "#f2b84b"
        }
    }"##;
    let good = custom_theme::parse_theme_json("crisp-forest", good_json).expect("valid");
    assert!(good.adjustments.is_empty(), "compliant colours need no adjustments: {:?}", good.adjustments);
    assert_eq!(good.scheme.dark.void, 0x0d1610);
    assert_eq!(good.scheme.dark.chalk, 0xe2f0e4);
    assert_eq!(good.scheme.dark.amber, 0xf2b84b);
}

#[test]
fn community_bezel_alpha_hole_detection_and_rejection() {
    // 1. Centered 640x480 cutout.
    let want_center = Rect { x: 80, y: 60, w: 480, h: 360 };
    let png_center = make_bezel_png(640, 480, Some(want_center));
    let ok = bezel::validate_and_decode_bezel_png(&png_center).expect("detects centered hole");
    assert_eq!((ok.w, ok.h, ok.hole), (640, 480, want_center));

    // 2. 16:9 side-pillar bezel (hole touches y=0 and y=h-1).
    let want_wide = Rect { x: 160, y: 0, w: 960, h: 720 };
    let png_wide = make_bezel_png(1280, 720, Some(want_wide));
    let ok_wide = bezel::validate_and_decode_bezel_png(&png_wide).expect("detects side-pillar hole");
    assert_eq!(ok_wide.hole, want_wide);

    // 3. Reject opaque PNG (no transparent hole), all-transparent PNG, tiny hole (<20%), corrupt PNG, oversized IHDR.
    let opaque = make_bezel_png(640, 480, None);
    assert!(bezel::validate_and_decode_bezel_png(&opaque).is_err(), "opaque PNG must be rejected");

    let all_clear = make_bezel_png(640, 480, Some(Rect { x: 0, y: 0, w: 640, h: 480 }));
    assert!(bezel::validate_and_decode_bezel_png(&all_clear).is_err(), "all-transparent PNG must be rejected");

    let tiny = make_bezel_png(640, 480, Some(Rect { x: 100, y: 100, w: 32, h: 32 }));
    assert!(bezel::validate_and_decode_bezel_png(&tiny).is_err(), "tiny hole (<20%) must be rejected");

    assert!(bezel::validate_and_decode_bezel_png(b"not a png at all").is_err());

    let mut huge_hdr = png_center.clone();
    huge_hdr[16..20].copy_from_slice(&4096u32.to_be_bytes());
    huge_hdr[20..24].copy_from_slice(&4096u32.to_be_bytes());
    assert!(bezel::validate_and_decode_bezel_png(&huge_hdr).is_err(), "oversized IHDR must be rejected");

    // 4. Standalone `<frames>/gba.png` without `.info` is discovered automatically with its exact hole.
    let root = temp_dir("standalone-bezel");
    let frames = root.join("frames");
    std::fs::create_dir_all(&frames).unwrap();
    std::fs::write(frames.join("gba.png"), &png_center).unwrap();
    let found = bezel::find_pack_frame(&frames, "gba", (640, 480)).expect("finds standalone gba.png");
    assert_eq!(found, (frames.join("gba.png"), want_center));

    // Optional visual-proof output when `POCKETUI_BEZEL_PROOF_DIR` and `POCKETUI_BEZEL_SOURCE_DIR` are set.
    if let (Ok(out_dir), Ok(src_dir)) = (std::env::var("POCKETUI_BEZEL_PROOF_DIR"), std::env::var("POCKETUI_BEZEL_SOURCE_DIR")) {
        let src_frames = std::path::PathBuf::from(src_dir);
        let (path, hole) = bezel::find_pack_frame(&src_frames, "gba", (640, 480)).expect("qa bezel found");
        let (bw, bh, rgba) = bezel::load_png_rgba(&path).expect("qa bezel decoded");
        let bz = bezel::Bezel::new(bw, bh, rgba, hole);
        // Synthetic 240x160 GBA game frame (bright tactical grid + terrain) so alignment inside the hole is crystal clear.
        let mut game_px = vec![0u32; 240 * 160];
        for y in 0..160u32 {
            for x in 0..240u32 {
                let tile = ((x / 16) + (y / 16)) % 2 == 0;
                let border = x < 3 || x >= 237 || y < 3 || y >= 157;
                let col = if border {
                    0xffe848
                } else if y < 22 {
                    0x2a4f8f
                } else if tile {
                    0x6cb854
                } else {
                    0x5aa446
                };
                game_px[(y * 240 + x) as usize] = col;
            }
        }
        let dirs = vec![src_frames];
        for (vw, vh) in [(640u32, 480u32), (1024, 768), (1280, 720)] {
            let mut vs = pocket_ui::video::VideoSettings::default();
            vs.set("frame", "auto");
            let game_rect = vs.placing_on("gba", &dirs, (vw, vh)).rect(vw, vh, 240, 160, 1.5);
            let composed = bezel::compose(vw, vh, game_rect, Some(&bz), 240, 160, &game_px);
            let out_path = std::path::PathBuf::from(&out_dir).join(format!("bezel-custom-gba-{vw}x{vh}.png"));
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out_path).unwrap()), vw, vh);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&composed).unwrap();
        }
    }

    // Symlinked bezel PNG must be refused.
    #[cfg(unix)]
    {
        let outside = root.join("outside.png");
        std::fs::write(&outside, &png_center).unwrap();
        std::os::unix::fs::symlink(&outside, frames.join("snes.png")).unwrap();
        assert!(bezel::find_pack_frame(&frames, "snes", (640, 480)).is_none(), "symlinked bezel must be refused");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn web_companion_upload_security_and_atomic_roundtrip() {
    let h = WebHarness::new("web-customize");
    let valid_theme = br##"{
        "version": 1,
        "name": "Warm Dusk",
        "author": "Tester",
        "base": "cocoa",
        "dark": { "void": "#110d14", "chalk": "#151218", "amber": "#e8a444" },
        "cabinet": { "wood_texture": "wood.png" },
        "wallpaper": { "image": "wallpaper.png", "fit": "cover", "dim": 0.45 }
    }"##;
    let valid_wood = make_rgb_png(32, 32, [130, 80, 48]);
    let valid_wp = make_rgb_png(160, 90, [30, 50, 80]);
    let want_hole = Rect { x: 80, y: 60, w: 480, h: 360 };
    let valid_bezel = make_bezel_png(640, 480, Some(want_hole));

    // --- 1. Auth, CSRF, Same-Origin, DNS rebinding, Playing guards ---
    {
        let mut raw = format!("POST /api/themes/upload?slug=warm-dusk HTTP/1.1\r\nHost: evil.example\r\nContent-Length: {}\r\n\r\n", valid_theme.len()).into_bytes();
        raw.extend_from_slice(valid_theme);
        let mut reader = BufReader::new(&raw[..]);
        let req = http::read_head(&mut reader).unwrap();
        let conn = Conn {
            peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51234),
            local: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            accepted: Instant::now(),
            lan: true,
        };
        assert_eq!(api::respond(&h.ctx, &conn, &req, &mut reader).status, 421, "DNS rebinding blocked");
    }
    assert_eq!(h.send("POST", "/api/themes/upload?slug=warm-dusk", &[], valid_theme).status, 401, "unauth theme upload");
    assert_eq!(h.send("POST", "/api/frames/upload?system=gba", &[], &valid_bezel).status, 401, "unauth bezel upload");
    assert_eq!(
        h.send("POST", "/api/themes/upload?slug=warm-dusk", &[("Cookie", &h.cookie)], valid_theme).status,
        403,
        "missing CSRF on theme upload"
    );
    assert_eq!(
        h.send("POST", "/api/frames/upload?system=gba", &[("Cookie", &h.cookie), ("X-CSRF-Token", "wrong")], &valid_bezel).status,
        403,
        "bad CSRF on bezel upload"
    );
    assert_eq!(
        h.send(
            "POST",
            "/api/themes/upload?slug=warm-dusk",
            &[("Cookie", &h.cookie), ("X-CSRF-Token", &h.csrf), ("Sec-Fetch-Site", "cross-site")],
            valid_theme
        ).status,
        403,
        "cross-site blocked"
    );
    h.ctx.shared.game_running.store(true, Ordering::Relaxed);
    assert_eq!(h.auth_post("/api/themes/upload?slug=warm-dusk", "application/json", valid_theme).status, 503);
    assert_eq!(h.auth_post("/api/frames/upload?system=gba", "image/png", &valid_bezel).status, 503);
    h.ctx.shared.game_running.store(false, Ordering::Relaxed);

    // --- 2. Traversal, invalid slugs/systems, lookalikes, oversize, malformed payloads ---
    for bad_slug in ["../evil", "%2e%2e", "a/b", ".hidden", "Upper", "evil%E2%80%AEgnp"] {
        let r = h.auth_post(&format!("/api/themes/upload?slug={bad_slug}"), "application/json", valid_theme);
        assert_eq!(r.status, 400, "bad slug {bad_slug} must return 400");
    }
    for bad_sys in ["../gba", "not-a-console", "switch", "a/b", ".dot"] {
        let r = h.auth_post(&format!("/api/frames/upload?system={bad_sys}"), "image/png", &valid_bezel);
        assert_eq!(r.status, 400, "bad system {bad_sys} must return 400");
    }
    let big_json = vec![b' '; (custom_theme::MAX_JSON_BYTES + 1) as usize];
    assert_eq!(h.auth_post("/api/themes/upload?slug=too-big", "application/json", &big_json).status, 413);

    // Opaque bezel with no transparent hole -> 400 and no files written.
    let opaque_bezel = make_bezel_png(640, 480, None);
    assert_eq!(h.auth_post("/api/frames/upload?system=gba", "image/png", &opaque_bezel).status, 400);
    assert!(!h.ctx.shared.data_dir.join("frames/custom/gba.png").exists());

    // --- 3. Symlink escape protection ---
    #[cfg(unix)]
    {
        let outside_dir = h.root.join("outside-target");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let themes_root = h.ctx.shared.data_dir.join("themes");
        std::fs::create_dir_all(&themes_root).unwrap();
        std::os::unix::fs::symlink(&outside_dir, themes_root.join("sym-theme")).unwrap();
        let r = h.auth_post("/api/themes/upload?slug=sym-theme", "application/json", valid_theme);
        assert_eq!(r.status, 403, "symlinked theme folder must be refused with 403");
        assert!(!outside_dir.join("theme.json").exists(), "must never write through symlink");

        let frames_root = h.ctx.shared.data_dir.join("frames");
        std::fs::create_dir_all(&frames_root).unwrap();
        std::os::unix::fs::symlink(&outside_dir, frames_root.join("sym-pack")).unwrap();
        let r2 = h.auth_post("/api/frames/upload?system=gba&pack=sym-pack", "image/png", &valid_bezel);
        assert_eq!(r2.status, 403, "symlinked bezel pack folder must be refused with 403");
        assert!(!outside_dir.join("gba.png").exists(), "must never write bezel through symlink");
    }

    // --- 4. Valid atomic roundtrip: Theme JSON + wood + wallpaper + list + delete ---
    let up_theme = h.auth_post("/api/themes/upload?slug=warm-dusk&kind=json&activate=1", "application/json", valid_theme);
    assert_eq!(up_theme.status, 200);
    let body = response_json(&up_theme);
    assert_eq!(body["ok"], true);
    assert_eq!(body["slug"], "warm-dusk");
    assert!(!body["adjustments"].as_array().unwrap().is_empty(), "low-contrast chalk reported as auto-repaired");

    let up_wood = h.auth_post("/api/themes/upload?slug=warm-dusk&kind=wood", "image/png", &valid_wood);
    assert_eq!(up_wood.status, 200);
    let up_wp = h.auth_post("/api/themes/upload?slug=warm-dusk&kind=wallpaper", "image/png", &valid_wp);
    assert_eq!(up_wp.status, 200);

    let listed = response_json(&h.auth_get("/api/themes"));
    assert_eq!(listed["themes"].as_array().unwrap().len(), 1);
    assert_eq!(listed["themes"][0]["slug"], "warm-dusk");
    assert_eq!(listed["themes"][0]["hasWood"], true);
    assert_eq!(listed["themes"][0]["hasWallpaper"], true);

    let loaded = custom_theme::load_theme(&[h.ctx.shared.data_dir.join("themes")], "warm-dusk").expect("loads uploaded theme");
    assert!(loaded.wood_texture.is_some());
    assert!(loaded.wallpaper.is_some());
    assert!(contrast(loaded.scheme.dark.chalk, loaded.scheme.dark.void) >= custom_theme::WCAG_AA_MIN);

    // --- 5. Valid atomic roundtrip: Community Bezel upload + discovery + list + delete ---
    let up_bezel = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &valid_bezel);
    assert_eq!(up_bezel.status, 200);
    let bbody = response_json(&up_bezel);
    assert_eq!(bbody["hole"], serde_json::json!([80, 60, 480, 360]));

    let found_frame = bezel::find_pack_frame_in(&[h.ctx.shared.data_dir.join("frames")], "gba", (640, 480))
        .expect("uploaded bezel immediately discoverable");
    assert_eq!(found_frame.1, want_hole);

    let flist = response_json(&h.auth_get("/api/frames"));
    assert_eq!(flist["frames"].as_array().unwrap().len(), 1);
    assert_eq!(flist["frames"][0]["system"], "gba");

    // Verify Edit handoffs reached the App thread.
    {
        let edits = h.edits.lock().unwrap();
        assert!(edits.iter().any(|e| matches!(e, Edit::ThemeChanged { slug: Some(s), activate: true } if s == "warm-dusk")));
        assert!(edits.iter().any(|e| matches!(e, Edit::FramesChanged)));
    }

    // Delete both cleanly.
    let del_t = h.auth_post("/api/themes/delete", "application/json", br#"{"slug":"warm-dusk"}"#);
    assert_eq!(del_t.status, 200);
    assert!(custom_theme::list_summaries(&[h.ctx.shared.data_dir.join("themes")]).is_empty());

    let del_f = h.auth_post("/api/frames/delete", "application/json", br#"{"pack":"custom","system":"gba"}"#);
    assert_eq!(del_f.status, 200);
    assert!(bezel::find_pack_frame_in(&[h.ctx.shared.data_dir.join("frames")], "gba", (640, 480)).is_none());
}

#[test]
fn platforms_doc_and_all_nine_languages_cover_custom_themes_and_bezels() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let platforms = std::fs::read_to_string(manifest.join("docs/PLATFORMS.md")).unwrap();
    assert!(platforms.contains("themes/*.json"), "PLATFORMS.md must document custom themes");
    assert!(platforms.contains("WCAG AA"), "PLATFORMS.md must document WCAG AA contrast guard");
    assert!(platforms.contains("frames/"), "PLATFORMS.md must document community bezels");

    for lang in ["de", "es", "fr", "it", "ja", "ko", "pt", "vi", "zh"] {
        let tsv = std::fs::read_to_string(manifest.join(format!("assets/i18n/{lang}.tsv"))).unwrap();
        for key in [
            "Themes & bezels",
            "Custom themes",
            "Community bezels",
            "No transparent game window found in this PNG.",
            "Theme saved with automatic contrast fixes.",
        ] {
            assert!(
                tsv.lines().any(|l| l.starts_with(&format!("{key}\t"))),
                "{lang}.tsv missing translation for '{key}'"
            );
        }
    }
}

#[test]
fn bezel_upload_failure_and_app_rejection_preserve_existing_pair() {
    use pocket_ui::fsutil::dirfd::DirFd;
    use pocket_ui::web::customize;

    let h = WebHarness::new("bezel-atomic-pair");
    let hole_v1 = Rect { x: 80, y: 60, w: 480, h: 360 };
    let hole_v2 = Rect { x: 120, y: 90, w: 400, h: 300 };
    let bezel_v1 = make_bezel_png(640, 480, Some(hole_v1));
    let bezel_v2 = make_bezel_png(640, 480, Some(hole_v2));

    // Upload initial v1 bezel.
    let r1 = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v1);
    assert_eq!(r1.status, 200);
    let pack_path = h.ctx.shared.data_dir.join("frames/custom");
    let orig_png = std::fs::read(pack_path.join("gba.png")).unwrap();
    let orig_info = std::fs::read(pack_path.join("gba.info")).unwrap();

    // Case A: App rejects Edit::FramesChanged (e.g., pending game launch) -> HTTP 409, live v1 pair untouched.
    *h.ctx.shared.edits.lock().unwrap() = Some(Box::new(|_edit, reply| {
        if reply.claim() {
            let _ = reply.send(Err("A game is running. Try again after quitting.".into()));
            true
        } else {
            false
        }
    }));
    let r_reject = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v2);
    assert_eq!(r_reject.status, 409, "pending launch rejection must return 409");
    assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), orig_png, "rejected upload must not overwrite gba.png");
    assert_eq!(std::fs::read(pack_path.join("gba.info")).unwrap(), orig_info, "rejected upload must not overwrite gba.info");
    let found = bezel::find_pack_frame_in(&[h.ctx.shared.data_dir.join("frames")], "gba", (640, 480)).unwrap();
    assert_eq!(found.1, hole_v1);
    let leftovers: Vec<_> = std::fs::read_dir(&pack_path)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "no temp files left after rejected upload: {leftovers:?}");

    // Case B: Mid-pair rename failure on `.info` after PNG rename succeeds -> rolls back PNG so image and hole stay paired!
    let pack_fd = DirFd::open_root_no_follow(&pack_path).unwrap();
    let validated_v2 = bezel::validate_and_decode_bezel_png(&bezel_v2).unwrap();
    let info_v2 = bezel::info_json_for_hole(validated_v2.w, validated_v2.h, validated_v2.hole);
    let mut rename_calls = 0usize;
    let err = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "gba.png",
        &validated_v2.png,
        "gba.info",
        &info_v2,
        || Ok(()),
        |dir, from, to| {
            rename_calls += 1;
            if rename_calls == 2 {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            dir.rename_replace_within(from, to)
        },
    )
    .expect_err("second rename failure must fail the upload");
    assert_eq!(err.status, 500);
    assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), orig_png, "failed .info publish must roll back gba.png");
    assert_eq!(std::fs::read(pack_path.join("gba.info")).unwrap(), orig_info, "gba.info must stay v1");
    let found_after = bezel::find_pack_frame_in(&[h.ctx.shared.data_dir.join("frames")], "gba", (640, 480)).unwrap();
    assert_eq!(found_after.1, hole_v1, "bezel window must still match v1 after rollback");

    // Case C: Fresh bezel (no prior PNG) where `.info` rename fails -> orphan PNG is removed cleanly.
    let mut rename_calls_fresh = 0usize;
    let err_fresh = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "snes.png",
        &validated_v2.png,
        "snes.info",
        &info_v2,
        || Ok(()),
        |dir, from, to| {
            rename_calls_fresh += 1;
            if rename_calls_fresh == 2 {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            dir.rename_replace_within(from, to)
        },
    )
    .expect_err("fresh bezel .info rename failure must fail");
    assert_eq!(err_fresh.status, 500);
    assert!(!pack_path.join("snes.png").exists(), "fresh bezel rollback must not leave orphan snes.png");
    assert!(!pack_path.join("snes.info").exists());

    // Case D: Symlink target at `.info` refuses BEFORE modifying `gba.png`.
    #[cfg(unix)]
    {
        let decoys = h.root.join("decoy.info");
        std::fs::write(&decoys, b"{}").unwrap();
        std::fs::remove_file(pack_path.join("gba.info")).unwrap();
        std::os::unix::fs::symlink(&decoys, pack_path.join("gba.info")).unwrap();
        *h.ctx.shared.edits.lock().unwrap() = Some(Box::new(|_edit, reply| {
            if reply.claim() {
                let _ = reply.send(Ok(()));
                true
            } else {
                false
            }
        }));
        let r_sym = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v2);
        assert_eq!(r_sym.status, 403, "symlinked .info must be refused with 403");
        assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), orig_png, "gba.png must not be overwritten when .info is a symlink");
    }
}

#[test]
fn customize_space_guard_fails_closed_and_protects_reserve_under_parallel_uploads() {
    use pocket_ui::web::{customize, files};
    let _space_exclusive = SPACE_TEST_LOCK.write().unwrap_or_else(|e| e.into_inner());

    // 1. Unknown free space (fstatvfs error -> None) MUST fail closed with 507, never Ok.
    let err = match customize::reserve_space_with_free(None, 4096, 16 << 20) {
        Ok(_) => panic!("fstatvfs failure must reject upload instead of bypassing 256 MiB reserve"),
        Err(resp) => resp,
    };
    assert_eq!(err.status, 507);

    // 2. Parallel uploads share the global reservation and cannot eat into the 256 MiB reserve.
    let free = files::RESERVE + (10 << 20); // 10 MiB available above the 256 MiB reserve
    let g1 = customize::reserve_space_with_free(Some(free), 8 << 20, 16 << 20)
        .ok()
        .expect("first 8 MiB upload fits in 10 MiB headroom");
    let err2 = match customize::reserve_space_with_free(Some(free), 8 << 20, 16 << 20) {
        Ok(_) => panic!("second concurrent 8 MiB upload would breach 256 MiB reserve"),
        Err(resp) => resp,
    };
    assert_eq!(err2.status, 507);

    let g2 = customize::reserve_space_with_free(Some(free), 2 << 20, 16 << 20)
        .ok()
        .expect("exact remaining 2 MiB fits");
    let err3 = match customize::reserve_space_with_free(Some(free), 1, 16 << 20) {
        Ok(_) => panic!("even 1 extra byte breaches 256 MiB reserve"),
        Err(resp) => resp,
    };
    assert_eq!(err3.status, 507);

    drop(g1);
    drop(g2);
    let _g3 = customize::reserve_space_with_free(Some(free), 8 << 20, 16 << 20)
        .ok()
        .expect("space becomes available again once earlier uploads finish");
    drop(_g3);

    // 3. Free-space measurement and reservation booking MUST share the same lock:
    // a concurrent upload finishing cannot release its reservation while another upload is inside measure_free().
    let held = customize::reserve_space_with_free(Some(free), 8 << 20, 16 << 20)
        .ok()
        .expect("initial 8 MiB upload holds reservation");
    let entered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_during_measure = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let entered_t = entered.clone();
    let dropped_t = dropped_during_measure.clone();
    let dropper = std::thread::spawn(move || {
        while !entered_t.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::yield_now();
        }
        drop(held);
        dropped_t.store(true, std::sync::atomic::Ordering::Release);
    });
    let res = customize::reserve_space_measured(
        || {
            entered.store(true, std::sync::atomic::Ordering::Release);
            std::thread::sleep(std::time::Duration::from_millis(60));
            assert!(
                !dropped_during_measure.load(std::sync::atomic::Ordering::Acquire),
                "concurrent upload reservation must not drop while measure_free() runs under the reservation lock"
            );
            Some(free)
        },
        8 << 20,
        16 << 20,
    );
    dropper.join().unwrap();
    match res {
        Ok(_) => panic!("stale free-space read must still see the held 8 MiB reservation and fail with 507"),
        Err(resp) => assert_eq!(resp.status, 507),
    }
}

#[test]
fn bezel_failed_rollback_keeps_png_backup_never_claims_preserved_and_reader_never_mixes_pair() {
    use pocket_ui::bezel;
    use pocket_ui::fsutil::dirfd::DirFd;
    use pocket_ui::video::Rect;
    use pocket_ui::web::customize;

    let h = WebHarness::new("bezel-rollback-fail");
    let hole_v1 = Rect { x: 80, y: 60, w: 480, h: 360 };
    let hole_v2 = Rect { x: 140, y: 100, w: 360, h: 280 };
    let bezel_v1 = make_bezel_png(640, 480, Some(hole_v1));
    let bezel_v2 = make_bezel_png(640, 480, Some(hole_v2));

    let r1 = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v1);
    assert_eq!(r1.status, 200);
    let pack_path = h.ctx.shared.data_dir.join("frames/custom");
    let orig_png = std::fs::read(pack_path.join("gba.png")).unwrap();

    let pack_fd = DirFd::open_root_no_follow(&pack_path).unwrap();
    let validated_v2 = bezel::validate_and_decode_bezel_png(&bezel_v2).unwrap();
    let info_v2 = bezel::info_json_for_bezel(validated_v2.w, validated_v2.h, validated_v2.hole, &validated_v2.png);

    // 1. Mid-swap concurrency: a reader calling `info_frame` while commit_bezel_pair is between PNG rename
    // and `.info` rename MUST NOT observe mixed `(v2 png, hole_v1)`!
    let frames_root = h.ctx.shared.data_dir.join("frames");
    let frames_root_t = frames_root.clone();
    let between_renames = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let between_t = between_renames.clone();
    let reader = std::thread::spawn(move || {
        while !between_t.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::yield_now();
        }
        bezel::find_pack_frame_in(&[frames_root_t], "gba", (640, 480)).unwrap()
    });
    let mut call_n = 0usize;
    assert!(
        customize::commit_bezel_pair(
            &pack_fd,
            &[],
            "gba.png",
            &validated_v2.png,
            "gba.info",
            &info_v2,
            || Ok(()),
            |dir, from, to| {
                call_n += 1;
                let r = dir.rename_replace_within(from, to);
                if call_n == 1 {
                    between_renames.store(true, std::sync::atomic::Ordering::Release);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                r
            },
        )
        .is_ok(),
        "swap should succeed"
    );
    let (_, seen_hole) = reader.join().unwrap();
    assert_eq!(seen_hole, hole_v2, "reader must wait for atomic pair publication and never see v1 hole on v2 png");

    // Reset back to v1 via upload so we test double failure (info rename fails AND rollback restore fails).
    let r_reset = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v1);
    assert_eq!(r_reset.status, 200);
    assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), orig_png);

    let mut rename_calls = 0usize;
    let err = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "gba.png",
        &validated_v2.png,
        "gba.info",
        &info_v2,
        || Ok(()),
        |dir, from, to| {
            rename_calls += 1;
            if rename_calls >= 2 {
                // Fail both `.info` publish (#2) AND rollback restore (#3)!
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            dir.rename_replace_within(from, to)
        },
    )
    .expect_err("double failure must return error");
    assert_eq!(err.status, 500);
    let mut raw_resp = Vec::new();
    http::write_response(&mut raw_resp, &err, false).unwrap();
    let body_text = String::from_utf8_lossy(&raw_resp);
    assert!(
        !body_text.to_ascii_lowercase().contains("preserved"),
        "failed rollback must NEVER claim previous bezel was preserved: {body_text}"
    );
    assert!(
        body_text.to_ascii_lowercase().contains("could not restore"),
        "failed rollback must report restore failure clearly: {body_text}"
    );

    // The `.rollback-*` backup file MUST still exist on disk with the intact previous PNG bytes!
    let backups: Vec<_> = std::fs::read_dir(&pack_path)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".rollback"))
        .collect();
    assert_eq!(backups.len(), 1, "rollback PNG backup must NOT be deleted when restore fails");
    assert_eq!(
        std::fs::read(backups[0].path()).unwrap(),
        orig_png,
        "preserved rollback backup must contain the exact previous PNG bytes"
    );

    // Even in this post-double-failure state (v2 PNG + stale v1 `.info`), `info_frame` detects the digest
    // mismatch and resolves v2's true alpha hole instead of returning v1's mismatched hole!
    let (_, resolved_hole) = bezel::find_pack_frame_in(&[frames_root], "gba", (640, 480)).unwrap();
    assert_eq!(
        resolved_hole, hole_v2,
        "stale v1 .info digest mismatch must fall back to v2 PNG's own hole, never mix v2 PNG with v1 hole"
    );
}

fn make_coloured_bezel_png(w: u32, h: u32, hole: Rect, rgb: [u8; 3]) -> Vec<u8> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let inside = x >= hole.x && x < hole.x + hole.w && y >= hole.y && y < hole.y + hole.h;
            let i = ((y * w + x) * 4) as usize;
            if inside {
                rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&rgba).unwrap();
    }
    out
}

fn pixel_at(b: &bezel::Bezel, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * b.w + x) * 4) as usize;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2], b.rgba[i + 3]]
}

#[test]
fn bezel_single_read_snapshot_prevents_pixel_hole_mismatch_across_concurrent_upload() {
    use pocket_ui::frame_cache;

    let h = WebHarness::new("bezel-single-read");
    let hole_v1 = Rect { x: 60, y: 40, w: 400, h: 300 };
    let hole_v2 = Rect { x: 180, y: 140, w: 400, h: 300 };
    let red = [220, 40, 40];
    let blue = [40, 80, 220];
    let bezel_v1 = make_coloured_bezel_png(640, 480, hole_v1, red);
    let bezel_v2 = make_coloured_bezel_png(640, 480, hole_v2, blue);

    // Upload v1 (640x480, RED bezel, hole_v1).
    let r1 = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v1);
    assert_eq!(r1.status, 200);

    let frames_root = h.ctx.shared.data_dir.join("frames");
    let resolved_v1 = bezel::find_pack_frame_resolved_in(&[frames_root.clone()], "gba", (640, 480))
        .expect("v1 bezel resolved");
    assert_eq!(resolved_v1.hole, hole_v1);
    assert!(resolved_v1.png.is_some(), "resolved bezel must carry in-RAM PNG bytes");
    let recipe_v1 = resolved_v1.to_recipe();

    // A second completely successful upload replaces gba.png + gba.info with same-sized v2 (BLUE, hole_v2)
    // BEFORE Recipe::make() / frame_cache::fetch() decodes recipe_v1!
    let r2 = h.auth_post("/api/frames/upload?system=gba&pack=custom", "image/png", &bezel_v2);
    assert_eq!(r2.status, 200);

    let cache_dir = temp_dir("bezel-single-read-cache");
    let (decoded_v1, key_v1) = frame_cache::fetch(&recipe_v1, Some(&cache_dir));
    let decoded_v1 = decoded_v1.expect("recipe_v1 must decode from in-RAM snapshot");
    assert_eq!(decoded_v1.hole, hole_v1);
    // Pixel (80, 60) is inside hole_v1 (transparent) and outside hole_v2 (opaque blue in v2).
    assert_eq!(pixel_at(&decoded_v1, 80, 60), [0, 0, 0, 0], "v1 hole must stay transparent, never v2 blue");
    // Pixel (540, 400) is opaque RED in v1 and transparent inside hole_v2.
    assert_eq!(pixel_at(&decoded_v1, 540, 400), [220, 40, 40, 255], "recipe_v1 must decode v1 red pixels, never reopen v2");

    // Removing the file on disk still decodes recipe_v1 from its snapshot (zero second file open).
    let pack_path = frames_root.join("custom");
    let v2_png_bytes = std::fs::read(pack_path.join("gba.png")).unwrap();
    let v2_info_bytes = std::fs::read(pack_path.join("gba.info")).unwrap();
    std::fs::remove_file(pack_path.join("gba.png")).unwrap();
    let decoded_v1_again = recipe_v1.make().expect("must decode without reopening file on disk");
    assert_eq!(pixel_at(&decoded_v1_again, 540, 400), [220, 40, 40, 255]);

    // Restore v2 on disk and verify a fresh resolution decodes v2 with a distinct cache key.
    std::fs::write(pack_path.join("gba.png"), &v2_png_bytes).unwrap();
    std::fs::write(pack_path.join("gba.info"), &v2_info_bytes).unwrap();
    let resolved_v2 = bezel::find_pack_frame_resolved_in(&[frames_root], "gba", (640, 480))
        .expect("v2 bezel resolved");
    assert_eq!(resolved_v2.hole, hole_v2);
    let recipe_v2 = resolved_v2.to_recipe();
    let (decoded_v2, key_v2) = frame_cache::fetch(&recipe_v2, Some(&cache_dir));
    let decoded_v2 = decoded_v2.expect("recipe_v2 must decode");
    assert_ne!(key_v1, key_v2, "distinct PNG snapshots must produce distinct cache keys");
    assert_eq!(decoded_v2.hole, hole_v2);
    assert_eq!(pixel_at(&decoded_v2, 80, 60), [40, 80, 220, 255], "v2 bezel outside hole_v2 must be blue");
    assert_eq!(pixel_at(&decoded_v2, 540, 400), [0, 0, 0, 0], "v2 hole must be transparent");

    let _ = std::fs::remove_dir_all(&cache_dir);
}

#[test]
fn bezel_legacy_info_without_sha256_never_pairs_stale_hole_after_replace_or_double_failure() {
    use pocket_ui::fsutil::dirfd::DirFd;
    use pocket_ui::web::customize;
    use std::ffi::OsStr;

    let h = WebHarness::new("bezel-legacy-info");
    let hole_v1 = Rect { x: 60, y: 40, w: 400, h: 300 };
    let hole_v2 = Rect { x: 180, y: 140, w: 400, h: 300 };
    let bezel_v1 = bezel::validate_and_decode_bezel_png(&make_coloured_bezel_png(640, 480, hole_v1, [220, 40, 40])).unwrap();
    let bezel_v2 = bezel::validate_and_decode_bezel_png(&make_coloured_bezel_png(640, 480, hole_v2, [40, 80, 220])).unwrap();

    let frames_root = h.ctx.shared.data_dir.join("frames");
    let pack_path = frames_root.join("custom");
    std::fs::create_dir_all(&pack_path).unwrap();

    // Case 1: Legacy `.info` WITHOUT `png_sha256` left beside a same-sized newer PNG with a shifted hole.
    let legacy_info_v1 = bezel::info_json_for_hole(640, 480, hole_v1);
    assert!(
        !String::from_utf8_lossy(&legacy_info_v1).contains("png_sha256"),
        "legacy test fixture must omit png_sha256"
    );
    std::fs::write(pack_path.join("gba.png"), &bezel_v2.png).unwrap();
    std::fs::write(pack_path.join("gba.info"), &legacy_info_v1).unwrap();

    let resolved = bezel::find_pack_frame_resolved_in(&[frames_root.clone()], "gba", (640, 480))
        .expect("must resolve v2 hole from PNG bytes");
    assert_eq!(
        resolved.hole, hole_v2,
        "legacy hashless .info must not override the PNG's actual transparent cutout"
    );
    let decoded = resolved.to_recipe().make().expect("decode v2");
    assert_eq!(pixel_at(&decoded, 540, 400), [0, 0, 0, 0]);
    assert_eq!(pixel_at(&decoded, 80, 60), [40, 80, 220, 255]);

    // Case 2: Replacing an existing legacy hashless v1 pair via `commit_bezel_pair` when BOTH `.info`
    // publish and PNG rollback fail -> legacy `.info` stays untouched (still hashless) and reader
    // derives v2's actual transparent cutout from the in-RAM PNG bytes.
    std::fs::write(pack_path.join("gba.png"), &bezel_v1.png).unwrap();
    std::fs::write(pack_path.join("gba.info"), &legacy_info_v1).unwrap();
    let pack_fd = DirFd::open_root_no_follow(&pack_path).unwrap();
    let info_v2 = bezel::info_json_for_bezel(bezel_v2.w, bezel_v2.h, bezel_v2.hole, &bezel_v2.png);

    let mut png_swapped = false;
    let err = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "gba.png",
        &bezel_v2.png,
        "gba.info",
        &info_v2,
        || Ok(()),
        |dir, from, to| {
            if png_swapped {
                // Fail both `.info` publish AND `.rollback` restore after PNG was swapped.
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            let res = dir.rename_replace_within(from, to);
            if res.is_ok() && to == OsStr::new("gba.png") {
                png_swapped = true;
            }
            res
        },
    )
    .expect_err("double failure on legacy pair must return error");
    assert_eq!(err.status, 500);
    assert!(png_swapped, "PNG swap should have run");

    assert_eq!(
        std::fs::read(pack_path.join("gba.info")).unwrap(),
        legacy_info_v1,
        "legacy hashless .info must stay untouched before PNG swap"
    );
    let resolved_after = bezel::find_pack_frame_resolved_in(&[frames_root], "gba", (640, 480))
        .expect("v2 cutout still resolves cleanly after double failure");
    assert_eq!(resolved_after.hole, hole_v2);
    let decoded_after = resolved_after.to_recipe().make().expect("decode v2 after double failure");
    assert_eq!(pixel_at(&decoded_after, 540, 400), [0, 0, 0, 0]);
    assert_eq!(pixel_at(&decoded_after, 80, 60), [40, 80, 220, 255]);
}

#[test]
fn bezel_failed_png_swap_over_mismatched_legacy_info_preserves_image_b_and_window() {
    use pocket_ui::fsutil::dirfd::DirFd;
    use pocket_ui::web::customize;
    use std::ffi::OsStr;

    let h = WebHarness::new("bezel-legacy-failed-swap");
    let hole_a = Rect { x: 40, y: 30, w: 360, h: 270 };
    let hole_b = Rect { x: 200, y: 150, w: 360, h: 270 };
    let hole_c = Rect { x: 120, y: 90, w: 360, h: 270 };

    let blue = [40, 80, 220];
    let green = [40, 180, 60];
    let bezel_b = bezel::validate_and_decode_bezel_png(&make_coloured_bezel_png(640, 480, hole_b, blue)).unwrap();
    let bezel_c = bezel::validate_and_decode_bezel_png(&make_coloured_bezel_png(640, 480, hole_c, green)).unwrap();
    let legacy_info_a = bezel::info_json_for_hole(640, 480, hole_a);
    let info_c = bezel::info_json_for_bezel(bezel_c.w, bezel_c.h, bezel_c.hole, &bezel_c.png);

    let frames_root = h.ctx.shared.data_dir.join("frames");
    let pack_path = frames_root.join("custom");
    std::fs::create_dir_all(&pack_path).unwrap();
    let pack_fd = DirFd::open_root_no_follow(&pack_path).unwrap();

    // Starting state: image B's PNG sits beside image A's hashless legacy `.info`.
    std::fs::write(pack_path.join("gba.png"), &bezel_b.png).unwrap();
    std::fs::write(pack_path.join("gba.info"), &legacy_info_a).unwrap();

    let before = bezel::find_pack_frame_resolved_in(&[frames_root.clone()], "gba", (640, 480))
        .expect("before upload: resolves image B window");
    assert_eq!(before.hole, hole_b);

    // 1. Replacement upload of image C fails when renaming `gba.png`.
    let err_png = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "gba.png",
        &bezel_c.png,
        "gba.info",
        &info_c,
        || Ok(()),
        |dir, from, to| {
            if to == OsStr::new("gba.png") {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            dir.rename_replace_within(from, to)
        },
    )
    .expect_err("failed PNG swap must return an error");
    assert_eq!(err_png.status, 500);

    // After the failed PNG swap, both pixels and window must still belong to image B,
    // and the hashless legacy `.info` must remain untouched (never bound to image B with A's coordinates).
    assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), bezel_b.png);
    let after_png_fail = bezel::find_pack_frame_resolved_in(&[frames_root.clone()], "gba", (640, 480))
        .expect("after failed PNG swap: resolves image B");
    assert_eq!(after_png_fail.hole, hole_b, "window must still match image B after failed PNG swap");
    let decoded_b = after_png_fail.to_recipe().make().expect("decode image B after failed PNG swap");
    assert_eq!(decoded_b.hole, hole_b);
    assert_eq!(pixel_at(&decoded_b, 20, 20), [40, 80, 220, 255], "border pixels must still belong to image B");
    assert_eq!(pixel_at(&decoded_b, 80, 60), [40, 80, 220, 255], "image A hole region must stay opaque blue (image B)");
    assert_eq!(pixel_at(&decoded_b, 500, 380), [0, 0, 0, 0], "image B hole region must stay transparent");
    assert_eq!(std::fs::read(pack_path.join("gba.info")).unwrap(), legacy_info_a);

    // 2. Same starting state, but PNG rename succeeds, `.info` rename fails, and rollback restores image B.
    std::fs::write(pack_path.join("gba.png"), &bezel_b.png).unwrap();
    std::fs::write(pack_path.join("gba.info"), &legacy_info_a).unwrap();
    let mut png_swapped = false;
    let err_info = customize::commit_bezel_pair(
        &pack_fd,
        &[],
        "gba.png",
        &bezel_c.png,
        "gba.info",
        &info_c,
        || Ok(()),
        |dir, from, to| {
            if png_swapped && to == OsStr::new("gba.info") {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            let res = dir.rename_replace_within(from, to);
            if res.is_ok() && to == OsStr::new("gba.png") {
                png_swapped = true;
            }
            res
        },
    )
    .expect_err("failed .info publish after PNG swap must return an error");
    assert_eq!(err_info.status, 500);
    assert!(png_swapped, "PNG swap should have run and rolled back");

    assert_eq!(std::fs::read(pack_path.join("gba.png")).unwrap(), bezel_b.png);
    let after_rollback = bezel::find_pack_frame_resolved_in(&[frames_root], "gba", (640, 480))
        .expect("after rollback to image B: resolves image B");
    assert_eq!(after_rollback.hole, hole_b, "window must still match image B after rollback");
    let decoded_rb = after_rollback.to_recipe().make().expect("decode image B after rollback");
    assert_eq!(decoded_rb.hole, hole_b);
    assert_eq!(pixel_at(&decoded_rb, 80, 60), [40, 80, 220, 255]);
    assert_eq!(pixel_at(&decoded_rb, 500, 380), [0, 0, 0, 0]);
    assert_eq!(std::fs::read(pack_path.join("gba.info")).unwrap(), legacy_info_a);
}
