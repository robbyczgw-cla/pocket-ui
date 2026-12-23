//! Integration tests for Dual-Screen Live Map & Strategy Guide Reader (Slice 2A):
//! multi-map + `_shared/` discovery, symlink/traversal/oversize/pixel-bomb defenses,
//! schema v1 -> v2 bookmark migration and cross-resolution round-trip, zoom/pan math,
//! strict 2-image LRU eviction, and Markdown/lazy-text walkthrough handling.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pocket_ui::game_table::{
    self, GuideKind, ReaderViewport, Tab, MAX_GUIDE_IMAGE_BYTES, MAX_SHARED_GUIDES, STATE_VERSION,
};
use pocket_ui::image::Image;
use pocket_ui::live_guide::{
    decode_guide_image, DecodeTier, ImageCacheKey, ImageDecodeError, ImageLruCache, ImageViewport,
    LiveGuideState, ScrollPhysics, WalkthroughDoc, DIRTY_DEBOUNCE_MS, DOUBLE_TAP_ZOOM,
    MAX_CACHED_IMAGES, ZOOM_MAX, ZOOM_MIN, ZOOM_STEPS,
};
use pocket_ui::manual::Block;

// ---- Synthetic minimal image fixtures (zero copyrighted assets) -------------------------------------------------

fn minimal_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..(w * h) {
            data.extend_from_slice(&rgb);
        }
        writer.write_image_data(&data).unwrap();
    }
    out
}

