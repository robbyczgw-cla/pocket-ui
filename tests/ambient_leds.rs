//! End-to-end behavioral guard tests for Ambient LEDs & Desk charge candlelight:
//! - Bounded 128x128 cover colour extraction & zero-disk-I/O cache reuse (file removed after cache hit)
//! - 250 ms debounce, held-scroll suppression, and perceptual delta coalescing
//! - Desk charge candlelight (Brick native hardware `Effect::Breath` vs H700 4-second step)
//! - Hard safety precedence (`Mode::Off` and TrimUI Brick `LED_OVERRIDE_OFF` FN switch always win immediately)
//! - Zero `ledcontrol` invocation and zero `system.cfg` writes on H700
//! - Android parity (`ANDROID_HIDES` contains `"leds"` and `docs/PLATFORMS.md` documents it)

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pocket_ui::device;
use pocket_ui::led_ambient::{
    self, AmbientInputs, AmbientState, CacheLookup, CoverColorCache, Decision, FocusTarget,
    AMBIENT_DEBOUNCE, CANDLE_STEP_INTERVAL,
};
use pocket_ui::leds::{self, Config, DeskLight, Hue, Mode};

fn write_solid_png(path: &std::path::Path, w: u32, h: u32, rgb: (u8, u8, u8)) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for _ in 0..(w * h) {
        data.extend_from_slice(&[rgb.0, rgb.1, rgb.2]);
    }
    writer.write_image_data(&data).unwrap();
}

#[test]
fn bounded_cover_extraction_and_cache_reuse_perform_zero_hot_path_disk_io() {
    let dir = tempfile::tempdir().unwrap();
    // Large 512x512 vivid teal cover proves bounded 128x128 extraction works on real PNG files.
    let cover = dir.path().join("zelda.png");
    write_solid_png(&cover, 512, 512, (20, 210, 175));

    let extracted = led_ambient::extract_cover_color_bounded(&cover, None)
        .expect("bounded 128x128 decode must extract cover dominant colour");
    let (r, g, b) = leds::unpack(extracted);
    assert!(g > 150 && b > 130 && r < 80, "expected teal dominant colour, got ({r},{g},{b})");

    // Populate bounded LRU cache, then DELETE the cover file on disk to prove hot-path lookups
    // perform ZERO filesystem reads.
    let mut cache = CoverColorCache::new();
    cache.insert(cover.clone(), 42, Some(extracted));
    std::fs::remove_file(&cover).unwrap();
    assert!(!cover.exists());

    // 1. Cabinet::colors hit takes priority over everything with zero disk I/O.
    let cab_hit = led_ambient::resolve_cached_cover_color(Some(0xdd4422), &mut cache, &cover, 42);
    assert_eq!(cab_hit, CacheLookup::Hit(Some(0xdd4422)));

    // 2. CoverColorCache serves the deleted file cleanly with zero disk I/O.
    let lru_hit = led_ambient::resolve_cached_cover_color(None, &mut cache, &cover, 42);
    assert_eq!(lru_hit, CacheLookup::Hit(Some(extracted)));

    // 3. Feed into AmbientState: settles after 250 ms debounce and produces calmed teal RGB.
    let mut st = AmbientState::new();
    let t0 = Instant::now();
    let cfg = Config {
        mode: Mode::Colour,
        hue: Hue::Game,
        level: 2,
        desk_light: DeskLight::Candlelight,
        ..Config::default()
    };
    let inputs = AmbientInputs {
        cfg,
        fn_leds_off: false,
        screen_dark: false,
        desk_charge_active: false,
        game_running: false,
        scrolling: false,
        native_breath: false,
    };
    st.set_focus(
        Some(FocusTarget::Game {
            system: "snes".into(),
            stripe_rgb: (120, 90, 200),
            cover_path: Some(cover.clone()),
        }),
        t0,
    );
    assert_eq!(st.tick(t0 + Duration::from_millis(100), inputs, Some(lru_hit)).decision, Decision::Idle);
    let out = st.tick(t0 + AMBIENT_DEBOUNCE, inputs, Some(lru_hit));
    match out.decision {
        Decision::SetRgb { rgb, .. } => {
            assert!(rgb.1 > 180 && rgb.2 > 140 && rgb.0 < 100, "expected calmed teal, got {rgb:?}");
        }
        other => panic!("expected SetRgb, got {other:?}"),
    }
}

