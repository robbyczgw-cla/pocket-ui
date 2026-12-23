//! Behavioral, persistence, focus-safety, LRU-cap, and multi-resolution render tests for the
//! dual-screen live map & strategy guide reader (Slices 2B Linux Sway & 2C Android lower reading).

use std::path::Path;
use std::sync::Arc;

use pocket_ui::font_style::{self, FontStyle};
use pocket_ui::game_table::{self, Tab};
use pocket_ui::gfx::Canvas;
use pocket_ui::guide_bookmark;
use pocket_ui::live_guide::{DecodeTier, ImageLruCache, WalkthroughDoc, DIRTY_DEBOUNCE_MS, MAX_CACHED_IMAGES};
use pocket_ui::live_guide_view::{ControlId, LiveGuideView, TouchOutcome};
use pocket_ui::lower_reading;
use pocket_ui::palette;
use pocket_ui::second_screen::{self, Power, HOSTED};
use pocket_ui::settings::TextSize;
use pocket_ui::text::Text;
use pocket_ui::touch::Phase;
use pocket_ui::type_scale;

/// Writes a valid synthetic PNG with a colorful map-like grid + landmark pattern so visual proofs and decode tests
/// verify crisp real pixels without shipping any third-party game art.
fn write_synthetic_map_png(path: &Path, w: u32, h: u32, seed: u8) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut rgb = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 3) as usize;
            let border = x < 6 || y < 6 || x >= w - 6 || y >= h - 6;
            let grid = x % 48 < 2 || y % 48 < 2;
            let road = (y as i32 - (h as i32 / 2 + ((x as f32 * 0.025).sin() * 40.0) as i32)).abs() < 8;
            let landmark = ((x as i32 - (w as i32 / 3)).pow(2) + (y as i32 - (h as i32 / 3)).pow(2)) < 480;
            let boss_room = ((x as i32 - (w as i32 * 3 / 4)).pow(2) + (y as i32 - (h as i32 * 2 / 3)).pow(2)) < 620;
            let (r, g, b) = if border {
                (212, 180, 120)
            } else if boss_room {
                (224, 96, 76)
            } else if landmark {
                (244, 206, 98)
            } else if road {
                (176, 152, 118)
            } else if grid {
                (52, 74, 82)
            } else {
                let wave = ((x / 16 + y / 16 + seed as u32) % 3) as u8;
                match seed % 2 {
                    0 => (32 + wave * 12, 78 + wave * 14, 62 + wave * 10),
                    _ => (46 + wave * 10, 56 + wave * 12, 92 + wave * 14),
                }
            };
            rgb[idx] = r;
            rgb[idx + 1] = g;
            rgb[idx + 2] = b;
        }
    }
    writer.write_image_data(&rgb).unwrap();
}

fn save_canvas_png(path: &Path, buf: &[u32], w: u32, h: u32) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for &px in buf {
        rgb.push(((px >> 16) & 0xff) as u8);
        rgb.push(((px >> 8) & 0xff) as u8);
        rgb.push((px & 0xff) as u8);
    }
    writer.write_image_data(&rgb).unwrap();
}

fn sample_markdown_guide() -> String {
    [
        "# Emerald Valley Walkthrough",
        "",
        "Welcome to the lower-screen live strategy guide. Keep this open while playing above.",
        "",
        "## Chapter 1: Forest Shrine",
        "",
        "- Speak with the lantern keeper near the south gate.",
        "- Collect the **Copper Key** behind the mossy pillar.",
        "- Equip the fire charm before entering the northern hall.",
        "",
        "> Tip: Double-tap any map image to zoom to 2.5x and drag to pan around landmarks.",
        "",
        "| Element | Strong Against | Weak Against |",
        "| --- | --- | --- |",
        "| Fire | Grass, Ice | Water, Rock |",
        "| Water | Fire, Rock | Grass, Electric |",
        "| Grass | Water, Rock | Fire, Ice |",
        "",
        "## Chapter 2: Sunken Citadel",
        "",
        "1. Drain the lower basin using the eastern valve.",
        "2. Cross the bridge to reach the Moon Crest chest.",
        "3. Save at the crystal before challenging the Guardian.",
        "",
        "```",
        "SECRET CODE: UP UP LEFT RIGHT A",
        "# Not a heading inside fenced code",
        "```",
        "",
        "## Chapter 3: Sky Spire",
        "",
        "Climb the three wind elevators and ring the golden bell at the summit.",
        "Bring at least five potions for the final encounter.",
    ]
    .join("\n")
}