fn minimal_jpeg(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
    for _ in 0..(usize::from(w) * usize::from(h)) {
        px.extend_from_slice(&rgb);
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 85)
        .encode(&px, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

/// Minimal valid WebP VP8L header claiming `(w, h)` pixels (used to test WebP discovery and header probing).
fn minimal_webp_vp8l_header(w: u32, h: u32) -> Vec<u8> {
    assert!((1..=16384).contains(&w) && (1..=16384).contains(&h));
    let bits: u32 = ((w - 1) & 0x3fff) | (((h - 1) & 0x3fff) << 14);
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8L");
    out.extend_from_slice(&8u32.to_le_bytes());
    out.push(0x2f);
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(&[0u8; 3]);
    out
}

/// Minimal WebP VP8X header claiming `(w, h)` pixels (24-bit dimensions, allows testing pixel bombs).
fn minimal_webp_vp8x_header(w: u32, h: u32) -> Vec<u8> {
    let wm1 = w - 1;
    let hm1 = h - 1;
    let mut out = Vec::with_capacity(30);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8X");
    out.extend_from_slice(&10u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&[wm1 as u8, (wm1 >> 8) as u8, (wm1 >> 16) as u8]);
    out.extend_from_slice(&[hm1 as u8, (hm1 >> 8) as u8, (hm1 >> 16) as u8]);
    out
}

/// Tiny crafted PNG claiming huge IHDR dimensions (`w` x `h`) to verify OOM rejection before allocation.
fn crafted_png_bomb(w: u32, h: u32) -> Vec<u8> {
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32fast::hash(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &[0x78, 0x9c, 0x63, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01]);
    chunk(&mut out, b"IEND", &[]);
    out
}

// ---- 1. Multi-Map + _shared/ Discovery --------------------------------------------------------------------------

#[test]
fn discovers_multi_maps_and_shared_charts_in_deterministic_order() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let roms = tmp.path().join("roms");
    let rom_dir = roms.join("gba");
    std::fs::create_dir_all(&rom_dir).unwrap();
    let rom = rom_dir.join("Emerald.gba");
    std::fs::write(&rom, b"rom").unwrap();

    // 1. Card map from ScreenScraper (<data>/maps/gba/Emerald.png) must appear first.
    let card_map_dir = data.join("maps/gba");
    std::fs::create_dir_all(&card_map_dir).unwrap();
    std::fs::write(card_map_dir.join("Emerald.png"), minimal_png(16, 16, [10, 120, 40])).unwrap();

    // 2. Game-specific guides and maps under <data>/guides/gba/ and subfolder Emerald/.
    let gdir = game_table::guides_dir(&data, "gba");
    let sub = gdir.join("Emerald");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(gdir.join("Emerald.map.jpg"), minimal_jpeg(16, 16, [40, 80, 180])).unwrap();
    std::fs::write(gdir.join("Emerald.types.webp"), minimal_webp_vp8l_header(32, 24)).unwrap();
    // Sequel file with same prefix must NOT match Emerald!
    std::fs::write(gdir.join("Emerald 2.png"), minimal_png(16, 16, [255, 0, 0])).unwrap();
    // Subfolder natural sort check: map2 before map10.
    std::fs::write(sub.join("map10_league.png"), minimal_png(16, 16, [100, 100, 100])).unwrap();
    std::fs::write(sub.join("map2_hoenn.png"), minimal_png(16, 16, [20, 200, 60])).unwrap();
    std::fs::write(sub.join("walkthrough.md"), "# Hoenn\n\n## Littleroot\nStart here.\n").unwrap();

    // 3. SD-card friendly <roms_root>/Guides/gba/ and beside-ROM map.
    let rom_guides = roms.join("Guides/gba");
    std::fs::create_dir_all(&rom_guides).unwrap();
    std::fs::write(rom_guides.join("Emerald.cave.jpg"), minimal_jpeg(16, 16, [80, 60, 40])).unwrap();
    std::fs::write(rom_dir.join("Emerald.map.png"), minimal_png(16, 16, [50, 90, 140])).unwrap();
    // Save-state screenshot beside the ROM must NOT be treated as a map!
    std::fs::write(rom_dir.join("Emerald.state0.png"), minimal_png(16, 16, [0, 0, 0])).unwrap();

    // 4. Shared charts in Guides/gba/_shared/ and Guides/_shared/ (plus cap check at MAX_SHARED_GUIDES = 8).
    let sys_shared = gdir.join("_shared");
    let global_shared = data.join("guides/_shared");
    std::fs::create_dir_all(&sys_shared).unwrap();
    std::fs::create_dir_all(&global_shared).unwrap();
    std::fs::write(sys_shared.join("01_type_chart.png"), minimal_png(32, 32, [200, 180, 40])).unwrap();
    std::fs::write(sys_shared.join("type_table.md"), "# Type Matchups\n\n| Attack | Strong |\n|---|---|\n| Water | Fire |\n").unwrap();
    for i in 1..=10 {
        std::fs::write(global_shared.join(format!("chart_{i:02}.png")), minimal_png(16, 16, [i as u8 * 20, 50, 50])).unwrap();
    }

    let bundle = game_table::discover(&data, "gba", &rom, "en", false);
    assert!(bundle.has_content());
    assert!(bundle.has_map());
    assert!(bundle.has_text_guide());

    let map_names: Vec<&str> = bundle.map_guides.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(map_names[0], "Emerald.png", "ScreenScraper card map comes first");
    assert!(!map_names.contains(&"Emerald 2.png"), "sequel image must not collide with Emerald");
    assert!(!map_names.contains(&"Emerald.state0.png"), "save-state screenshot beside ROM must not be picked up");

    // Verify natural sorting inside the game's subfolder (map2 before map10).
    let pos2 = map_names.iter().position(|&n| n == "map2_hoenn.png").expect("map2 discovered");
    let pos10 = map_names.iter().position(|&n| n == "map10_league.png").expect("map10 discovered");
    assert!(pos2 < pos10, "natural sort must place map2 before map10: {map_names:?}");
    assert!(map_names.contains(&"Emerald.types.webp"), "WebP chart must be discovered");
    assert!(map_names.contains(&"Emerald.cave.jpg"), "SD-card Guides/ folder image must be discovered");

    // Shared charts must come strictly AFTER all game-specific maps and be capped at MAX_SHARED_GUIDES.
    let first_shared = bundle.map_guides.iter().position(|g| g.shared).expect("shared maps present");
    assert!(bundle.map_guides[..first_shared].iter().all(|g| !g.shared));
    assert!(bundle.map_guides[first_shared..].iter().all(|g| g.shared));
    let shared_map_count = bundle.map_guides.iter().filter(|g| g.shared).count();
    assert_eq!(shared_map_count, MAX_SHARED_GUIDES, "shared maps must be capped at {MAX_SHARED_GUIDES}");
    assert_eq!(bundle.map_guides[first_shared].name, "01_type_chart.png", "system _shared comes before global _shared");

    // Shared Markdown table also merges after game-specific walkthroughs.
    let guide_names: Vec<&str> = bundle.text_guides.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(guide_names, vec!["walkthrough.md", "type_table.md"]);
    assert!(!bundle.text_guides[0].shared);
    assert!(bundle.text_guides[1].shared);

    // WebP and JPEG dimension probing matches synthetic headers.
    assert_eq!(game_table::probe_image_dimensions(&gdir.join("Emerald.types.webp")), Some((32, 24)));
    assert_eq!(game_table::probe_image_dimensions(&gdir.join("Emerald.map.jpg")), Some((16, 16)));
    assert_eq!(game_table::probe_image_dimensions(&card_map_dir.join("Emerald.png")), Some((16, 16)));
}

// ---- 2. Symlink, Path Traversal & Oversize / Pixel-Bomb Defenses ------------------------------------------------

#[cfg(unix)]
#[test]
fn rejects_symlinks_directory_escapes_path_traversal_and_oversize_bombs() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let outside = tmp.path().join("outside");
    let rom_dir = tmp.path().join("roms/snes");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&rom_dir).unwrap();

    let secret_png = outside.join("secret.png");
    let secret_txt = outside.join("secret.txt");
    std::fs::write(&secret_png, minimal_png(16, 16, [255, 0, 255])).unwrap();
    std::fs::write(&secret_txt, "top secret").unwrap();

    let rom = rom_dir.join("Zelda.sfc");
    std::fs::write(&rom, b"rom").unwrap();

    let gdir = game_table::guides_dir(&data, "snes");
    std::fs::create_dir_all(&gdir).unwrap();
    // 1. Direct file symlink in guides dir.
    std::os::unix::fs::symlink(&secret_png, gdir.join("Zelda.map.png")).unwrap();
    // 2. Directory symlink for the game's subfolder (`Guides/snes/Zelda` -> outside).
    std::os::unix::fs::symlink(&outside, gdir.join("Zelda")).unwrap();
    // 3. Directory symlink for `_shared` -> outside.
    std::os::unix::fs::symlink(&outside, gdir.join("_shared")).unwrap();
    // 4. Symlink inside `<data>/maps/snes/`.
    let maps_dir = data.join("maps/snes");
    std::fs::create_dir_all(&maps_dir).unwrap();
    std::os::unix::fs::symlink(&secret_png, maps_dir.join("Zelda.png")).unwrap();
    // 5. Real file + crafted pixel-bomb + WebP pixel-bomb + oversized byte file.
    std::fs::write(gdir.join("Zelda.real.png"), minimal_png(16, 16, [10, 200, 10])).unwrap();
    std::fs::write(gdir.join("Zelda.bomb.png"), crafted_png_bomb(100, 50_000_000)).unwrap();
    std::fs::write(gdir.join("Zelda.bomb.webp"), minimal_webp_vp8x_header(12000, 12000)).unwrap();

    let bundle = game_table::discover(&data, "snes", &rom, "en", false);
    let names: Vec<&str> = bundle.map_guides.iter().map(|g| g.name.as_str()).collect();
    assert!(!names.contains(&"Zelda.map.png"), "file symlink must be rejected");
    assert!(!names.contains(&"Zelda.png"), "card-map symlink must be rejected");
    assert!(!names.contains(&"secret.png"), "directory symlink escape must never be traversed");
    assert!(bundle.text_guides.is_empty(), "directory symlink must never leak outside text files");

    // Real map is valid; PNG bomb and WebP bomb are flagged too_large.
    let real = bundle.map_guides.iter().find(|g| g.name == "Zelda.real.png").expect("real map found");
    assert!(!real.too_large);
    let png_bomb = bundle.map_guides.iter().find(|g| g.name == "Zelda.bomb.png").expect("png bomb listed as too_large");
    assert!(png_bomb.too_large, "PNG claiming 100x50M pixels must be flagged too_large before decode");
    let webp_bomb = bundle.map_guides.iter().find(|g| g.name == "Zelda.bomb.webp").expect("webp bomb listed as too_large");
    assert!(webp_bomb.too_large, "WebP claiming 12000x12000 pixels must be flagged too_large");

    // Direct decode guards reject symlinks, traversal paths, and pixel bombs before allocation.
    assert_eq!(
        decode_guide_image(&gdir.join("Zelda.map.png"), DecodeTier::Fit, true).unwrap_err(),
        ImageDecodeError::SymlinkOrMissing
    );
    assert_eq!(
        decode_guide_image(&gdir.join("../outside/secret.png"), DecodeTier::Fit, true).unwrap_err(),
        ImageDecodeError::SymlinkOrMissing
    );
    assert_eq!(
        decode_guide_image(&gdir.join("Zelda.bomb.png"), DecodeTier::Fit, true).unwrap_err(),
        ImageDecodeError::PixelLimitExceeded
    );
    assert_eq!(
        decode_guide_image(&gdir.join("Zelda.bomb.webp"), DecodeTier::Fit, true).unwrap_err(),
        ImageDecodeError::PixelLimitExceeded
    );

    // Oversized file (> MAX_GUIDE_IMAGE_BYTES) is rejected by byte limit without reading full contents.
    let huge = gdir.join("Zelda.huge.png");
    let f = std::fs::File::create(&huge).unwrap();
    f.set_len(MAX_GUIDE_IMAGE_BYTES + 1024).unwrap();
    assert!(!game_table::image_within_limits(&huge, MAX_GUIDE_IMAGE_BYTES + 1024, true));
    assert_eq!(
        decode_guide_image(&huge, DecodeTier::Fit, true).unwrap_err(),
        ImageDecodeError::TooLarge
    );

    // Path traversal in system name stays strictly inside `<data>/guides/`.
    let evil_maps = game_table::discover_maps(&data, "../../outside", &rom);
    assert!(evil_maps.is_empty(), "traversal system name must never escape data_dir");

    // Web guide upload still strictly rejects images (only .txt, .md, .pdf).
    assert!(game_table::save_uploaded_guide(&data, "snes", &rom, "map.png", &minimal_png(8, 8, [1, 2, 3])).is_err());
}