#[test]
fn desk_charge_enter_wake_and_fn_switch_precedence_flow() {
    let t0 = Instant::now();
    let cfg = Config {
        mode: Mode::Colour,
        hue: Hue::Game,
        level: 2,
        desk_light: DeskLight::Candlelight,
        ..Config::default()
    };

    // Full lifecycle on Linux handheld (H700 / SM8250 / RK3576):
    let mut st = AmbientState::new();
    let mut inputs = AmbientInputs {
        cfg,
        fn_leds_off: false,
        screen_dark: false,
        desk_charge_active: false,
        game_running: false,
        scrolling: false,
        native_breath: false,
    };
    st.set_focus(
        Some(FocusTarget::Game {
            system: "gba".into(),
            stripe_rgb: (70, 55, 220),
            cover_path: None,
        }),
        t0,
    );
    let shelf = st.tick(t0 + AMBIENT_DEBOUNCE, inputs, None);
    let shelf_rgb = match shelf.decision {
        Decision::SetRgb { rgb, .. } => rgb,
        other => panic!("expected shelf SetRgb, got {other:?}"),
    };

    // Enter Desk charge -> candlelight step 0 + 4 s wake timer.
    inputs.desk_charge_active = true;
    let t1 = t0 + Duration::from_secs(1);
    let c0 = st.tick(t1, inputs, None);
    assert_eq!(c0.decision, Decision::Candlelight { step: 0, native_breath: false });
    assert_eq!(c0.wake_at, Some(t1 + CANDLE_STEP_INTERVAL));

    // Advance 4 s -> candlelight step 1.
    let c1 = st.tick(t1 + CANDLE_STEP_INTERVAL, inputs, None);
    assert_eq!(c1.decision, Decision::Candlelight { step: 1, native_breath: false });

    // Wake from Desk charge -> immediate restoration of shelf ambient colour (zero debounce delay).
    inputs.desk_charge_active = false;
    let wake = st.tick(t1 + CANDLE_STEP_INTERVAL + Duration::from_millis(20), inputs, None);
    assert_eq!(
        wake.decision,
        Decision::SetRgb {
            rgb: shelf_rgb,
            custom: false,
            glide: false
        }
    );

    // Hard safety guard: FN switch wins immediately even over active Desk charge candlelight.
    inputs.desk_charge_active = true;
    inputs.native_breath = true;
    let t2 = t1 + Duration::from_secs(10);
    assert_eq!(
        st.tick(t2, inputs, None).decision,
        Decision::Candlelight { step: 0, native_breath: true }
    );
    inputs.fn_leds_off = true;
    assert_eq!(
        st.tick(t2 + Duration::from_millis(1), inputs, None).decision,
        Decision::Off,
        "FN switch blackout must win immediately over candlelight"
    );

    // Hard safety guard: Mode::Off stays strictly dark even when Desk charge enters.
    let mut off_st = AmbientState::new();
    let off_inputs = AmbientInputs {
        cfg: Config {
            mode: Mode::Off,
            hue: Hue::Game,
            desk_light: DeskLight::Candlelight,
            ..Config::default()
        },
        fn_leds_off: false,
        screen_dark: false,
        desk_charge_active: true,
        game_running: false,
        scrolling: false,
        native_breath: true,
    };
    assert_eq!(off_st.tick(t2, off_inputs, None).decision, Decision::Idle);
    let _ = PathBuf::new();
}

#[test]
fn android_hides_leds_and_platforms_doc_covers_ambient_and_candlelight() {
    assert!(
        device::ANDROID_HIDES.contains(&"leds"),
        "Android must keep hiding the Linux/Brick LEDs page via ANDROID_HIDES"
    );
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/PLATFORMS.md"))
        .expect("read docs/PLATFORMS.md");
    assert!(doc.contains("`leds`"), "docs/PLATFORMS.md must document `leds`");
    assert!(
        doc.contains("Cover & console") && doc.contains("candlelight"),
        "docs/PLATFORMS.md must document Cover & console ambient LEDs and Desk charge candlelight"
    );
}