/// Sway window placement and focus safety invariant:
/// - `rule_cmd` MUST keep `no_focus [app_id="pocket-ui-second"]` untouched so the lower reader never steals focus
///   from the running game on the upper screen.
/// - `power_cmds` MUST always finish with `focus output <top>`.
/// - `power_now` keeps one-screen games `Power::Lit` when `live_lower` is active, keeps DS/3DS `Power::Emulator`,
///   and powers `Power::Off` on sleep, Kids mode / Lower screen Off, or when the player taps `Off`.
#[test]
fn sway_no_focus_and_power_now_live_lower_gates() {
    let rule = second_screen::rule_cmd("DSI-1");
    assert!(
        rule.contains(r#"no_focus [app_id="pocket-ui-second"]"#),
        "lower reader window MUST stay no_focus on Sway: {rule}"
    );
    assert!(rule.contains("move container to output DSI-1"), "must move to lower panel: {rule}");
    assert!(rule.contains("fullscreen enable"), "must stay fullscreen on lower panel: {rule}");

    for (from, to) in [
        (Power::Off, Power::Lit),
        (Power::Lit, Power::Off),
        (Power::Lit, Power::Emulator),
        (Power::Emulator, Power::Lit),
    ] {
        let cmds = second_screen::power_cmds("DSI-2", "DSI-1", from, to);
        assert_eq!(
            cmds.last().map(String::as_str),
            Some("focus output DSI-2"),
            "upper game output must keep focus after transition {from:?} -> {to:?}: {cmds:?}"
        );
    }

    for one_screen in ["snes", "gba", "psx", HOSTED] {
        assert_eq!(second_screen::power_now(Some(one_screen), true, true, false, false, true), Power::Lit);
        assert_eq!(second_screen::power_now(Some(one_screen), true, true, false, false, false), Power::Off);
        assert_eq!(second_screen::power_now(Some(one_screen), false, true, false, false, true), Power::Off, "Lower screen Off / Kids mode");
        assert_eq!(second_screen::power_now(Some(one_screen), true, false, false, false, true), Power::Off, "Sleep wins");
    }
    for dual in ["nds", "3ds", "ndsiware"] {
        assert_eq!(
            second_screen::power_now(Some(dual), true, true, false, false, true),
            Power::Emulator,
            "{dual} emulator owns both panels even if live_lower is requested"
        );
    }
}

/// End-to-end touch workflow on Linux Sway `LiveGuideView`:
/// Map -> switch to `_shared/` chart -> double-tap zoom -> pan -> switch to Markdown Guide ->
/// jump to next `#`/`##` chapter -> scroll + fling decay to 0 Hz idle -> tap `Off` ->
/// flush Schema v2 bookmarks -> reopen at a different screen resolution (1024x768 -> 1920x1080) ->
/// verify exact tab, map, zoom/pan, active guide, and logical source line are restored.
#[test]
fn touch_workflow_bookmarks_and_zero_hz_idle_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let rom = data.join("roms/gba/Emerald Quest.gba");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"rom").unwrap();

    // Create 2 game-specific maps, 1 _shared chart, 1 Markdown guide, and a personal note.
    let guides_sys = game_table::guides_dir(data, "gba");
    let map1 = guides_sys.join("Emerald Quest.overworld.png");
    let map2 = guides_sys.join("Emerald Quest.dungeon.png");
    let shared_chart = guides_sys.join("_shared/Type_Chart.png");
    write_synthetic_map_png(&map1, 800, 600, 0);
    write_synthetic_map_png(&map2, 800, 600, 1);
    write_synthetic_map_png(&shared_chart, 640, 480, 2);

    let md_path = guides_sys.join("Emerald Quest.md");
    std::fs::write(&md_path, sample_markdown_guide()).unwrap();
    game_table::update_state(data, "gba", &rom, |s| {
        s.note = "Remember to pick up the Moon Crest before the Guardian fight.".into();
    })
    .unwrap();

    let bundle = game_table::discover(data, "gba", &rom, "en", false);
    assert_eq!(bundle.map_guides.len(), 3, "expected 2 game maps + 1 _shared chart");
    assert!(bundle.map_guides[2].shared, "_shared chart must be tagged shared and sorted after game maps");
    assert_eq!(bundle.text_guides.len(), 1);

    let mut view = LiveGuideView::open("Emerald Quest", &bundle, Vec::new());
    assert_eq!(view.state.tab, Tab::Map);

    // Strictly bounded 2-image LRU cache (RG DS Plus 1 GB RAM protection).
    let mut cache = ImageLruCache::new_small_memory();
    assert_eq!(cache.capacity(), MAX_CACHED_IMAGES);
    let (p0, t0) = view.needed_map_decode().unwrap();
    let res0 = cache.get_or_load(&p0, t0, true);
    view.deliver_map_image(&p0, t0, res0);
    assert!(!view.state.needs_frame(), "must be 0 Hz idle after initial decode");

    // Paint at RG DS Plus resolution (1024x768) to populate control hit boxes.
    let mut buf = vec![0u32; 1024 * 768];
    let mut text = Text::builtin();
    {
        let mut c = Canvas::new(&mut buf, 1024, 768);
        view.paint(&mut c, &mut text, false);
    }

    // Helper to tap a specific ControlId by its recorded hit box center.
    let tap_control = |v: &mut LiveGuideView, id: ControlId, t_ms: u64| -> TouchOutcome {
        let hit = v.hits.iter().find(|h| h.id == id).unwrap_or_else(|| panic!("missing hit for {id:?}"));
        let cx = hit.rect.0 as f32 + hit.rect.2 as f32 * 0.5;
        let cy = hit.rect.1 as f32 + hit.rect.3 as f32 * 0.5;
        let _ = v.touch(Phase::Down, cx, cy, t_ms);
        v.touch(Phase::Up, cx, cy, t_ms + 40)
    };

    // Switch through map 2 and map 3 (_shared/Type_Chart.png) -> LRU stays strictly <= 2 images!
    assert_eq!(tap_control(&mut view, ControlId::MapNext, 100), TouchOutcome::NeedDecode);
    let (p1, t1) = view.needed_map_decode().unwrap();
    let r1 = cache.get_or_load(&p1, t1, true);
    view.deliver_map_image(&p1, t1, r1);
    assert_eq!(cache.len(), 2);

    assert_eq!(tap_control(&mut view, ControlId::MapNext, 300), TouchOutcome::NeedDecode);
    let (p2, t2) = view.needed_map_decode().unwrap();
    let r2 = cache.get_or_load(&p2, t2, true);
    view.deliver_map_image(&p2, t2, r2);
    assert!(cache.len() <= MAX_CACHED_IMAGES, "LRU cache must never exceed 2 images");
    assert_eq!(cache.evictions(), 1, "third map must evict LRU image");
    assert_eq!(view.state.map_index, 2);

    // Double-tap content area to zoom to 2.5x and pan.
    let (rx, ry, rw, rh) = view.content_rect;
    let tap_x = rx as f32 + rw as f32 * 0.65;
    let tap_y = ry as f32 + rh as f32 * 0.40;
    view.touch(Phase::Down, tap_x, tap_y, 500);
    view.touch(Phase::Up, tap_x, tap_y, 530);
    view.touch(Phase::Down, tap_x, tap_y, 650);
    let out = view.touch(Phase::Up, tap_x, tap_y, 680);
    assert!(matches!(out, TouchOutcome::Redraw | TouchOutcome::NeedDecode));
    assert!(view.state.map_viewport.zoom > 2.0, "double-tap must zoom in");
    let pan_before = (view.state.map_viewport.pan_x, view.state.map_viewport.pan_y);
    view.touch(Phase::Down, tap_x, tap_y, 800);
    view.touch(Phase::Move, tap_x - 80.0, tap_y - 40.0, 830);
    view.touch(Phase::Up, tap_x - 80.0, tap_y - 40.0, 860);
    assert_ne!((view.state.map_viewport.pan_x, view.state.map_viewport.pan_y), pan_before, "drag must pan zoomed map");

    // Verify 1.5 s debounce before flush.
    assert!(view.state.is_dirty());
    assert!(!view.state.should_flush(860 + DIRTY_DEBOUNCE_MS - 10));
    assert!(view.state.should_flush(860 + DIRTY_DEBOUNCE_MS));

    // Switch to Guide tab, load Markdown walkthrough, jump to Chapter 2.
    assert_eq!(tap_control(&mut view, ControlId::Tab(Tab::Guide), 2500), TouchOutcome::NeedDecode);
    let (gp, gk) = view.needed_guide_load().unwrap();
    let doc = WalkthroughDoc::from_guide_file(gk, &game_table::read_guide_text(&gp).unwrap());
    assert!(doc.sections.len() >= 3, "Markdown headings must be extracted (ignoring fenced code)");
    view.deliver_guide_doc(&gp, Ok(doc));
    {
        let mut c = Canvas::new(&mut buf, 1024, 768);
        view.paint(&mut c, &mut text, false);
    }

    assert_eq!(tap_control(&mut view, ControlId::SecNext, 2700), TouchOutcome::FlushNow);
    let ch1_line = view.state.guide_line;
    assert!(ch1_line > 0, "SecNext must jump to Chapter 1 heading");
    assert_eq!(tap_control(&mut view, ControlId::SecNext, 2900), TouchOutcome::FlushNow);
    let ch2_line = view.state.guide_line;
    assert!(ch2_line > ch1_line, "second SecNext must jump to Chapter 2 heading");

    // Touch drag + fling in Guide decays cleanly to 0 Hz idle.
    view.touch(Phase::Down, rx as f32 + 200.0, ry as f32 + 400.0, 3000);
    view.touch(Phase::Move, rx as f32 + 200.0, ry as f32 + 280.0, 3050);
    view.touch(Phase::Up, rx as f32 + 200.0, ry as f32 + 280.0, 3060);
    let mut steps = 0;
    while view.state.scroll.is_animating() && steps < 300 {
        view.tick_fling(0.016, 3060 + steps * 16);
        steps += 1;
    }
    assert!(!view.state.needs_frame(), "fling momentum must settle back to 0 Hz idle");
    let saved_guide_line = view.state.guide_line;

    // Tap `Off` button -> turns panel off while preserving bookmark state.
    assert_eq!(tap_control(&mut view, ControlId::ScreenOff, 4000), TouchOutcome::ScreenOff);
    assert!(view.state.screen_off);
    assert!(!view.state.has_live_content());

    // Flush bookmarks to disk and verify selective merge preserved personal note!
    let update = view.state.session_update();
    let persisted = game_table::apply_session_update(data, "gba", &rom, &update).unwrap();
    assert_eq!(persisted.version, game_table::STATE_VERSION);
    assert_eq!(persisted.note, "Remember to pick up the Moon Crest before the Guardian fight.");
    assert_eq!(persisted.active_tab, Some(Tab::Guide));
    assert_eq!(persisted.active_map.as_deref(), Some("Type_Chart.png"));
    assert!(persisted.map_view.zoom_milli > 2000);
    assert_eq!(persisted.guide_line, saved_guide_line);

    // Reopen fresh session (simulating next play session on Retroid Duo 1920x1080).
    let bundle2 = game_table::discover(data, "gba", &rom, "en", false);
    let restored = LiveGuideView::open("Emerald Quest", &bundle2, Vec::new());
    assert_eq!(restored.state.tab, Tab::Guide);
    assert_eq!(restored.state.map_index, 2);
    assert!((restored.state.map_viewport.zoom - view.state.map_viewport.zoom).abs() < 0.01);
    assert_eq!(restored.state.guide_line, saved_guide_line);
}