// ---- 3. Schema v1 -> v2 Bookmark Migration & Cross-Resolution Round-Trip ----------------------------------------

#[test]
fn schema_v1_bookmarks_migrate_losslessly_to_v2_and_survive_resolution_change() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let rom = tmp.path().join("roms/gba/Metroid.gba");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"rom").unwrap();

    // Seed two maps and two guides so LiveGuideState can restore them.
    let gdir = game_table::guides_dir(&data, "gba");
    std::fs::create_dir_all(&gdir).unwrap();
    std::fs::write(gdir.join("Metroid.map1.png"), minimal_png(64, 48, [30, 60, 90])).unwrap();
    std::fs::write(gdir.join("Metroid.map2.png"), minimal_png(64, 48, [90, 60, 30])).unwrap();
    std::fs::write(gdir.join("Metroid.md"), "# Brinstar\nLine 1\nLine 2\n## Kraid\nFight tips.\n").unwrap();

    // Write a raw legacy Schema-v1 JSON file directly to disk (no v2 keys!).
    let state_file = game_table::state_path(&data, "gba", &rom);
    std::fs::create_dir_all(state_file.parent().unwrap()).unwrap();
    let v1_json = r#"{
        "version": 1,
        "note": "Use Ice Beam on Metroids",
        "manual_page": 5,
        "guide_line": 3,
        "active_guide": "Metroid.md",
        "active_tab": "guide"
    }"#;
    std::fs::write(&state_file, v1_json).unwrap();

    // Load v1 file: all v1 fields stay intact, v2 viewports initialize to centered 1.0x fit.
    let loaded_v1 = game_table::load_state(&data, "gba", &rom);
    assert_eq!(loaded_v1.version, 1);
    assert_eq!(loaded_v1.note, "Use Ice Beam on Metroids");
    assert_eq!(loaded_v1.manual_page, 5);
    assert_eq!(loaded_v1.guide_line, 3);
    assert_eq!(loaded_v1.guide_subline, 0);
    assert_eq!(loaded_v1.active_guide.as_deref(), Some("Metroid.md"));
    assert_eq!(loaded_v1.active_tab, Some(Tab::Guide));
    assert_eq!(loaded_v1.map_index, 0);
    assert_eq!(loaded_v1.active_map, None);
    assert_eq!(loaded_v1.map_view, ReaderViewport::default());
    assert_eq!(loaded_v1.manual_view, ReaderViewport::default());

    // Open LiveGuideState on a 1024x768 panel (RG DS Plus), switch to Map 2, zoom & pan, scroll guide.
    let bundle = game_table::discover(&data, "gba", &rom, "en", false);
    let mut reader = LiveGuideState::open(&bundle, 12);
    assert_eq!(reader.tab, Tab::Guide);
    assert_eq!(reader.manual_page, 5);
    assert_eq!(reader.guide_line, 3);

    assert!(reader.select_tab(Tab::Map, 1000));
    assert!(reader.select_map(1, 1100));
    reader.pinch_map(260.0, 200.0, 2.5, (1000, 800), (1024, 768), 1200);
    reader.pan_map(-120.0, 80.0, (1000, 800), (1024, 768), 1300);
    reader.set_guide_position(4, 2, 1400);

    // Debounce guard: no flush before DIRTY_DEBOUNCE_MS, ready once quiet window elapses.
    assert!(reader.is_dirty());
    assert!(!reader.should_flush(1400 + DIRTY_DEBOUNCE_MS - 1));
    assert!(reader.should_flush(1400 + DIRTY_DEBOUNCE_MS));

    // Meanwhile, web companion edits the note on disk; selective v2 merge must preserve it!
    game_table::update_state(&data, "gba", &rom, |s| s.note = "Phone updated note".into()).unwrap();
    let merged = game_table::apply_session_update(&data, "gba", &rom, &reader.session_update()).unwrap();
    reader.mark_flushed();
    assert!(!reader.is_dirty());

    assert_eq!(merged.version, STATE_VERSION);
    assert_eq!(merged.note, "Phone updated note", "concurrent phone note must survive v2 bookmark flush");
    assert_eq!(merged.active_tab, Some(Tab::Map));
    assert_eq!(merged.map_index, 1);
    assert_eq!(merged.active_map.as_deref(), Some("Metroid.map2.png"));
    assert_eq!(merged.guide_line, 4);
    assert_eq!(merged.guide_subline, 2);
    assert!(merged.map_view.zoom() > 2.4 && merged.map_view.zoom() <= 2.6);

    // Reopen on a different display resolution (1920x1080 Retroid Duo) and verify exact bookmark restoration.
    let bundle2 = game_table::discover(&data, "gba", &rom, "en", false);
    let mut restored = LiveGuideState::open(&bundle2, 12);
    assert_eq!(restored.tab, Tab::Map);
    assert_eq!(restored.map_index, 1);
    assert_eq!(restored.active_map().map(|m| m.name.as_str()), Some("Metroid.map2.png"));
    assert_eq!(restored.guide_line, 4);
    assert_eq!(restored.guide_subline, 2);
    assert!((restored.map_viewport.zoom - reader.map_viewport.zoom).abs() < 0.005);
    assert!((restored.map_viewport.pan_x - reader.map_viewport.pan_x).abs() < 0.005);
    assert!((restored.map_viewport.pan_y - reader.map_viewport.pan_y).abs() < 0.005);
    // Clamping on the new 1920x1080 panel keeps the draw rect completely valid with zero empty borders.
    let rect = restored.map_viewport.draw_rect((1000, 800), (1920, 1080));
    assert!(rect.w > 1920.0 * 0.5 && rect.h > 1080.0);
    assert!(rect.y <= 0.01 && rect.y + rect.h >= 1080.0 - 0.01);

    // Out-of-bounds / corrupt JSON values clamp cleanly on load without panicking.
    std::fs::write(
        &state_file,
        r#"{"version":2,"map_view":{"zoom_milli":0,"pan_x_milli":9999,"pan_y_milli":65535},"manual_view":{"zoom_milli":50000}}"#,
    )
    .unwrap();
    let clamped = game_table::load_state(&data, "gba", &rom);
    assert_eq!(clamped.map_view.zoom_milli, 1000);
    assert_eq!(clamped.map_view.pan_x_milli, 1000);
    assert_eq!(clamped.map_view.pan_y_milli, 1000);
    assert_eq!(clamped.manual_view.zoom_milli, 4000);
    assert_eq!(clamped.manual_view.pan_x_milli, 500);
    let non_finite = ReaderViewport::from_normalized(f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    assert_eq!(non_finite, ReaderViewport::default());
    restored.set_screen_off(true);
    assert!(!restored.has_live_content());
    assert!(!restored.needs_frame());
    restored.set_screen_off(false);
    assert!(restored.has_live_content());
}