/// Android Slice 2C `lower_reading` + Schema v2 JNI bookmark JSON roundtrip:
/// - Passes multi-map paths (`lowerMaps`, including `_shared/`) and walkthrough paths (`lowerGuideFiles`)
///   by file path so even a 200 KB walkthrough never bloats the Android Intent Binder payload.
/// - `guide_bookmark::apply_bookmark_json` persists bookmarks atomically without touching the personal note.
#[test]
fn android_lower_reading_multi_map_guide_paths_and_bookmark_json_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let rom = data.join("roms/snes/Chrono Quest.sfc");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"rom").unwrap();

    let guides_sys = game_table::guides_dir(data, "snes");
    let m1 = guides_sys.join("Chrono Quest.map.png");
    let m2 = guides_sys.join("_shared/Element_Chart.png");
    write_synthetic_map_png(&m1, 320, 240, 0);
    write_synthetic_map_png(&m2, 320, 240, 1);

    // Create a large 220 KB walkthrough to prove Intent extras stay tiny (paths only, zero Binder bloat).
    let big_guide = guides_sys.join("Chrono Quest.md");
    let mut big_text = sample_markdown_guide();
    while big_text.len() < 220 * 1024 {
        big_text.push_str("\nExtra walkthrough detail line for Binder limit testing.\n");
    }
    std::fs::write(&big_guide, &big_text).unwrap();

    game_table::update_state(data, "snes", &rom, |s| {
        s.note = "Keep the silver pendant.".into();
    })
    .unwrap();

    let controls = std::collections::BTreeMap::new();
    let game = lower_reading::Game {
        system: "snes",
        rom: &rom,
        title: "Chrono Quest",
        wiki: None,
        controls: &controls,
        achievements: None,
    };
    let r = lower_reading::gather(data, &game, "en", palette::DARK);
    assert!(r.has_own_pages());
    let map_lines: Vec<&str> = r.maps.lines().collect();
    assert_eq!(map_lines.len(), 2, "expected game map + _shared chart: {:?}", map_lines);
    assert!(map_lines[0].ends_with("Chrono Quest.map.png"));
    assert!(map_lines[1].ends_with("Element_Chart.png"));
    assert_eq!(r.guide_files.lines().count(), 1);
    assert!(r.guide_files.ends_with("Chrono Quest.md"));
    assert!(r.guide_files.len() < 512, "only the file path goes through Intent, never 220 KB text");
    assert_eq!(r.game_key, format!("snes\n{}", rom.to_string_lossy()));

    // Simulate Android `LowerManualView` sending back a Schema v2 bookmark JSON over JNI.
    let jni_json = r#"{"version":2,"manual_page":3,"manual_view":{"zoom_milli":1800,"pan_x_milli":420,"pan_y_milli":610},"map_index":1,"active_map":"Element_Chart.png","map_view":{"zoom_milli":2750,"pan_x_milli":700,"pan_y_milli":310},"guide_line":42,"guide_subline":0,"active_guide":"Chrono Quest.md","active_tab":"map"}"#;
    let saved = guide_bookmark::apply_bookmark_json(data, "snes", &rom, jni_json).unwrap().unwrap();
    assert_eq!(saved.note, "Keep the silver pendant.", "JNI bookmark save must preserve personal note");
    assert_eq!(saved.manual_page, 3);
    assert_eq!(saved.map_index, 1);
    assert_eq!(saved.active_map.as_deref(), Some("Element_Chart.png"));
    assert_eq!(saved.map_view.zoom_milli, 2750);
    assert_eq!(saved.map_view.pan_x_milli, 700);
    assert_eq!(saved.guide_line, 42);
    assert_eq!(saved.active_tab, Some(Tab::Map));

    // Re-gathering on the next launch hands the restored Schema v2 bookmark JSON back to Android.
    let r2 = lower_reading::gather(data, &game, "en", palette::DARK);
    assert!(r2.bookmark.contains("\"zoom_milli\":2750"), "bookmark json: {}", r2.bookmark);
    assert!(r2.bookmark.contains("\"active_map\":\"Element_Chart.png\""), "bookmark json: {}", r2.bookmark);
    assert!(r2.bookmark.contains("\"guide_line\":42"), "bookmark json: {}", r2.bookmark);
}