// ---- 4. Zoom & Pan Clamping Math --------------------------------------------------------------------------------

#[test]
fn viewport_zoom_around_pins_focal_point_and_clamps_pan_without_margins() {
    let img = (1600u32, 1200u32);
    let view = (1024u32, 768u32);
    let mut vp = ImageViewport::default();

    // At 1.0x fit, panning must always clamp back to centered (0.5, 0.5).
    vp.pan_by(500.0, -400.0, img, view);
    assert_eq!((vp.zoom, vp.pan_x, vp.pan_y), (ZOOM_MIN, 0.5, 0.5));

    // Pinch zoom around focal point (300, 200): the image coordinate under (300, 200) must stay pinned!
    let before = vp.draw_rect(img, view);
    let u_before = (300.0 - before.x) / before.w;
    let v_before = (200.0 - before.y) / before.h;

    vp.zoom_around(300.0, 200.0, 2.5, img, view);
    assert!((vp.zoom - 2.5).abs() < 1e-4);
    let after = vp.draw_rect(img, view);
    let u_after = (300.0 - after.x) / after.w;
    let v_after = (200.0 - after.y) / after.h;
    assert!((u_before - u_after).abs() < 1e-3, "focal X drifted: {u_before} vs {u_after}");
    assert!((v_before - v_after).abs() < 1e-3, "focal Y drifted: {v_before} vs {v_after}");

    // Extreme pan in all four directions must never expose empty margins outside the image.
    for (dx, dy) in [(99_999.0, 99_999.0), (-99_999.0, -99_999.0), (99_999.0, -99_999.0), (-99_999.0, 99_999.0)] {
        vp.pan_by(dx, dy, img, view);
        let r = vp.draw_rect(img, view);
        assert!(r.x <= 0.01, "left margin exposed: x={}", r.x);
        assert!(r.y <= 0.01, "top margin exposed: y={}", r.y);
        assert!(r.x + r.w >= view.0 as f32 - 0.01, "right margin exposed: right={}", r.x + r.w);
        assert!(r.y + r.h >= view.1 as f32 - 0.01, "bottom margin exposed: bottom={}", r.y + r.h);
    }

    // Zoom upper and lower clamps.
    vp.zoom_around(512.0, 384.0, 100.0, img, view);
    assert_eq!(vp.zoom, ZOOM_MAX);
    vp.zoom_around(512.0, 384.0, 0.001, img, view);
    assert_eq!(vp.zoom, ZOOM_MIN);
    assert_eq!((vp.pan_x, vp.pan_y), (0.5, 0.5));

    // Double-tap toggles 1.0x <-> DOUBLE_TAP_ZOOM.
    vp.double_tap_at(512.0, 384.0, img, view);
    assert!((vp.zoom - DOUBLE_TAP_ZOOM).abs() < 1e-4);
    vp.double_tap_at(512.0, 384.0, img, view);
    assert_eq!(vp.zoom, ZOOM_MIN);

    // Discrete single-finger step buttons walk ZOOM_STEPS cleanly.
    for &expected in &ZOOM_STEPS[1..] {
        vp.step_zoom_in(img, view);
        assert!((vp.zoom - expected).abs() < 1e-4);
    }
    for &expected in ZOOM_STEPS[..ZOOM_STEPS.len() - 1].iter().rev() {
        vp.step_zoom_out(img, view);
        assert!((vp.zoom - expected).abs() < 1e-4);
    }
}

// ---- 5. Strict 2-Image Decode LRU Cache & 1 GB RAM Bound --------------------------------------------------------

#[test]
fn lru_cache_strictly_caps_at_two_images_and_evicts_least_recently_used() {
    let tmp = tempfile::tempdir().unwrap();
    let paths: Vec<PathBuf> = (0..6)
        .map(|i| {
            let p = tmp.path().join(format!("map_{i}.{}", if i % 2 == 0 { "png" } else { "jpg" }));
            let bytes = if i % 2 == 0 {
                minimal_png(32, 24, [i as u8 * 40, 80, 160])
            } else {
                minimal_jpeg(32, 24, [160, 80, i as u8 * 40])
            };
            std::fs::write(&p, bytes).unwrap();
            p
        })
        .collect();

    // Even if a caller asks for 10 slots, the cache enforces the hard MAX_CACHED_IMAGES (2) cap!
    let mut cache = ImageLruCache::new(10, 24 * 1024 * 1024);
    assert_eq!(cache.capacity(), MAX_CACHED_IMAGES);
    assert_eq!(cache.capacity(), 2);

    // Load A, then B: both fit (0 evictions).
    let img_a = cache.get_or_load(&paths[0], DecodeTier::Fit, true).unwrap();
    assert_eq!((img_a.w, img_a.h), (32, 24));
    let _img_b = cache.get_or_load(&paths[1], DecodeTier::Fit, true).unwrap();
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.evictions(), 0);
    assert_eq!(cache.misses(), 2);

    // Touch A -> A becomes MRU, B becomes LRU.
    let hit_a = cache.get_or_load(&paths[0], DecodeTier::Fit, true).unwrap();
    assert!(Arc::ptr_eq(&img_a, &hit_a));
    assert_eq!(cache.hits(), 1);
    assert_eq!(cache.keys_mru_to_lru()[0].path, paths[0]);
    assert_eq!(cache.keys_mru_to_lru()[1].path, paths[1]);

    // Load C -> B (least recently used) must be evicted, A must stay!
    let _img_c = cache.get_or_load(&paths[2], DecodeTier::Fit, true).unwrap();
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.evictions(), 1);
    assert!(cache.contains(&ImageCacheKey::new(&paths[0], DecodeTier::Fit)), "MRU entry A must survive");
    assert!(cache.contains(&ImageCacheKey::new(&paths[2], DecodeTier::Fit)), "new entry C must be cached");
    assert!(!cache.contains(&ImageCacheKey::new(&paths[1], DecodeTier::Fit)), "LRU entry B must be evicted");

    // Sweep across all 6 maps repeatedly: entry count NEVER exceeds 2 and byte count stays strictly bounded.
    let single_bytes = 32 * 24 * 4;
    for p in &paths {
        let _ = cache.get_or_load(p, DecodeTier::Fit, true).unwrap();
        assert!(cache.len() <= MAX_CACHED_IMAGES, "LRU cache exceeded 2 images: {}", cache.len());
        assert!(cache.total_bytes() <= 2 * single_bytes, "RAM grew unexpectedly: {}", cache.total_bytes());
    }

    // Tight byte ceiling evicts to keep total_bytes <= max_bytes and refuses images larger than the cap.
    let mut tight = ImageLruCache::new(2, 4096);
    let ok_img = Arc::new(Image { w: 32, h: 24, px: vec![0; 32 * 24] }); // 3072 bytes
    let too_big = Arc::new(Image { w: 64, h: 64, px: vec![0; 64 * 64] }); // 16384 bytes
    assert!(tight.insert(ImageCacheKey::new(Path::new("a.png"), DecodeTier::Fit), Arc::clone(&ok_img)));
    assert_eq!(tight.total_bytes(), 3072);
    assert!(tight.insert(ImageCacheKey::new(Path::new("b.png"), DecodeTier::Fit), Arc::clone(&ok_img)));
    assert_eq!(tight.len(), 1, "second 3072-byte image must evict first to respect 4096-byte ceiling");
    assert_eq!(tight.total_bytes(), 3072);
    assert!(!tight.insert(ImageCacheKey::new(Path::new("huge.png"), DecodeTier::Fit), too_big));
    assert!(tight.total_bytes() <= tight.max_bytes());

    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.total_bytes(), 0);
}