/// Multi-resolution visual layout & pixel guard across RG DS Plus (`1024x768`), Retroid Duo (`1920x1080`),
/// and compact `640x480`, in both Normal & Large text and both Retro & Barlow fonts.
/// Verifies zero control clipping, zero hit-box overlap, and non-blank map/walkthrough content; when
/// `POCKETUI_LIVE_GUIDE_PROOF_DIR` is set, writes PNG proof screenshots for human-eye inspection.
#[test]
fn multi_resolution_render_zero_clipping_and_visual_proofs() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let rom = data.join("roms/gba/Emerald Quest.gba");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"rom").unwrap();

    let guides_sys = game_table::guides_dir(data, "gba");
    let map1 = guides_sys.join("Emerald Quest.overworld.png");
    let shared_chart = guides_sys.join("_shared/Type_Chart.png");
    write_synthetic_map_png(&map1, 960, 640, 0);
    write_synthetic_map_png(&shared_chart, 720, 540, 1);
    let md_path = guides_sys.join("Emerald Quest.md");
    std::fs::write(&md_path, sample_markdown_guide()).unwrap();
    game_table::update_state(data, "gba", &rom, |s| {
        s.note = "Remember the Moon Crest in the Sunken Citadel.\nSecond line: bring 5 potions.".into();
    })
    .unwrap();

    let bundle = game_table::discover(data, "gba", &rom, "en", false);
    let mut cache = ImageLruCache::new_small_memory();
    let map_img = cache.get_or_load(&map1, DecodeTier::Fit, true).unwrap();
    let doc_text = game_table::read_guide_text(&md_path).unwrap();
    let proof_dir = std::env::var_os("POCKETUI_LIVE_GUIDE_PROOF_DIR").map(std::path::PathBuf::from);

    let configs = [
        ("1024x768", 1024u32, 768u32, false, FontStyle::Retro, "retro-normal"),
        ("1024x768", 1024u32, 768u32, true, FontStyle::Retro, "retro-large"),
        ("1024x768", 1024u32, 768u32, false, FontStyle::Barlow, "barlow-normal"),
        ("1024x768", 1024u32, 768u32, true, FontStyle::Barlow, "barlow-large"),
        ("1920x1080", 1920u32, 1080u32, false, FontStyle::Retro, "retro-normal"),
        ("1920x1080", 1920u32, 1080u32, true, FontStyle::Retro, "retro-large"),
        ("1920x1080", 1920u32, 1080u32, false, FontStyle::Barlow, "barlow-normal"),
        ("1920x1080", 1920u32, 1080u32, true, FontStyle::Barlow, "barlow-large"),
        ("640x480", 640u32, 480u32, true, FontStyle::Barlow, "barlow-large"),
    ];

    for (res_tag, w, h, large, style, style_tag) in configs {
        type_scale::set(if large { TextSize::Large } else { TextSize::Normal });
        font_style::set(style);
        let mut text = Text::builtin().pinned_to(style);
        let mut buf = vec![0u32; (w * h) as usize];

        for (tab_tag, tab, zoom, paused) in [
            ("map", Tab::Map, 1.0f32, false),
            ("map-zoom", Tab::Map, 2.5f32, true),
            ("guide", Tab::Guide, 1.0f32, false),
        ] {
            let mut view = LiveGuideView::open("Emerald Quest", &bundle, Vec::new());
            view.state.select_tab(tab, 0);
            view.deliver_map_image(&map1, DecodeTier::Fit, Ok(Arc::clone(&map_img)));
            view.deliver_guide_doc(&md_path, Ok(WalkthroughDoc::from_guide_file(game_table::GuideKind::Markdown, &doc_text)));
            if zoom > 1.0 {
                view.state.map_viewport.zoom = zoom;
                view.state.map_viewport.pan_x = 0.62;
                view.state.map_viewport.pan_y = 0.38;
            }
            {
                let mut c = Canvas::new(&mut buf, w, h);
                view.paint(&mut c, &mut text, paused);
            }

            // Assert all interactive controls stay strictly inside the canvas and never overlap each other.
            assert!(view.hits.len() >= 4, "{res_tag} {style_tag} {tab_tag}: expected controls");
            for (i, a) in view.hits.iter().enumerate() {
                let (ax, ay, aw, ah) = a.rect;
                assert!(
                    ax >= 0 && ay >= 0 && aw > 0 && ah > 0 && ax + aw <= w as i32 && ay + ah <= h as i32,
                    "{res_tag} {style_tag} {tab_tag}: control {:?} clipped out of bounds: {:?}",
                    a.id,
                    a.rect
                );
                for b in view.hits.iter().skip(i + 1) {
                    let (bx, by, bw, bh) = b.rect;
                    let overlap_x = ax < bx + bw && bx < ax + aw;
                    let overlap_y = ay < by + bh && by < ay + ah;
                    assert!(
                        !(overlap_x && overlap_y),
                        "{res_tag} {style_tag} {tab_tag}: controls {:?} {:?} and {:?} {:?} overlap!",
                        a.id,
                        a.rect,
                        b.id,
                        b.rect
                    );
                }
            }

            // Verify real non-background pixels were painted inside the content area.
            let (cx, cy, cw, ch) = view.content_rect;
            let bg = buf[0];
            let mut lit_px = 0usize;
            for py in cy.max(0)..(cy + ch).min(h as i32) {
                for px in cx.max(0)..(cx + cw).min(w as i32) {
                    if buf[(py as u32 * w + px as u32) as usize] != bg {
                        lit_px += 1;
                    }
                }
            }
            assert!(lit_px > 500, "{res_tag} {style_tag} {tab_tag}: content area looks blank ({lit_px} px)");

            if let Some(ref out_dir) = proof_dir {
                if res_tag != "640x480" && (tab_tag == "map" || tab_tag == "guide" || (tab_tag == "map-zoom" && !large && style == FontStyle::Retro)) {
                    let fname = format!("live-{res_tag}-{style_tag}-{tab_tag}.png");
                    save_canvas_png(&out_dir.join(fname), &buf, w, h);
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
}