// ---- 6. Markdown Walkthrough Sections, Lazy Plain-Text Wrapping & 0 Hz Idle Physics -----------------------------

#[test]
fn walkthrough_parses_markdown_sections_wraps_plain_text_lazily_and_settles_to_zero_hz_idle() {
    let md = "\
# Chapter 1: Starting Town
Welcome to the valley.

<!--
## Hidden Comment Heading
-->

```
# Not a heading inside code
```

## Boss 1: Forest Guardian

| Weakness | Damage |
|---|---|
| Fire | 2x |
| Ice | 1x |

## Boss 2: Cavern Drake
Bring potions.
";

    let doc = WalkthroughDoc::from_guide_file(GuideKind::Markdown, md);
    assert!(doc.is_markdown);
    assert!(doc.blocks.iter().any(|b| matches!(b, Block::Table { .. })), "Markdown table must be parsed");
    let titles: Vec<&str> = doc.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, vec!["Chapter 1: Starting Town", "Boss 1: Forest Guardian", "Boss 2: Cavern Drake"]);
    assert_eq!(doc.sections[0].source_line, 0);
    assert_eq!(doc.sections[1].source_line, 11);
    assert_eq!(doc.sections[2].source_line, 18);
    assert_eq!(doc.next_section(0).map(|s| s.source_line), Some(11));
    assert_eq!(doc.next_section(11).map(|s| s.source_line), Some(18));
    assert_eq!(doc.next_section(18), None);
    assert_eq!(doc.prev_section(18).map(|s| s.source_line), Some(11));
    assert_eq!(doc.prev_section(0), None);

    // 200 KB plain-text walkthrough opens with 0 wrapped lines and wraps only visible lines on demand.
    let big_txt = (0..2500)
        .map(|i| format!("Line {i:04}: walk north across the wooden bridge and check the chest behind the waterfall."))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(big_txt.len() > 200_000);
    let mut txt_doc = WalkthroughDoc::from_guide_file(GuideKind::Text, &big_txt);
    assert_eq!(txt_doc.cached_wrap_count(), 0, "opening a 200 KB guide must not wrap upfront");
    let wrapped = txt_doc.wrap_line(42, 200, &mut |s| s.chars().count() as i32 * 8);
    assert!(wrapped.len() >= 2);
    assert_eq!(wrapped[0].source_line, 42);
    assert_eq!(txt_doc.cached_wrap_count(), 1, "only the requested source line is cached");

    // Fling scroll physics decays smoothly and stops cleanly at 0 Hz idle.
    let mut phys = ScrollPhysics::default();
    assert!(!phys.is_animating());
    phys.begin_drag();
    assert!(phys.is_animating());
    phys.end_drag_with_fling(1200.0);
    assert!(phys.is_animating());
    let mut moved = 0.0f32;
    for _ in 0..120 {
        moved += phys.step(1.0 / 60.0);
    }
    assert!(moved > 100.0, "fling should scroll meaningfully");
    assert!(!phys.is_animating(), "fling must settle cleanly to 0 Hz idle");
    assert_eq!(phys.step(1.0 / 60.0), 0.0);
}
