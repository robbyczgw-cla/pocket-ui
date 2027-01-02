//! Android core pictures through the production GLES compositor.
use crate::android_test_hw as android_hw_render;
#[path = "../android/player/src/player_graphics.rs"]
mod graphics;
#[path = "../android/player/src/player_video.rs"]
mod video;
#[allow(dead_code)]
#[path = "../android/player/src/picture.rs"]
mod picture;
use glow::HasContext;
use crate::{image::Image, touch::Area};

#[test]
fn every_android_earlier_moment_keeps_its_own_picture_including_the_session_start() {
    let dir = crate::testutil::TestDir::new("android-earlier-picture");
    for system in ["psx", "snes", "gba", "megadrive", "gb", "nes"] {
        for slot in 0..6 {
            let path = dir.join(format!("{system}.earlier{slot}"));
            let picture = crate::slots::preview_path(&path);
            for color in [0xff0000, 0x0000ff] {
                let image = Image { w: 3, h: 2, px: vec![color; 6] };
                video::moment(&path, b"moment", Some(&image)).unwrap();
                assert_eq!(crate::state_file::read(&path).unwrap(), b"moment");
                assert_eq!(crate::image::load_png(&picture).expect("Earlier must show the held picture").px, image.px);
            }
            video::moment(&path, b"no frame", None).unwrap();
            assert!(!picture.exists(), "a missing frame must not show the previous moment's picture");
        }
    }
}

#[test]
fn android_resolution_changes_keep_the_reported_aspect_in_play_and_behind_pause() {
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e|e.into_inner());
    let dir = crate::testutil::TestDir::new("android-changing-geometry");
    let library = dir.join("geometry_libretro.so");
    let result = std::process::Command::new("cc").args(["-shared", "-fPIC", "-std=c11", "-O1", "-Wall", "-Wextra", "-Werror"])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/video_contract.c")).arg("-o").arg(&library).arg("-lm").output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let rom = dir.join("Intro.gb"); std::fs::write(&rom, b"fixture").unwrap();
    let mut core = crate::libretro::Core::load(&library, &rom, &dir, &dir, &[]).unwrap();
    let mut settings = picture::Settings::load(&dir, "psx", std::path::Path::new("k"), Default::default());
    settings.set_values(&[("scaling", ["aspect", "native", "fullscreen"][0 as usize].to_string())]).unwrap();
    settings.set_values(&[("frame", ["none", "auto", "crt"][0 as usize].to_string())]).unwrap();
    for tick in 0..18 {
        let (frame, _, av, geometry) = core.run(1 << 2);
        if let Some(av) = av { core.av = av; }
        if let Some(geometry) = geometry { core.av.geometry = geometry; }
        let frame = frame.unwrap();
        let expected = if tick % 6 == 5 { 16.0 / 9.0 } else { 4.0 / 3.0 };
        assert!((core.av.geometry.aspect_ratio as f64 - expected).abs() < 0.0001);
        assert_eq!((frame.width, frame.height), (core.av.geometry.base_width, core.av.geometry.base_height));
        for (w,h) in [(1920,1080), (1280,960), (960,960)] {
            let space = settings.place((w,h), (30,40,w-60,h-80), (900,700), (frame.width,frame.height), core.av.geometry.aspect_ratio as f64, false);
            let (_,_,live_w,live_h) = space.on_window(h);
            assert!((live_w as f64 / live_h as f64 - expected).abs() < 0.004, "live frame {tick}: {space:?}");
            let paused = space.in_overlay(h, (30,40,w-60,h-80), (900,700));
            let physical_w = paused.w as f64 * (w-60) as f64 / 900.0;
            let physical_h = paused.h as f64 * (h-80) as f64 / 700.0;
            assert!((physical_w / physical_h - expected).abs() < 0.01, "paused frame {tick}: {paused:?}");
        }
    }
}

fn compositor() -> Option<(graphics::Graphics, crate::headless_gl::Headless, glow::NativeFramebuffer)> {
    let (gl, headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("Android compositor skipped: {error}"); return None; }
    };
    eprintln!("Android compositor through {}", headless.renderer);
    let fbo = unsafe {
        let fbo = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        let color = gl.create_renderbuffer().unwrap();
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, 32, 32);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
        assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
        fbo
    };
    Some((graphics::Graphics::from_context(gl).unwrap(), headless, fbo))
}

// Keep context ownership in the compositor; a second loader only reads the same current context.
fn current_gl() -> glow::Context {
    let lib = unsafe { libloading::Library::new("libEGL.so.1").unwrap() };
    let get: libloading::Symbol<unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void> = unsafe {lib.get(b"eglGetProcAddress").unwrap()};
    unsafe { glow::Context::from_loader_function_cstr(|n| get(n.as_ptr())) }
}

fn read() -> Vec<u8> {
    let gl = current_gl();
    let mut rgba=vec![0;32*32*4];
    unsafe {gl.read_pixels(0,0,32,32,glow::RGBA,glow::UNSIGNED_BYTE,glow::PixelPackData::Slice(&mut rgba));assert_eq!(gl.get_error(),glow::NO_ERROR);}
    rgba
}

#[test]
fn android_shared_gles_picture_holds_across_pause_rotation_continue_and_core_switch() {
    use graphics::GamePicture;
    let _turn = android_hw_render::test_turn();
    let Some((mut gfx, context, _fbo)) = compositor() else { return };
    let gl = current_gl();
    let dir = crate::testutil::TestDir::new("android-shared-picture");
    let overlay = vec![0; 32 * 32];
    let view = (0, 0, 32, 32);
    let picture_plan = ((32, 32), view);
    // Exercise both native size and a core reporting a visible region smaller than its framebuffer.
    for (size, bottom_left) in [((8, 96), true), ((4, 64), false), ((4, 64), true)] {
        let hw = android_hw_render::HwContext::for_test(8, 96, bottom_left);
        let publish = |size: (u32, u32), lower: [f32; 3], upper: [f32; 3]| {
            hw.core_current();
            unsafe {
                gl.enable(glow::SCISSOR_TEST);
                for (y, color) in [(0, lower), (size.1 / 2, upper)] {
                    gl.scissor(0, y as i32, size.0 as i32, (size.1 / 2) as i32);
                    gl.clear_color(color[0], color[1], color[2], 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
                gl.disable(glow::SCISSOR_TEST);
                // Simulate a core leaving its read selector disabled before delivering its picture.
                gl.read_buffer(glow::NONE);
                assert_eq!(gl.get_error(), glow::NO_ERROR, "core drew into its shared framebuffer");
            }
            assert!(android_hw_render::video_refresh(usize::MAX as *const _, size.0, size.1));
            hw.picture().expect("hardware delivery")
        };
        let red = [1., 0., 0.];
        let blue = [0., 0., 1.];
        let green = [0., 1., 0.];
        let draw = |gfx: &mut graphics::Graphics, frame: android_hw_render::Picture, rect| {
            let frame = match gfx.variant.1 {
                crate::video_program::Effect::SoftGlow | crate::video_program::Effect::Crt => hw.picture_for_mipmaps(frame).unwrap(),
                _ => frame,
            };
            hw.frontend_current();
            let source = GamePicture::Shared { texture: frame.texture, size: frame.size, texture_size: frame.texture_size, bottom_left: frame.bottom_left };
            gfx.present_frame(&overlay, (32, 32), view, Some((source, rect)), graphics::Upload::All, &[], None, picture_plan);
            hw.after_sampling();
        };
        let live = |gfx: &mut graphics::Graphics, frame, rect| {
            draw(gfx, frame, rect);
            read()
        };
        let picture = publish(size, red, blue);
        gfx.shared_picture_changed();
        let rect = Area::new(0, 0, 32, 32);
        let before_pause = live(&mut gfx, picture, rect);
        let (bottom, top) = if bottom_left { ([255, 0, 0], [0, 0, 255]) } else { ([0, 0, 255], [255, 0, 0]) };
        assert_eq!(before_pause[..3], bottom);
        assert_eq!(before_pause[31 * 32 * 4..31 * 32 * 4 + 3], top);
        // Some cores draw a tentative pass but elect to duplicate the previous picture.
        hw.core_current();
        unsafe {
            gl.clear_color(0.0, 1.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        assert!(!android_hw_render::video_refresh(std::ptr::null(), size.0, size.1));
        assert!(hw.picture().is_none(), "the core duplicated its previous picture");
        assert_eq!(live(&mut gfx, picture, rect), before_pause);
        assert_eq!(hw.captures(), 0, "playing and holding a picture do not read pixels");

        // Pause and the two PNG consumers must see the same colours and row order as the GPU.
        let image = video::image(hw.capture(picture));
        assert_eq!(hw.captures(), 1);
        hw.frontend_current();
        gfx.present(&overlay, (32, 32), view, Some((&image, rect)), true, &[], None, picture_plan);
        assert_eq!(read(), before_pause);
        use crate::video_program::{Effect, Sharpness};
        for variant in [
            (Sharpness::Soft, Effect::None, false),
            (Sharpness::Crisp, Effect::SoftGlow, false),
            (Sharpness::Crisp, Effect::SimpleTex, false),
            (Sharpness::Crisp, Effect::SimpleTex, true),
            (Sharpness::Crisp, Effect::PixelTransparency, false),
            (Sharpness::Crisp, Effect::PixelTransparency, true),
            (Sharpness::Sharp, Effect::CrtPhosphor, false),
            (Sharpness::Crisp, Effect::CrtPhosphor, false),
            (Sharpness::Crisp, Effect::Crt, false),
            (Sharpness::Crisp, Effect::Trinitron, false),
        ] {
            gfx.variant = variant;
            let shared = live(&mut gfx, picture, rect);
            gfx.present(&overlay, (32, 32), view, Some((&image, rect)), true, &[], None, picture_plan);
            let captured = read();
            assert!(shared.iter().zip(captured).all(|(a, b)| a.abs_diff(b) <= 1), "GPU crop and orientation must agree with the CPU picture for {variant:?}");
        }
        gfx.variant = crate::video_program::PLAIN;
        let state = dir.join("held.moment");
        let shot = dir.join("shot.png");
        video::moment(&state, b"state", Some(&image)).unwrap();
        video::png(&shot, &image).unwrap();
        for path in [crate::slots::preview_path(&state), shot] {
            assert_eq!(crate::image::load_png(&path).unwrap().px, image.px);
        }

        // Rotation reshapes the window's viewport. A frame from Continue replaces the bootstrap picture.
        let rotated = Area::new(8, 0, 16, 32);
        for (visible_size, colour) in [(size, blue), ((4, 32), red), ((8, 96), green)] {
            let resumed = publish(visible_size, colour, colour);
            gfx.shared_picture_changed();
            draw(&mut gfx, resumed, rotated);
        }
        // No readbacks or implicit finishes between the three shared draws.
        let after_resume = read();
        assert_eq!(after_resume[16 * 4..16 * 4 + 3], [0, 255, 0]);
        assert_eq!(after_resume[..3], [0, 0, 0]);
        assert_eq!(hw.captures(), 1);
        drop(hw);
    }
    drop(gfx);
    drop(context);
}

#[test]
fn android_native_picture_survives_cached_and_changed_touch_overlays() {
    let Some((mut gfx, context, _fbo)) = compositor() else {return};
    let image=Image{w:160,h:144,px:vec![0x40_80_c0;160*144]};
    let overlay=vec![0;32*32];
    let rect=Area::new(0,0,32,32);
    for dirty in [true,false,false,true,false] {
        gfx.present(&overlay,(32,32),(0,0,32,32),Some((&image,rect)),dirty,&[],None,((32,32),(0,0,32,32)));
        assert!(read().chunks_exact(4).all(|p|p[..3]==[64,128,192]),"a cached or changed touch overlay must leave the game visible");
    }
    drop(gfx); drop(context);
}

#[test]
fn android_picture_returns_after_pause_and_a_cancelled_crt_transition() {
    let Some((mut gfx, context, _fbo)) = compositor() else {return};
    let image=Image{w:3,h:2,px:vec![0xff_80_40;6]};let transparent=vec![0;32*32];let sheet=vec![0x10_20_30;32*32];let rect=Area::new(0,0,32,32);
    gfx.present(&sheet,(32,32),(0,0,32,32),None,true,&[],None,((32,32),(0,0,32,32)));
    gfx.present(&transparent,(32,32),(0,0,32,32),Some((&image,rect)),true,&[],None,((32,32),(0,0,32,32)));
    assert!(read().chunks_exact(4).all(|p|p[..3]==[255,128,64]));
    let quads=crate::crt_on::plan(std::time::Duration::from_millis(30),(0.,0.,32.,32.));
    gfx.present(&transparent,(32,32),(0,0,32,32),Some((&image,rect)),false,&quads,None,((32,32),(0,0,32,32)));
    gfx.present(&transparent,(32,32),(0,0,32,32),Some((&image,rect)),false,&[],None,((32,32),(0,0,32,32)));
    assert!(read().chunks_exact(4).all(|p|p[..3]==[255,128,64]),"input cancelling the CRT transition must restore the picture on the next present");
    drop(gfx); drop(context);
}

#[test]
fn software_core_formats_padded_rows_and_null_frames_keep_the_visible_scene() {
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e|e.into_inner());
    let Some((mut gfx, context, _fbo)) = compositor() else {return};
    let dir=crate::testutil::TestDir::new("android-video-contract");
    let library=dir.join("video_contract_libretro.so");
    let result=std::process::Command::new("cc").args(["-shared","-fPIC","-std=c11","-O1","-Wall","-Wextra","-Werror"])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/video_contract.c")).arg("-o").arg(&library).arg("-lm").output().unwrap();
    assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
    let rom=dir.join("Contract.gb");std::fs::write(&rom,b"fixture").unwrap();
    let core=crate::libretro::Core::load(&library,&rom,&dir,&dir,&[]).unwrap();
    // The Android player runs the core once to negotiate timing/geometry before normal playback.
    // This core supplies its green picture there and duplicates it on every following run.
    let (initial,..)=core.run(0);
    let mut image=video::startup(initial,None);
    let overlay=vec![0;32*32];
    gfx.present(&overlay,(32,32),(0,0,32,32),image.as_deref().map(|p|(p,Area::new(0,0,32,32))),true,&[],None,((32,32),(0,0,32,32)));
    assert!(read().chunks_exact(4).all(|p|p[..3]==[0,255,0]),"the bootstrap picture must be visible before the core starts sending only NULL duplicates");
    for (buttons,colour) in [(0,[0,255,0]),(1<<5,[255,0,0]),(1<<4,[0,0,255]),(1<<8,[0,0,255]),(1<<7,[0,255,0])] {
        for repeat in 0..8 {
            let (frame,..)=core.run(if repeat==0 {buttons}else{0});
            if let Some(frame)=frame {
                image=Some(video::image(frame));
            }
            let image=image.as_ref().expect("the core supplied a picture");
            gfx.present(&overlay,(32,32),(0,0,32,32),Some((image,Area::new(0,0,32,32))),repeat%2==0,&[],None,((32,32),(0,0,32,32)));
            assert!(read().chunks_exact(4).all(|p|p[..3]==colour),"format change, padded row, NULL duplicate or a run without a callback must retain the intended scene; buttons={buttons}, repeat={repeat}");
        }
    }
    // A picture produced after restoring a moment supersedes the earlier bootstrap image.
    let (before_resume,..)=core.run(1<<5);
    let (after_resume,..)=core.run(1<<4);
    let resumed=video::startup(before_resume,after_resume).unwrap();
    gfx.present(&overlay,(32,32),(0,0,32,32),Some((&resumed,Area::new(0,0,32,32))),false,&[],None,((32,32),(0,0,32,32)));
    assert!(read().chunks_exact(4).all(|p|p[..3]==[0,0,255]),"Continue must show the newer scene rather than the bootstrap picture");
    drop(core);drop(gfx);drop(context);
}

// A Continue must be checked across processes: a same-process save/load leaves caches
// (ClownMDEmu's converted CRAM palette, for example) populated and can hide a black picture.
fn cold_continue(library: &std::path::Path, rom: &std::path::Path, dir: &std::path::Path, frames: usize, buttons: u16, colour: Option<u32>) {
    std::fs::create_dir_all(dir).unwrap();
    let request = serde_json::json!({"core": library, "rom": rom, "frames": frames, "buttons": buttons, "colour": colour});
    std::fs::write(dir.join("request.json"), request.to_string()).unwrap();
    for phase in ["save", "resume"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "android_video_tests::continue_in_a_fresh_player_process", "--ignored", "--nocapture"])
            .env("POCKETUI_TEST_CONTINUE_DIR", dir).env("POCKETUI_TEST_CONTINUE_PHASE", phase).output().unwrap();
        assert!(output.status.success(), "{phase}: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
#[ignore = "child process of the cold Continue tests; needs their request file"]
fn continue_in_a_fresh_player_process() {
    use std::path::Path;
    let Some(dir) = std::env::var_os("POCKETUI_TEST_CONTINUE_DIR") else { return };
    let dir = std::path::PathBuf::from(dir);
    let request: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("request.json")).unwrap()).unwrap();
    let library = Path::new(request["core"].as_str().unwrap());
    let rom = Path::new(request["rom"].as_str().unwrap());
    let core_id = crate::core_options::core_id(library);
    let mut core = crate::libretro::Core::load(library, rom, &dir, &dir, &[]).unwrap();
    let (initial, ..) = core.run(0); // Android's timing/geometry bootstrap.
    core.apply_state_policy(&core_id);
    let base = dir.join("game.pstate");
    if std::env::var("POCKETUI_TEST_CONTINUE_PHASE").unwrap() == "save" {
        let mut last = initial;
        for _ in 0..request["frames"].as_u64().unwrap() {
            let (frame, ..) = core.run(request["buttons"].as_u64().unwrap() as u16);
            if frame.is_some() { last = frame; }
        }
        assert!(last.unwrap().to_rgb().iter().any(|b| *b != 0), "the test must save a visible scene");
        crate::state_file::lay_out(&crate::slots::auto_path(&base), &core.save_state().unwrap()).unwrap();
        return;
    }
    assert_eq!(crate::libretro::resume_at(&mut core, &crate::slots::auto_path(&base)), crate::libretro::Resume::Resumed);
    let (after, ..) = core.run(0);
    assert!(after.as_ref().expect("the next run must redraw the restored scene").to_rgb().iter().any(|b| *b != 0),
        "the first frame after unserialize must not be black for this visible saved scene");
    let image = video::startup(initial, after).unwrap();
    if let Some(expected) = request["colour"].as_u64() {
        assert!(image.px.iter().all(|p| *p == expected as u32), "Continue must show the loaded scene, not the bootstrap image");
    }
    let Some((mut gfx, context, _fbo)) = compositor() else { panic!("Continue regression requires the headless GLES compositor") };
    gfx.present(&vec![0;32*32], (32,32), (0,0,32,32), Some((&image,Area::new(0,0,32,32))), true, &[], None, ((32,32),(0,0,32,32)));
    let pixels = read();
    assert!(pixels.chunks_exact(4).any(|p| p[..3] != [0,0,0]), "the next presented frame must be visible");
    if let Some(expected) = request["colour"].as_u64() {
        let rgb = [(expected >> 16) as u8, (expected >> 8) as u8, expected as u8];
        assert!(pixels.chunks_exact(4).all(|p| p[..3] == rgb));
    }
    let earlier = base.with_extension("earlier0");
    video::moment(&earlier, &core.save_state().unwrap(), Some(&image)).unwrap();
    assert_eq!(crate::image::load_png(&crate::slots::preview_path(&earlier)).unwrap().px, image.px,
        "Earlier must keep the same restored picture that was presented");
    drop(gfx); drop(context);
}

#[test]
fn continue_redraws_the_loaded_scene_in_every_software_format_and_earlier() {
    let Some((gfx, context, _fbo)) = compositor() else { return };
    drop(gfx); drop(context);
    let dir = crate::testutil::TestDir::new("android-cold-continue");
    let library = dir.join("video_contract_libretro.so");
    let output = std::process::Command::new("cc").args(["-shared", "-fPIC", "-std=c11", "-O1", "-Wall", "-Wextra", "-Werror"])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/video_contract.c")).arg("-o").arg(&library).arg("-lm").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let rom = dir.join("Continue.gb"); std::fs::write(&rom, b"fixture").unwrap();
    for (format, buttons, colour) in [("rgb565", 1 << 7, 0x00ff00), ("rgb1555", 1 << 5, 0xff0000), ("xrgb8888", 1 << 4, 0x0000ff)] {
        cold_continue(&library, &rom, &dir.join(format), 3, buttons, Some(colour));
    }
}

#[test]
#[ignore = "real-core Continue regression: POCKETUI_TEST_CORE and POCKETUI_TEST_ROM name a software core and a visible game"]
fn a_real_core_continue_presents_a_visible_frame_and_earlier() {
    let (Some(library), Some(rom)) = (std::env::var_os("POCKETUI_TEST_CORE"), std::env::var_os("POCKETUI_TEST_ROM")) else {
        eprintln!("real-core Continue test needs POCKETUI_TEST_CORE and POCKETUI_TEST_ROM");
        return;
    };
    let library = std::path::PathBuf::from(library);
    let rom = std::path::PathBuf::from(rom);
    let dir = crate::testutil::TestDir::new("real-core-cold-continue");
    cold_continue(&library, &rom, &dir, 180, 0, None);
}

const LOOKS: [&str; 11] = ["clean", "smooth", "soft", "bloom", "lcd", "simpletex", "pixeltrans", "phosphor", "scanlines", "oldtv", "trinitron"];
fn linux_variant(i: usize) -> crate::video_program::Variant {
    let (sharpness, effect) = crate::look::Look::from_value(LOOKS[i]).and_then(|l| l.canonical()).unwrap();
    (crate::video::Sharpness::parse(sharpness), crate::video::Effect::parse(effect), false)
}

/// Android's player draws every Look it offers with pocket-core's own picture pass (`video_program`, `shaders/video.frag`):
/// the same game picture at the same size comes out of the player's compositor and Linux's renderer with the same pixels
/// (Clean, Smooth, Old TV, Scanlines). Until 18.11.2026 the player had a one-line shader of its own: Old TV and Scanlines a
/// sine, Smooth plain bilinear (REPORT.md #1 of the Android audit).
#[test]
fn every_android_look_draws_linux_s_pixels() {
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    // A small picture with hard edges, diagonals and both bright and dark parts: every effect changes it visibly.
    let (w, h) = (8u32, 8u32);
    let px: Vec<u32> = (0..w * h).map(|i| { let (x, y) = (i % w, i / w); if (x + y) % 3 == 0 { 0xff_f0_20 } else if x > y { 0x20_60_e0 } else { 0x10_10_10 } }).collect();
    let image = Image { w, h, px: px.clone() };
    let overlay = vec![0; 32 * 32];
    // A white-and-dark frame to prove system-specific Pixel Transparency backing profiles (GB, GBC, GBA) and GBA
    // LCD colours match pixel-for-pixel between Android and Linux (rendered while Android's EGL context is current).
    let white_dark = Image {
        w,
        h,
        px: (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 3 && y < 3 {
                    0x00_00_00
                } else if x >= 5 && y >= 5 {
                    0x60_a0_40
                } else {
                    0xff_ff_ff
                }
            })
            .collect(),
    };
    let pt_cases = [
        ("gb", false, crate::picture_fx::PtStrength::Authentic, crate::video::Sharpness::Crisp),
        ("gbc", false, crate::picture_fx::PtStrength::Authentic, crate::video::Sharpness::Crisp),
        ("gba", false, crate::picture_fx::PtStrength::Authentic, crate::video::Sharpness::Crisp),
        ("gba", true, crate::picture_fx::PtStrength::Authentic, crate::video::Sharpness::Crisp),
        ("gba", true, crate::picture_fx::PtStrength::Subtle, crate::video::Sharpness::Crisp),
        ("gba", true, crate::picture_fx::PtStrength::Strong, crate::video::Sharpness::Crisp),
        // Sharp at 4x: the two passes (`video_program::splits`).
        ("gba", true, crate::picture_fx::PtStrength::Authentic, crate::video::Sharpness::Sharp),
    ];
    let mut android = Vec::new();
    let mut android_pt: Vec<Vec<u8>> = Vec::new();
    {
        let Some((mut gfx, context, _fbo)) = compositor() else { return };
        for look in 0..LOOKS.len() {
            gfx.variant = linux_variant(look);
            gfx.pt_strength = crate::picture_fx::PtStrength::Authentic;
            gfx.present(&overlay, (32, 32), (0, 0, 32, 32), Some((&image, Area::new(0, 0, 32, 32))), true, &[], None, ((32, 32), (0, 0, 32, 32)));
            // GL's rows run bottom to top; Linux's offscreen read gives them top to bottom.
            let rows: Vec<u8> = read().chunks_exact(32 * 4).rev().flatten().copied().collect();
            android.push(rows);
        }
        for &(system, lcd_colour, pt_strength, sharpness) in &pt_cases {
            gfx.system = system.to_string();
            gfx.variant = (sharpness, crate::video::Effect::PixelTransparency, lcd_colour);
            gfx.pt_strength = pt_strength;
            gfx.present(&overlay, (32, 32), (0, 0, 32, 32), Some((&white_dark, Area::new(0, 0, 32, 32))), true, &[], None, ((32, 32), (0, 0, 32, 32)));
            let rows: Vec<u8> = read().chunks_exact(32 * 4).rev().flatten().copied().collect();
            android_pt.push(rows);
        }
        drop(gfx);
        drop(context);
    }
    let (gl, _headless) = crate::headless_gl::context().unwrap();
    let mut linux = crate::video::Renderer::new(gl).unwrap();
    let data: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    linux.upload(&crate::libretro::Frame { width: w, height: h, pitch: (w * 4) as usize, format: crate::libretro::PIXEL_XRGB8888, data });
    for (look, drawn) in android.iter().enumerate() {
        let (sharpness, effect, _) = linux_variant(look);
        let settings = crate::video::VideoSettings { scaling: crate::video::Scaling::Fullscreen, sharpness, effect, ..Default::default() };
        let want = linux.render_offscreen(32, 32, 0.0, &settings);
        let worst = drawn.chunks_exact(4).zip(want.chunks_exact(4)).map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= 2, "Look {}: Android's pixels differ from Linux's by up to {worst}", LOOKS[look]);
        // And the Look does something: Old TV and Scanlines are not Clean.
        if look > 0 {
            assert_ne!(drawn, &android[0], "Look {} draws like Clean", LOOKS[look]);
        }
    }
    let wd_data: Vec<u8> = white_dark.px.iter().flat_map(|p| p.to_le_bytes()).collect();
    linux.upload(&crate::libretro::Frame { width: w, height: h, pitch: (w * 4) as usize, format: crate::libretro::PIXEL_XRGB8888, data: wd_data });
    for (&(system, lcd_colour, pt_strength, sharpness), android_shot) in pt_cases.iter().zip(&android_pt) {
        linux.set_frame_source(system, &[]);
        let settings = crate::video::VideoSettings {
            scaling: crate::video::Scaling::Fullscreen,
            sharpness,
            effect: crate::video::Effect::PixelTransparency,
            pt_strength,
            lcd_colour,
            ..Default::default()
        };
        let want = linux.render_offscreen(32, 32, 0.0, &settings);
        let worst = android_shot.chunks_exact(4).zip(want.chunks_exact(4)).map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= 2, "Pixel Transparency {system} (lcd_colour={lcd_colour}, pt_strength={pt_strength:?}): Android differs from Linux by {worst}");
    }
    assert_ne!(android_pt[0], android_pt[1], "GB and GBC backing tints must differ on Android too");
    assert_ne!(android_pt[1], android_pt[2], "GBC and GBA backing tints must differ on Android too");
    assert_ne!(android_pt[2], android_pt[3], "GBA LCD colours must visibly change Pixel Transparency on Android too");
    assert_ne!(android_pt[3], android_pt[4], "Subtle and Authentic Pixel Transparency must differ on Android");
    assert_ne!(android_pt[3], android_pt[5], "Strong and Authentic Pixel Transparency must differ on Android");
    assert_ne!(android_pt[4], android_pt[5], "Subtle and Strong Pixel Transparency must differ on Android");
}

/// The player has no picture shader of its own any more: the picture pass is `video_program`'s.
#[test]
fn the_player_has_no_picture_shader_of_its_own() {
    let src = include_str!("../android/player/src/player_graphics.rs");
    assert!(src.contains("video_program::Programs") && src.contains("video_program::prepare_texture"));
    for own in ["sourceHeight", "effect==", "uniform int effect", "sin(uv.y"] {
        assert!(!src.contains(own), "player_graphics.rs draws an effect of its own ({own})");
    }
}

/// A game from the Handheld view: the player's pause menu reads and writes the view's own `game-settings` files, as
/// pocket-core's does on Linux, so the view's This game page and the next start show the change with no translation back.
#[test]
fn the_player_s_picture_rows_are_the_handheld_view_s_settings() {
    let view = crate::testutil::TestDir::new("player-view-settings");
    let rom = std::path::Path::new("/storage/emulated/0/ROMs/gba/Golden Sun.gba");
    std::fs::create_dir_all(view.join("game-settings")).unwrap();
    std::fs::write(view.join("game-settings/gba.json"), r#"{"frame":"pocket","frame_pocket":"gold","scaling":"native"}"#).unwrap();
    let handed = crate::options::GameSettings::load(&view, "gba", rom).effective();
    let mut s = picture::Settings::load(&view, "gba", rom, handed);
    assert!(!s.for_game(), "the console's file holds the values: Keep for says the console");
    // The GBA SP-style frame and its finish are drawn as Linux draws them, and the row says Console.
    assert_eq!(s.frame_style("gba"), crate::video::VideoSettings::from_values(&crate::options::GameSettings::load(&view, "gba", rom).effective()).fixed_style("gba"));
    assert_eq!(s.frame, 1);
    // Look → Old TV in the pause menu.
    s.set_values(&[("sharpness", "crisp".into()), ("effect", "crt".into())]).unwrap();
    let linux = crate::options::GameSettings::load(&view, "gba", rom);
    assert_eq!((linux.values.get("effect").map(String::as_str), linux.level), (Some("crt"), crate::options::Level::Console));
    assert_eq!(linux.values.get("frame_pocket").map(String::as_str), Some("gold"), "what the menu didn't change stays");
    assert_eq!(s.variant("gba"), (crate::video::Sharpness::Crisp, crate::video::Effect::Crt, false));
    // Keep for → this game: the game's own file, the console's unchanged.
    s.change(3, 1).unwrap();
    assert!(view.join("game-settings/gba/Golden Sun.json").exists() && s.for_game());
    assert!(!view.join("picture").exists(), "the player keeps no files of its own for a view's game");
}

/// The player's own files from before (indexes in `picture/games/<key>.json` and `picture/systems/<system>.json`, as the
/// old `picture.rs` wrote them) are taken over once as Linux's values in `game-settings`; a Mobile game starts with them.
#[test]
fn old_player_picture_files_are_taken_over_once() {
    let data = crate::testutil::TestDir::new("player-old-picture");
    std::fs::create_dir_all(data.join("picture/games")).unwrap();
    std::fs::create_dir_all(data.join("picture/systems")).unwrap();
    // Bytes as the old `Settings::save` wrote them (serde_json, its key order).
    std::fs::write(data.join("picture/games/0123456789abcdef.json"), br#"{"effect":2,"frame":1,"over_game":1,"scaling":2,"resolution":2,"earlier":0}"#).unwrap();
    std::fs::write(data.join("picture/systems/snes.json"), br#"{"effect":3,"frame":0,"over_game":0,"scaling":1}"#).unwrap();
    picture::migrate_old(&data, "snes", "0123456789abcdef");
    assert!(!data.join("picture/games/0123456789abcdef.json").exists() && !data.join("picture/systems/snes.json").exists(), "the old files go");
    let s = picture::Settings::load(&data, "snes", std::path::Path::new("0123456789abcdef"), picture::mobile_start());
    assert_eq!((s.scaling, s.frame, s.over_game, s.resolution, s.earlier), (2, 1, true, Some(2), Some(false)));
    assert_eq!(s.variant("snes"), (crate::video::Sharpness::Crisp, crate::video::Effect::Crt, false), "CRT became Old TV");
    assert!(s.for_game());
    let console: std::collections::BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&data.join("game-settings/snes.json")).unwrap();
    assert_eq!((console["effect"].as_str(), console["sharpness"].as_str(), console["scaling"].as_str()), ("scanlines", "crisp", "native"));
    // Once: a second run finds nothing to take over and changes nothing.
    picture::migrate_old(&data, "snes", "0123456789abcdef");
    assert_eq!(picture::Settings::load(&data, "snes", std::path::Path::new("0123456789abcdef"), Default::default()).variant("snes").1, crate::video::Effect::Crt);
}

/// The handhelds' pause menu over the paused game on a square 720x720 panel (the RG Rotate under Android 12, 01.12.2026):
/// the menu is laid out on 1440x1440 (`scaled_layout::logical_size`) and scaled down to the panel, so the game behind its
/// rows goes where the screen showed it in play, in the menu's pixels. Drawn in the window's pixels it stood a quarter of
/// the screen in the top left corner behind Options. The Mini V2 (menu at 1:1) and a QHD+ phone (laid out on 1080 lines)
/// keep it too.
#[test]
fn the_pause_menu_shows_the_paused_game_full_size_behind_its_rows_on_a_square_720_panel() {
    let dir = crate::testutil::TestDir::new("android-square-menu-backdrop");
    let mut settings = picture::Settings::load(&dir, "snes", std::path::Path::new("Final Fight.sfc"), Default::default());
    let image = Image { w: 256, h: 224, px: vec![0x00ff00; 256 * 224] };
    assert_eq!(crate::scaled_layout::logical_size_for((720, 720), true), (1440, 1440), "the RG Rotate's menu is laid out at twice the panel");
    for (window, hole) in [((720, 720), [0; 4]), ((720, 720), [0, 48, 0, 0]), ((1240, 1080), [0; 4]), ((3120, 1440), [0; 4])] {
        let (view, top) = crate::scaled_layout::menu_view(window, hole);
        // Both profiles `scaled_layout::logical_size` can take in an APK (the Handheld view's 1080 lines and the player's own).
        for android in [true, false] {
        let logical = crate::scaled_layout::logical_size_for((view.2 as u32, view.3 as u32), android);
        let (lw, lh) = (logical.0 as i32, logical.1 as i32);
        for scaling in ["aspect", "native", "fullscreen"] {
            settings.set_values(&[("scaling", scaling.to_string())]).unwrap();
            let space = settings.place(window, view, (lw, lh), (image.w, image.h), 4.0 / 3.0, false);
            // Where the game stood on the screen in play, in panel pixels.
            let (px, py, pw, ph) = space.on_window(window.1);
            // What the menu paints behind its rows (`player.rs`, the list menu's `game_area`).
            let behind = space.in_overlay(window.1, view, (lw, lh));
            let mut pixels = vec![0u32; (lw * lh) as usize];
            let mut c = crate::gfx::Canvas::new(&mut pixels, logical.0, logical.1);
            c.blit_scaled(&image, behind.x, behind.y, behind.w, behind.h);
            // The menu's pixel under every corner and the middle of the game as the panel showed it.
            let (kx, ky) = (lw as f64 / view.2 as f64, lh as f64 / view.3 as f64);
            let at = |x: i32, y: i32| {
                let (lx, ly) = (((x - view.0) as f64 * kx) as i32, ((y - top) as f64 * ky) as i32);
                pixels[(ly.clamp(0, lh - 1) * lw + lx.clamp(0, lw - 1)) as usize]
            };
            for (x, y) in [(px + 2, py + 2), (px + pw - 3, py + 2), (px + 2, py + ph - 3), (px + pw - 3, py + ph - 3), (px + pw / 2, py + ph / 2)] {
                assert_eq!(at(x, y), 0x00ff00, "{window:?} hole {hole:?} {scaling}: the game behind the menu misses panel pixel {x},{y} (game at {:?} on the panel, painted at {behind:?} on {logical:?})", (px, py, pw, ph));
            }
            // Nothing of it outside where the game stood.
            if px >= 6 { assert_eq!(at(px - 6, py + ph / 2), 0, "{window:?} {scaling}: the game behind the menu reaches left of where it stood"); }
            if px + pw + 6 <= window.0 { assert_eq!(at(px + pw + 5, py + ph / 2), 0, "{window:?} {scaling}: the game behind the menu stops short of the right"); }
        }
        }
    }
    // The player paints that area behind the menu, not the window's rectangle.
    let player = include_str!("../android/player/src/player.rs");
    let menu = player.find("(`paint_game_behind`, 225)").expect("the list menu's game behind its rows");
    let block = &player[menu..menu + 900];
    assert!(block.contains("zip(game_area)") && !block.contains("zip(game_rect)"), "the list menu must paint the game in its own pixels (`game_area`)");
}

/// The touch pad's overlay after a press: only the band of rows the pressed controls cover goes to the GPU again
/// (`Player::pad_changed`, `Upload::Rows`). On screen that band shows the new pixels; the rest keeps the uploaded overlay
/// (it did not change), and a change outside the band is not uploaded.
#[test]
fn a_band_upload_changes_exactly_its_rows_of_the_overlay() {
    let Some((mut gfx, context, _fbo)) = compositor() else {return};
    let full = ((32, 32), (0, 0, 32, 32));
    let (old, new) = (0x10_20_30u32, 0x60_a0_e0u32);
    let row_of = |rgba: &[u8], y: usize| rgba[y * 32 * 4..(y + 1) * 32 * 4].to_vec();
    gfx.present_frame(&vec![new; 32 * 32], (32, 32), full.1, None, graphics::Upload::All, &[], None, full);
    let new_row = row_of(&read(), 0);
    gfx.present_frame(&vec![old; 32 * 32], (32, 32), full.1, None, graphics::Upload::All, &[], None, full);
    let old_row = row_of(&read(), 0);
    assert_ne!(new_row, old_row);
    // Rows 8..16 changed (the band) and row 0 too (outside it: must not reach the screen with a band upload).
    let mut pixels = vec![old; 32 * 32];
    pixels[8 * 32..16 * 32].fill(new);
    pixels[..32].fill(new);
    gfx.present_frame(&pixels, (32, 32), full.1, None, graphics::Upload::Rows(8, 16), &[], None, full);
    let shown = read();
    let changed: Vec<usize> = (0..32).filter(|&y| row_of(&shown, y) == new_row).collect();
    assert!((0..32).all(|y| changed.contains(&y) || row_of(&shown, y) == old_row), "every row is old or new");
    assert_eq!(changed.len(), 8, "exactly the band's 8 rows changed: {changed:?}");
    assert!(changed == (8..16).collect::<Vec<_>>() || changed == (16..24).collect::<Vec<_>>(), "the band, in either row order: {changed:?}");
    // Nothing to upload: the cached overlay stays.
    gfx.present_frame(&vec![new; 32 * 32], (32, 32), full.1, None, graphics::Upload::None, &[], None, full);
    assert_eq!(read(), shown);
    drop(gfx); drop(context);
}

#[test]
fn raw_frame_upload_matches_software_image_for_all_pixel_formats_and_padded_pitch() {
    use crate::libretro::{Frame, PIXEL_0RGB1555, PIXEL_RGB565, PIXEL_XRGB8888};
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((mut gfx, context, _fbo)) = compositor() else { return };
    let full = ((32, 32), (0, 0, 32, 32));
    let area = Area::new(0, 0, 32, 32);
    let clear = vec![0u32; 32 * 32];
    let (w, h) = (8u32, 8u32);
    // Test RGB565 (padded pitch), XRGB8888 (padded pitch), and 0RGB1555 (padded pitch).
    let frames = [
        {
            let pitch = (w as usize + 3) * 2;
            let mut data = vec![0xaa; pitch * h as usize];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let r = ((x * 4) & 0x1f) as u16;
                    let g = ((y * 8) & 0x3f) as u16;
                    let b = (((x + y) * 2) & 0x1f) as u16;
                    let v = (r << 11) | (g << 5) | b;
                    let off = y * pitch + x * 2;
                    data[off..off + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
            Frame { width: w, height: h, pitch, format: PIXEL_RGB565, data }
        },
        {
            let pitch = (w as usize + 2) * 4;
            let mut data = vec![0x55; pitch * h as usize];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let v = ((x as u32 * 30) << 16) | ((y as u32 * 30) << 8) | (((x + y) as u32 * 16) & 0xff);
                    let off = y * pitch + x * 4;
                    data[off..off + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            Frame { width: w, height: h, pitch, format: PIXEL_XRGB8888, data }
        },
        {
            let pitch = (w as usize + 1) * 2;
            let mut data = vec![0x00; pitch * h as usize];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let r = ((x * 4) & 0x1f) as u16;
                    let g = ((y * 4) & 0x1f) as u16;
                    let b = (((x ^ y) * 3) & 0x1f) as u16;
                    let v = (r << 10) | (g << 5) | b;
                    let off = y * pitch + x * 2;
                    data[off..off + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
            Frame { width: w, height: h, pitch, format: PIXEL_0RGB1555, data }
        },
    ];
    for (idx, frame) in frames.iter().enumerate() {
        let rgb = frame.to_rgb();
        let img = Image {
            w: frame.width,
            h: frame.height,
            px: rgb.chunks_exact(3).map(|p| (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2])).collect(),
        };
        gfx.present_frame(&clear, (32, 32), full.1, Some((graphics::GamePicture::Software(&img), area)), graphics::Upload::All, &[], None, full);
        let want = read();
        // Raw upload with empty overlay must produce identical pixels and skip the overlay pass even if pixels buffer is non-zero.
        let garbage = vec![0xff_ff_00u32; 32 * 32];
        let seq = (idx + 1) as u64;
        gfx.present_frame(&garbage, (32, 32), full.1, Some((graphics::GamePicture::Raw { frame, seq }, area)), graphics::Upload::Empty, &[], None, full);
        let got = read();
        // 0RGB1555 expands 5-bit green to 6-bit RGB565 (`g << 1 | g >> 4`, matching Linux `video::rgb1555_to_565`),
        // which differs by at most 3 from `Frame::to_rgb()`'s 5->8 truncation.
        let tol = if frame.format == PIXEL_0RGB1555 { 3 } else { 1 };
        let worst = got.chunks_exact(4).zip(want.chunks_exact(4)).map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= tol, "format {} differed from Software by {worst} (limit {tol})", frame.format);
        // Repeating the same seq with mutated bytes proves the compositor skips re-uploading on duplicate refreshes.
        let mut altered = frame.clone();
        altered.data.fill(0xff);
        gfx.present_frame(&garbage, (32, 32), full.1, Some((graphics::GamePicture::Raw { frame: &altered, seq }, area)), graphics::Upload::Empty, &[], None, full);
        assert_eq!(read(), got, "duplicate seq must keep the previously uploaded texture");
        // Advancing seq with the same format exercises the ping-pong tex_sub_image_2d path and updates pixels.
        let next_seq = (idx + 100) as u64;
        gfx.present_frame(&garbage, (32, 32), full.1, Some((graphics::GamePicture::Raw { frame: &altered, seq: next_seq }, area)), graphics::Upload::Empty, &[], None, full);
        assert_ne!(read(), got, "new seq must upload the updated frame");
    }
    drop(gfx);
    drop(context);
}

/// Structural guard for Bug 1 (Anbernic RG Rotate 720x720 Android Player pause menu):
/// - `player.rs` calls `scaled_layout::set_step`, refreshes `displayDensity`, loads `retro_letters`, paints 2:1
///   handheld pause menus natively with `Canvas::screen`, and dims dark-mode paused games toward `palette::VOID`.
/// - `player_graphics.rs` switches the overlay texture filter to `GL_LINEAR` whenever downscaling (never `GL_NEAREST`),
///   preserving 1-px strokes in headless GLES too.
/// - Rendering the 720x720 German pause menu (Options over a bright FFVI screen, and Picture with the exact German
///   hint "Reine Pixel, nichts hinzugefügt, bei jeder Skalierung gleich groß.") in both Retro (Departure Mono) and
///   Barlow produces `step() == 2`, unbroken crisp strokes, and strong dark dimming matching Linux.
#[test]
fn android_720x720_pause_menu_text_legibility_and_dark_dimming() {
    use crate::{
        font_style::{self, FontStyle, RetroLetters},
        gfx::Canvas,
        i18n,
        palette::{self, pal},
        pause_page::{self, OptRow, OptionsPage},
        retro,
        scaled_layout,
        status_corner::Corner,
        text::Text,
        touch::HitMap,
        type_scale,
    };

    // 1. Source-level guards on android/player/src/player.rs.
    let player_src = include_str!("../android/player/src/player.rs");
    assert!(player_src.contains("scaled_layout::set_step("), "player.rs must call scaled_layout::set_step");
    assert!(player_src.contains("type_scale::refresh_android_display("), "player.rs must refresh Android displayDensity");
    assert!(player_src.contains("scaled_layout::native_divisor("), "player.rs must check scaled_layout::native_divisor");
    assert!(player_src.contains("Canvas::screen(&mut self.pixels"), "player.rs must paint 2:1 pause menus natively with Canvas::screen");
    assert!(player_src.contains("font_style::set_retro_letters("), "player.rs must apply retro_letters");
    assert!(
        player_src.contains("let behind = if list_dark { palette::VOID } else { pal().void };"),
        "player.rs must fade dark-mode list pause backgrounds toward palette::VOID like Linux paint_game_behind"
    );

    // 2. Overlay texture filter policy: downscales and fractional scales MUST use GL_LINEAR; exact 1:1 and exact integer upscales keep GL_NEAREST.
    assert_eq!(graphics::overlay_filter((1440, 1440), (720, 720)), glow::LINEAR, "2:1 downscale must use GL_LINEAR");
    assert_eq!(graphics::overlay_filter((1280, 960), (640, 480)), glow::LINEAR, "640x480 downscale must use GL_LINEAR");
    assert_eq!(graphics::overlay_filter((1707, 960), (1280, 720)), glow::LINEAR, "fractional downscale must use GL_LINEAR");
    assert_eq!(graphics::overlay_filter((864, 1920), (1080, 2400)), glow::LINEAR, "fractional mobile_size scale must use GL_LINEAR");
    assert_eq!(graphics::overlay_filter((2340, 1080), (3120, 1440)), glow::LINEAR, "fractional QHD+ scale must use GL_LINEAR");
    assert_eq!(graphics::overlay_filter((720, 720), (720, 720)), glow::NEAREST, "1:1 native overlay uses GL_NEAREST");
    assert_eq!(graphics::overlay_filter((1920, 1080), (1920, 1080)), glow::NEAREST, "1:1 1080p overlay uses GL_NEAREST");
    assert_eq!(graphics::overlay_filter((640, 480), (1280, 960)), glow::NEAREST, "exact 2x integer upscale keeps GL_NEAREST");

    // Headless GLES check: a 1-px vertical white stripe at an odd column on a 64x64 overlay drawn onto a 32x32
    // viewport MUST survive downscaling (GL_NEAREST drops odd columns completely to black).
    if let Some((mut gfx, context, _fbo)) = compositor() {
        let mut stripe_even = vec![0u32; 64 * 64];
        let mut stripe_odd = vec![0u32; 64 * 64];
        for y in 0..64 {
            stripe_even[y * 64 + 16] = 0xff_ffff;
            stripe_odd[y * 64 + 17] = 0xff_ffff;
        }
        let full = ((32, 32), (0, 0, 32, 32));
        for (name, buf) in [("even", &stripe_even), ("odd", &stripe_odd)] {
            gfx.present_frame(buf, (64, 64), (0, 0, 32, 32), None, graphics::Upload::All, &[], None, full);
            let shown = read();
            let lit_rows = (0..32).filter(|&y| {
                (0..32).any(|x| {
                    let i = (y * 32 + x) * 4;
                    shown[i] > 40 && shown[i + 1] > 40 && shown[i + 2] > 40
                })
            }).count();
            assert_eq!(lit_rows, 32, "2:1 downscale dropped 1-px {name} stripe rows (only {lit_rows}/32 rows visible)");
        }
        drop(gfx);
        drop(context);
    }

    // 3. Render 720x720 RG Rotate German Pause Menu (Options + Picture) in Retro/Departure Mono and Barlow.
    let _lang = i18n::for_this_thread(i18n::Lang::De);
    let panel = (720u32, 720u32);
    let logical = scaled_layout::logical_size_for(panel, true);
    assert_eq!(logical, (1440, 1440));

    let save_dir = std::env::var_os("POCKET_SAVE_PAUSE_PNG_DIR").map(std::path::PathBuf::from);
    let write_png = |name: &str, w: u32, h: u32, px: &[u32]| {
        if let Some(dir) = &save_dir {
            let _ = std::fs::create_dir_all(dir);
            let path = dir.join(name);
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for &p in px {
                rgb.push(((p >> 16) & 0xff) as u8);
                rgb.push(((p >> 8) & 0xff) as u8);
                rgb.push((p & 0xff) as u8);
            }
            let file = std::fs::File::create(&path).unwrap();
            let mut enc = png::Encoder::new(file, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&rgb).unwrap();
        }
    };
    let save_zoom4 = |name: &str, src: &[u32], w: u32, x0: u32, y0: u32, cw: u32, ch: u32| {
        if save_dir.is_none() {
            return;
        }
        let (zw, zh) = (cw * 4, ch * 4);
        let mut z = vec![0u32; (zw * zh) as usize];
        for y in 0..ch {
            for x in 0..cw {
                let p = src[((y0 + y) * w + (x0 + x)) as usize];
                for dy in 0..4 {
                    for dx in 0..4 {
                        z[((y * 4 + dy) * zw + (x * 4 + dx)) as usize] = p;
                    }
                }
            }
        }
        write_png(name, zw, zh, &z);
    };

    let hint = "Reine Pixel, nichts hinzugefügt, bei jeder Skalierung gleich groß.";
    let opt_rows = vec![
        OptRow::new("Bild", ">", "Skalierung, Aussehen und Bildschirmrahmen."),
        OptRow::new("Emulator", ">", "Optionen dieses Emulators."),
        OptRow::new("Steuerung", ">", "Tastenbelegung und Analog-Stick."),
        OptRow::new("Cheats", ">", "Cheats für dieses Spiel."),
        OptRow::new("Schnellvorlauf & Rücklauf", ">", "Geschwindigkeit, Vibration und Anzeige."),
        OptRow::new("Zoom", "", "Das Bild vergrößern und verschieben."),
        OptRow::new("Screenshot", "", "Ein Bild dieses Moments speichern."),
    ];
    let pic_rows = vec![
        OptRow::new("Bildskalierung", "Ganzzahlig", "Ganzzahlig nutzt ganzzahlige Skalierung."),
        OptRow::new("Aussehen", "Klar", hint),
        OptRow::new("Bildschirmrahmen", "Konsole", "Zeichnet die Konsole um das Spiel herum."),
    ];
    // Bright FFVI-like game frame behind Options.
    let bright_game = Image { w: 256, h: 224, px: vec![0xee_f4_ff; 256 * 224] };
    let corner = Corner { clock: Some("14:02".into()), wifi: false, battery: Some("84%".into()) };

    // Optional BEFORE capture simulating the exact unfixed bug (step=1, no displayDensity, GL_NEAREST 2:1, pal().void dimming).
    if save_dir.is_some() {
        for (style, tag) in [(FontStyle::Retro, "retro"), (FontStyle::Barlow, "barlow")] {
            let _style = font_style::for_this_thread(style, RetroLetters::Departure);
            retro::set_colours(retro::Colours::Cocoa);
            palette::set_blend(0);
            type_scale::set_android_display("");
            type_scale::set(type_scale::TextSize::Normal);
            scaled_layout::set_step((1440, 1440), (1440, 1440)); // bug: step stayed 1, no density
            let mut text = Text::builtin().pinned_to(style);
            text.set_translate(false);
            let mut big = vec![0u32; (logical.0 * logical.1) as usize];
            {
                let mut c = Canvas::new(&mut big, logical.0, logical.1);
                c.clear(pal().void);
                c.blit_scaled(&bright_game, 0, 180, 1440, 1080);
                c.shade_rect(0, 0, 1440, 1440, pal().void, crate::eject::PAUSE_FADE);
                let mut hits = HitMap::default();
                let page = OptionsPage {
                    heading: Some("Optionen"),
                    counts: None,
                    rows: &opt_rows,
                    sel: 0,
                    footer: None,
                    description_above_hints: false,
                    explanation: false,
                    accent: 0x6c5fa8,
                    corner: &corner,
                    picture: None,
                };
                pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
            }
            let mut nearest_720 = vec![0u32; (720 * 720) as usize];
            for y in 0..720usize {
                for x in 0..720usize {
                    nearest_720[y * 720 + x] = big[(y * 2 + 1) * 1440 + (x * 2 + 1)];
                }
            }
            write_png(&format!("before_720_{tag}_options.png"), 720, 720, &nearest_720);

            big.fill(0);
            {
                let mut c = Canvas::new(&mut big, logical.0, logical.1);
                c.clear(pal().void);
                let mut hits = HitMap::default();
                let page = OptionsPage {
                    heading: Some("Optionen › Bild"),
                    counts: None,
                    rows: &pic_rows,
                    sel: 1,
                    footer: None,
                    description_above_hints: false,
                    explanation: false,
                    accent: 0x6c5fa8,
                    corner: &corner,
                    picture: None,
                };
                pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
            }
            for y in 0..720usize {
                for x in 0..720usize {
                    nearest_720[y * 720 + x] = big[(y * 2 + 1) * 1440 + (x * 2 + 1)];
                }
            }
            write_png(&format!("before_720_{tag}_picture.png"), 720, 720, &nearest_720);
            save_zoom4(&format!("before_720_{tag}_hint_zoom4x.png"), &nearest_720, 720, 12, 610, 440, 100);
        }
    }

    // FIXED rendering: set_android_display (RG Rotate 720x720) + set_step((1440,1440), (720,720)) + Canvas::screen(..., 2) + VOID dimming.
    for (style, tag) in [(FontStyle::Retro, "retro"), (FontStyle::Barlow, "barlow")] {
        let _style = font_style::for_this_thread(style, RetroLetters::Departure);
        retro::set_colours(retro::Colours::Cocoa);
        palette::set_blend(0);
        assert_eq!(type_scale::set_android_display("290.9,290.9,320,720,720"), Some(290.9));
        type_scale::set(type_scale::TextSize::Normal);
        scaled_layout::set_step(logical, panel);
        assert_eq!(scaled_layout::step(), 2, "720x720 menu must set scaled_layout::step() == 2");

        let mut text = Text::builtin().pinned_to(style);
        text.set_translate(false);

        // A. Options page over bright FFVI screen: verify dark dimming matches Linux VOID fade (225/255).
        let mut opt_buf = vec![0u32; (panel.0 * panel.1) as usize];
        {
            let mut c = Canvas::screen(&mut opt_buf, panel, 2);
            c.clear(palette::VOID);
            c.blit_scaled(&bright_game, 0, 180, 1440, 1080);
            c.shade_rect(0, 0, 1440, 1440, palette::VOID, crate::eject::PAUSE_FADE);
            // Sample a background pixel over the dimmed bright game before painting rows.
            let sample = c.pixels()[360 * 720 + 600];
            let (r, g, b) = ((sample >> 16) & 0xff, (sample >> 8) & 0xff, sample & 0xff);
            assert!(
                r <= 34 && g <= 34 && b <= 34,
                "{tag}: bright FFVI game behind Options must be dimmed near black (got #{sample:06x})"
            );
            let mut hits = HitMap::default();
            let page = OptionsPage {
                heading: Some("Optionen"),
                counts: None,
                rows: &opt_rows,
                sel: 0,
                footer: None,
                description_above_hints: false,
                explanation: false,
                accent: 0x6c5fa8,
                corner: &corner,
                picture: None,
            };
            pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
        }
        write_png(&format!("after_720_{tag}_options.png"), 720, 720, &opt_buf);

        // B. Picture page with German bottom description: verify crisp, unbroken strokes at 720x720.
        let mut pic_buf = vec![0u32; (panel.0 * panel.1) as usize];
        {
            let mut c = Canvas::screen(&mut pic_buf, panel, 2);
            c.clear(palette::VOID);
            let mut hits = HitMap::default();
            let page = OptionsPage {
                heading: Some("Optionen › Bild"),
                counts: None,
                rows: &pic_rows,
                sel: 1,
                footer: None,
                description_above_hints: false,
                explanation: false,
                accent: 0x6c5fa8,
                corner: &corner,
                picture: None,
            };
            let painted = pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
            assert_eq!(painted.desc.join(" "), hint, "{tag}: full German hint must render without truncation");
        }
        write_png(&format!("after_720_{tag}_picture.png"), 720, 720, &pic_buf);
        save_zoom4(&format!("after_720_{tag}_hint_zoom4x.png"), &pic_buf, 720, 12, 610, 440, 100);

        // Inspect footer pixel band (left half of bottom 120 physical rows, clear of right-side hint pill).
        let fg = pal().text & 0x00ff_ffff;
        let mut solid_ink = 0usize;
        let mut partial_ink = 0usize;
        let mut non_empty_rows = 0usize;
        for y in 600..715usize {
            let mut row_ink = 0usize;
            for x in 16..420usize {
                let p = pic_buf[y * 720 + x] & 0x00ff_ffff;
                if p == fg {
                    solid_ink += 1;
                    row_ink += 1;
                } else if p != 0 {
                    partial_ink += 1;
                    row_ink += 1;
                }
            }
            if row_ink > 0 {
                non_empty_rows += 1;
            }
        }
        assert!(non_empty_rows >= 20, "{tag}: German bottom hint must span >= 20 lit physical rows (got {non_empty_rows})");
        assert!(solid_ink + partial_ink >= 800, "{tag}: German bottom hint has too few ink pixels ({})", solid_ink + partial_ink);
        if style == FontStyle::Retro {
            // Departure Mono at step == 2 on Canvas::screen(..., 2): every font pixel lands on whole physical pixels
            // with 100% solid ink and ZERO half-grey blur or dropped strokes!
            assert_eq!(
                partial_ink, 0,
                "Retro Departure Mono at step=2 must have zero blurred/half-grey pixels in 720x720 footer (got {partial_ink}, solid {solid_ink})"
            );
            assert!(solid_ink >= 1400, "Retro Departure Mono 720x720 footer strokes look thinned/dropped (only {solid_ink} solid pixels)");
        }
    }

    // 4. Audit BOTH Normal AND Large text sizes across ALL 3 font styles (Barlow, Retro Departure, Retro Pixelify)
    //    and ALL 7 target resolutions (720x720, 640x480, 1024x768, 1280x720, 1920x1080, 2560x1600, 1080x2400),
    //    covering BOTH android/player (native 2:1 Canvas::screen / Canvas::new) AND android/handheld (ScaledFrame).
    let styles = [
        (FontStyle::Retro, RetroLetters::Departure, "retro_dep"),
        (FontStyle::Retro, RetroLetters::Pixelify, "retro_pix"),
        (FontStyle::Barlow, RetroLetters::Departure, "barlow"),
    ];
    let screens: &[(&str, (u32, u32), &str, u32)] = &[
        ("RG Rotate 720x720", (720, 720), "290.9,290.9,320,720,720", 2),
        ("640x480", (640, 480), "228.6,228.6,240,640,480", 2),
        ("1024x768", (1024, 768), "400.0,400.0,420,1024,768", 1),
        ("1280x720", (1280, 720), "296.6,296.6,320,1280,720", 1),
        ("RG556 1920x1080", (1920, 1080), "401.9,401.9,480,1920,1080", 1),
        ("Tablet 2560x1600", (2560, 1600), "274.0,274.0,320,2560,1600", 1),
        ("Phone 1080x2400", (1080, 2400), "409.0,409.0,440,1080,2400", 1),
    ];

    // Optional BEFORE capture for 720x720 Large text (exact unfixed bug: step=1, no displayDensity, GL_NEAREST 2:1).
    if save_dir.is_some() {
        for (style, tag) in [(FontStyle::Retro, "retro"), (FontStyle::Barlow, "barlow")] {
            let _style = font_style::for_this_thread(style, RetroLetters::Departure);
            retro::set_colours(retro::Colours::Cocoa);
            palette::set_blend(0);
            type_scale::set_android_display("");
            type_scale::set(type_scale::TextSize::Large);
            scaled_layout::set_step((1440, 1440), (1440, 1440));
            let mut text = Text::builtin().pinned_to(style);
            text.set_translate(false);
            let mut big = vec![0u32; 1440 * 1440];
            {
                let mut c = Canvas::new(&mut big, 1440, 1440);
                c.clear(pal().void);
                let mut hits = HitMap::default();
                let page = OptionsPage {
                    heading: Some("Optionen › Bild"),
                    counts: None,
                    rows: &pic_rows,
                    sel: 1,
                    footer: None,
                    description_above_hints: false,
                    explanation: false,
                    accent: 0x6c5fa8,
                    corner: &corner,
                    picture: None,
                };
                pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
            }
            let mut nearest_720 = vec![0u32; 720 * 720];
            for y in 0..720usize {
                for x in 0..720usize {
                    nearest_720[y * 720 + x] = big[(y * 2 + 1) * 1440 + (x * 2 + 1)];
                }
            }
            write_png(&format!("before_720_{tag}_large_picture.png"), 720, 720, &nearest_720);
            save_zoom4(&format!("before_720_{tag}_large_hint_zoom4x.png"), &nearest_720, 720, 12, 580, 440, 130);
        }
    }

    let mut scaled_frame = scaled_layout::ScaledFrame::default();
    for &(screen_name, scr_panel, display_line, want_step) in screens {
        let scr_logical = scaled_layout::logical_size_for(scr_panel, true);
        for text_size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
            for &(style, letters, style_tag) in &styles {
                let _style = font_style::for_this_thread(style, letters);
                retro::set_colours(retro::Colours::Cocoa);
                palette::set_blend(0);
                assert!(type_scale::set_android_display(display_line).is_some(), "{screen_name}: valid displayDensity");
                type_scale::set(text_size);
                scaled_layout::set_step(scr_logical, scr_panel);
                assert_eq!(scaled_layout::step(), want_step, "{screen_name} {text_size:?} {style_tag}: step");

                let mut text = Text::builtin().pinned_to(style);
                text.set_translate(false);
                let _wide = type_scale::panel(type_scale::wide_page(scr_logical.0 as i32, scr_logical.1 as i32));

                // Render through android/player's exact path: Canvas::screen(..., 2) on 2:1 panels, else Canvas::new.
                let is_2x = scr_logical == (scr_panel.0 * 2, scr_panel.1 * 2);
                let buf_dim = if is_2x { scr_panel } else { scr_logical };
                let mut buf = vec![0u32; (buf_dim.0 * buf_dim.1) as usize];
                {
                    let mut c = if is_2x {
                        Canvas::screen(&mut buf, scr_panel, 2)
                    } else {
                        Canvas::new(&mut buf, scr_logical.0, scr_logical.1)
                    };
                    c.clear(palette::VOID);
                    let mut hits = HitMap::default();
                    let page = OptionsPage {
                        heading: Some("Optionen › Bild"),
                        counts: None,
                        rows: &pic_rows,
                        sel: 1,
                        footer: None,
                        description_above_hints: false,
                        explanation: false,
                        accent: 0x6c5fa8,
                        corner: &corner,
                        picture: None,
                    };
                    let painted = pause_page::paint_options(&mut c, &mut text, &mut hits, &page);
                    assert_eq!(
                        painted.desc.join(" "),
                        hint,
                        "{screen_name} {text_size:?} {style_tag}: full German hint must render"
                    );
                }

                if scr_panel == (720, 720) && text_size == type_scale::TextSize::Large {
                    if style == FontStyle::Retro && letters == RetroLetters::Departure {
                        write_png("after_720_retro_large_picture.png", 720, 720, &buf);
                        save_zoom4("after_720_retro_large_hint_zoom4x.png", &buf, 720, 12, 580, 440, 130);
                    } else if style == FontStyle::Barlow {
                        write_png("after_720_barlow_large_picture.png", 720, 720, &buf);
                        save_zoom4("after_720_barlow_large_hint_zoom4x.png", &buf, 720, 12, 580, 440, 130);
                    }
                }

                // Check footer band legibility on every screen/size/style!
                let fg = pal().text & 0x00ff_ffff;
                let bw = buf_dim.0 as usize;
                let bh = buf_dim.1 as usize;
                let y_start = bh.saturating_sub((bh / 4).max(110));
                let x_end = (bw * 55 / 100).min(bw);
                let (mut solid, mut partial, mut lit_rows) = (0usize, 0usize, 0usize);
                for y in y_start..bh {
                    let mut row_ink = 0usize;
                    for x in 8..x_end {
                        let p = buf[y * bw + x] & 0x00ff_ffff;
                        if p == fg {
                            solid += 1;
                            row_ink += 1;
                        } else if p != 0 {
                            partial += 1;
                            row_ink += 1;
                        }
                    }
                    if row_ink > 0 {
                        lit_rows += 1;
                    }
                }
                assert!(
                    lit_rows >= 8 && solid + partial >= 500,
                    "{screen_name} {text_size:?} {style_tag}: footer strokes missing/broken (rows={lit_rows}, solid={solid}, partial={partial})"
                );
                // Departure Mono is crisp 1-bit pixel art on every screen in Normal and Large, but for its one half step
                // on 2:1 panels in Normal (one and a half screen pixels per font pixel, `text::on_screen_grid`), which is
                // averaged per screen pixel as Pixelify's in-between sizes are.
                if style == FontStyle::Retro && letters == RetroLetters::Departure && !(is_2x && text_size == type_scale::TextSize::Normal) {
                    assert_eq!(
                        partial, 0,
                        "{screen_name} {text_size:?}: Departure Mono must have zero blurred pixels (got {partial}, solid {solid})"
                    );
                }

                // Also verify android/handheld's ScaledFrame path on 720x720 and 640x480 matches bit-for-bit!
                if is_2x {
                    let mut sf_out = vec![0u32; (scr_panel.0 * scr_panel.1) as usize];
                    scaled_frame.render_as(scaled_layout::Paint::Native, &mut sf_out, scr_panel, &mut |c| {
                        c.clear(palette::VOID);
                        let mut hits = HitMap::default();
                        let page = OptionsPage {
                            heading: Some("Optionen › Bild"),
                            counts: None,
                            rows: &pic_rows,
                            sel: 1,
                            footer: None,
                            description_above_hints: false,
                            explanation: false,
                            accent: 0x6c5fa8,
                            corner: &corner,
                            picture: None,
                        };
                        pause_page::paint_options(c, &mut text, &mut hits, &page);
                    });
                    assert_eq!(
                        sf_out, buf,
                        "{screen_name} {text_size:?} {style_tag}: android/player Canvas::screen output must match android/handheld ScaledFrame bit-for-bit"
                    );
                }
            }
        }
    }

    // Restore thread-local globals so other tests stay isolated.
    scaled_layout::set_step((1240, 1080), (1240, 1080));
    type_scale::set_android_display("");
    type_scale::set_density(None);
    type_scale::set(type_scale::TextSize::Normal);
}

/// Structural parity guard eliminating silent Linux vs Android drift:
/// Every single entry in `device::ANDROID_HIDES`, every Linux `option_table::GROUPS` setting excluded from
/// `ANDROID_PLAYER_SETTINGS`, and every choice excluded by `ANDROID_VALUES` must be explicitly accounted for in
/// one audited ledger with a concrete reason AND documented in `docs/PLATFORMS.md`. Adding a new Linux setting,
/// value, or hidden Android key without auditing its Android status immediately fails this test.
#[test]
fn android_linux_parity_ledger_accounts_for_every_hidden_item_and_excluded_value() {
    use crate::{device, option_table};
    use std::collections::BTreeSet;

    let platforms_doc = include_str!("../docs/PLATFORMS.md");

    // 1. Audited ledger for `device::ANDROID_HIDES`.
    const HIDDEN_LEDGER: &[(&str, &str)] = &[
        ("leds", "Linux sysfs stick/power LEDs; Android owns hardware LEDs"),
        ("haptics", "UI haptics follow Android system settings (game rumble stays on via Rumble.java)"),
        ("sync", "Syncthing is a Linux background service"),
        ("tailscale", "Tailscale is a Linux daemon; Android uses the Tailscale app"),
        ("tools", "Linux shell/system tools"),
        ("perf_fan", "Android owns CPU governor and fan control"),
        ("radios", "Android owns Wi-Fi, Bluetooth, and remote access"),
        ("time", "Android owns clock and timezone"),
        ("sleep", "Android owns screen sleep and power management"),
        ("storage", "Linux SD-card usage breakdown and clean-ups; Android exposes Hidden games directly under Settings › Games"),
        ("pc_streaming", "Linux PC streaming setup"),
        ("night_light", "Android owns night light / blue-light filter"),
        ("screen_colour", "Android owns display colour profile"),
        ("battery", "Android owns battery stats and charging"),
        ("gamelist", "EmulationStation gamelist.xml integration (ROCKNIX/Linux only)"),
        ("backup", "Linux SD-card backup tool (Android uses Settings › System › Save backup)"),
        ("test_buttons", "Linux /dev/input evdev button test"),
        ("zoom_pause", "Zoom is always available in Android player Options"),
        ("over_game", "Android player keeps Off/FPS per game in Options (no global sensors/Pixel Path)"),
        ("remember_quit", "Android player has a single Save & quit action"),
        ("quit_without_saving", "Android player has a single Save & quit action"),
        ("pixel_path", "Pixel Path diagnostic overlay is Linux pocket-core only"),
        ("pixel_path_live", "Pixel Path live strip is Linux pocket-core only"),
        ("run_ahead", "Android player emulation loop has no run-ahead"),
        ("moment_in_play", "In-play photo moment overlay is Linux pocket-core GL only"),
        ("lower_screen", "RG DS Plus Linux second-panel driver; Android owns secondary displays"),
        ("cartridge", "Linux second-SD-card Cartridge mode; Android has single storage"),
        ("on_start", "Linux boot-into-last-game autostart"),
        ("last_game", "Tour card for Linux on_start"),
        ("controllers", "Linux controller mapping list; Android uses InputDevice roster"),
        ("kids", "Kids mode has no exit lock in Android player"),
        ("import_saves", "Linux SD-card Games row; Android exposes unified battery-save migration via First-start and Settings › System › Advanced › Import existing library"),
        ("card_import", "Linux copy from another mounted card or drive (Android reads picked folders in place, Save backup for saves)"),
        ("tv_plays_game", "Cabinet TV live demo runs a second Linux pocket-core process; Android player is a separate Activity"),
        ("pocket_tv_live", "Pocket TV live gameplay demos run pocket-core --showcase; Android uses the CRT slideshow"),
        ("game_table", "In-game Manual & notes reader is Linux pocket-core only"),
        ("clock_format", "The status corner follows Android's own 12/24-hour setting (phone_corner)"),
        ("addons", "Pocket Media is built into the Android app; Linux installs it as an add-on"),
    ];
    // The other way round: every page only Android has is hidden on Linux, shown on Android and documented.
    for &key in device::ANDROID_ONLY {
        assert!(device::hides_with(key, true, false, false, false), "{key} is Android's alone");
        assert!(!device::hides_with(key, false, false, true, false), "{key} shows on Android");
        assert!(platforms_doc.contains(&format!("`{key}`")), "docs/PLATFORMS.md must document Android-only key `{key}`");
    }
    let hides_actual: BTreeSet<&str> = device::ANDROID_HIDES.iter().copied().collect();
    let hides_ledger: BTreeSet<&str> = HIDDEN_LEDGER.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        hides_actual, hides_ledger,
        "device::ANDROID_HIDES drifted from the audited parity ledger! Update HIDDEN_LEDGER and docs/PLATFORMS.md"
    );
    for &(key, reason) in HIDDEN_LEDGER {
        assert!(!reason.trim().is_empty(), "ANDROID_HIDES key {key} needs a non-empty reason");
        assert!(
            platforms_doc.contains(&format!("`{key}`")),
            "docs/PLATFORMS.md must document hidden Android key `{key}`"
        );
    }
    for sys in ["sega32x", "segacd", "pcenginecd", "fds"] {
        assert!(
            platforms_doc.contains(&format!("`{sys}`")),
            "docs/PLATFORMS.md must document Android built-in system `{sys}`"
        );
    }

    // 2. Audited ledger for `option_table::GROUPS` settings NOT in `ANDROID_PLAYER_SETTINGS` (This game page).
    const EXCLUDED_GAME_SETTINGS: &[(&str, &str)] = &[
        ("sharpness", "Android player offers preset Looks only, no Custom split"),
        ("effect", "Android player offers preset Looks only, no Custom split"),
        ("orientation", "Android player does not rotate picture + D-pad for TATE"),
        ("resolution", "Offered in Android player Options › Picture (per-handheld GPU class)"),
        ("mode7", "Offered in Android player Options › Picture (bsnes-hd built in)"),
        ("dc_widescreen", "Offered in Android player Options › Picture (Flycast)"),
        ("hk_save", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_load", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_slot", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_ff", "Android configures its fast-forward button and Toggle/Hold mode under Options › Speed & rumble"),
        ("hk_rewind", "Android configures its rewind button under Options › Speed & rumble"),
        ("hk_shot", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_over", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_zoom", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("hk_quit", "Android owns the Home key (no configurable HOME shortcuts page)"),
        ("ff_speed", "Offered in Android player Options › Speed, rumble, fan"),
        ("android_ff_key", "Offered in Android player Options › Speed, rumble, fan"),
        ("android_ff_mode", "Offered in Android player Options › Speed, rumble, fan"),
        ("android_rw_key", "Offered in Android player Options › Speed, rumble, fan"),
        ("rewind", "Offered in Android player Options › Speed, rumble, fan"),
        ("timeline", "Offered in Android player Options › Earlier states"),
        ("over_game", "Offered as Off/FPS in Android player Options (no sensors/Pixel Path)"),
        ("rumble", "Offered in Android player Options › Speed, rumble, fan"),
        ("performance", "Android owns CPU governor"),
        ("fan", "Android owns cooling/fan"),
        ("run_ahead", "Android player emulation loop has no run-ahead"),
    ];
    let all_group_keys: BTreeSet<&str> = option_table::GROUPS.iter().flat_map(|g| g.settings.iter().map(|s| s.key)).collect();
    let android_game_keys: BTreeSet<&str> = option_table::ANDROID_PLAYER_SETTINGS.iter().copied().collect();
    let excluded_actual: BTreeSet<&str> = all_group_keys.difference(&android_game_keys).copied().collect();
    let excluded_ledger: BTreeSet<&str> = EXCLUDED_GAME_SETTINGS.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        excluded_actual, excluded_ledger,
        "option_table::GROUPS vs ANDROID_PLAYER_SETTINGS drifted from the audited parity ledger! Enable on Android or update EXCLUDED_GAME_SETTINGS + docs/PLATFORMS.md"
    );
    for &(key, reason) in EXCLUDED_GAME_SETTINGS {
        assert!(!reason.trim().is_empty(), "excluded setting {key} needs a non-empty reason");
        assert!(
            platforms_doc.contains(&format!("`{key}`")),
            "docs/PLATFORMS.md must document excluded game setting `{key}`"
        );
    }

    // 3. Audited ledger for choices in `option_table::ANDROID_VALUES` excluded on Android.
    const EXCLUDED_VALUES: &[((&str, &str), &str)] = &[
        (("scaling", "integer-smaller"), "Android player has one Integer scaling mode (reads as native)"),
        (("look", "custom"), "Android player offers preset Looks only, no Custom Sharpness/Effect split"),
        (("frame", "ambient"), "Ambient live border glow is Linux pocket-core shader only (reads as none)"),
    ];
    let mut excluded_vals_actual: BTreeSet<(&str, &str)> = BTreeSet::new();
    for &(key, offered) in option_table::ANDROID_VALUES {
        let setting = option_table::setting(key).unwrap_or_else(|| panic!("ANDROID_VALUES key {key} missing from GROUPS"));
        for c in setting.choices {
            if !offered.contains(&c.value) {
                excluded_vals_actual.insert((key, c.value));
            }
        }
    }
    let excluded_vals_ledger: BTreeSet<(&str, &str)> = EXCLUDED_VALUES.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        excluded_vals_actual, excluded_vals_ledger,
        "option_table::ANDROID_VALUES excluded choices drifted from the audited parity ledger! Enable on Android or update EXCLUDED_VALUES + docs/PLATFORMS.md"
    );
    // Each excluded value on its own setting's row of the table: Linux lists the choice, Android does not, and the reason
    // names the stored value (what a saved choice reads as on Android).
    for &((key, val), reason) in EXCLUDED_VALUES {
        assert!(!reason.trim().is_empty(), "excluded value {key}={val} needs a non-empty reason");
        let label = option_table::setting(key).and_then(|s| s.choices.iter().find(|c| c.value == val)).map(|c| c.label.replace(',', "")).unwrap();
        let rows: Vec<Vec<&str>> = platforms_doc
            .lines()
            .filter(|l| l.starts_with('|'))
            .map(|l| l.trim_matches('|').split(" | ").map(str::trim).collect::<Vec<_>>())
            .filter(|cells| cells.len() == 4 && cells[0].contains(&format!("`{key}`")))
            .collect();
        assert_eq!(rows.len(), 1, "docs/PLATFORMS.md needs exactly one table row for `{key}`, found {}", rows.len());
        let (linux, android, why) = (rows[0][1], rows[0][2], rows[0][3]);
        let lists = |cell: &str| cell.split([',', '(', ')']).map(str::trim).any(|c| c.eq_ignore_ascii_case(&label) || c.ends_with(&format!(" {label}")));
        assert!(lists(linux), "docs/PLATFORMS.md row `{key}`: the Linux column must offer {label}: {linux}");
        assert!(!lists(android), "docs/PLATFORMS.md row `{key}`: the Android column must not offer {label}: {android}");
        assert!(why.contains(&format!("`{val}`")), "docs/PLATFORMS.md row `{key}` must say what a saved `{val}` reads as: {why}");
    }
}

/// Structural guard: `Console` frame (`frames_v2`) + `frame_gb` on Android, plus `picture-first` fallback to `Auto`.
/// Verifies option table, `pause_options`, `this_game_page`, `picture::Settings` options/style/place/frame_plan,
/// Linux pixel-for-pixel placement parity in controller mode, touch-pad safety in portrait/landscape phone mode,
/// and real `bezel::generate` + headless GLES `render_preview` rendering across RG Rotate, RG556, and phone panels.
#[test]
fn android_console_frame_parity_and_geometry() {
    use crate::{
        bezel::{self, Style},
        frames_v2::{self, GbModel, Kind, Variant},
        option_table, pause_options, this_game_page,
        video::{FrameMode, VideoSettings},
    };
    use std::collections::BTreeMap;

    // 1. Option table & UI screens expose Console and frame_gb on Android, and map legacy picture-first to Auto.
    let android_frames = option_table::ANDROID_VALUES.iter().find(|(k, _)| *k == "frame").unwrap().1;
    assert!(android_frames.contains(&"console"), "ANDROID_VALUES frame must offer console");
    assert!(!android_frames.contains(&"picture-first"), "ANDROID_VALUES frame must not offer picture-first");
    assert!(option_table::ANDROID_PLAYER_SETTINGS.contains(&"frame_gb"), "ANDROID_PLAYER_SETTINGS must include frame_gb");
    assert_eq!(option_table::android_reading("frame", "console"), "console");
    assert_eq!(option_table::android_reading("frame", "picture-first"), "auto");
    assert_eq!(option_table::android_reading("frame", "ambient"), "none");
    assert_eq!(FrameMode::parse("picture-first"), FrameMode::Auto);

    for sys in ["gba", "gb", "gbc", "snes", "nds", "psx"] {
        let vals: Vec<_> = pause_options::setting_choices("frame", sys, None).iter().map(|c| c.value).collect();
        assert!(vals.contains(&"console"), "{sys}: pause_options must offer console");
        assert!(!vals.contains(&"picture-first"), "{sys}: pause_options must not offer picture-first");
    }
    let gb_console: BTreeMap<String, String> = [("frame".into(), "console".into())].into();
    let gb_keys: Vec<_> = pause_options::picture_settings("gb", None, &gb_console).iter().map(|s| s.key).collect();
    assert!(gb_keys.contains(&"frame_gb"), "pause_options must show frame_gb for gb + console: {gb_keys:?}");
    assert!(option_table::applies_in("frame_gb", "gb", true));
    assert!(option_table::applies_in("frame_gb", "gbc", true));
    assert!(!option_table::applies_in("frame_gb", "gba", true));

    // This game -> Picture must show frame_gb when frame == console on GB/GBC (and applies_in(..., true) is true).
    let dir = crate::testutil::TestDir::new("android-frames-v2-parity");
    let rom = dir.join("Tetris.gb");
    std::fs::write(&rom, b"rom").unwrap();
    std::fs::create_dir_all(dir.join("game-settings")).unwrap();
    std::fs::write(dir.join("game-settings/gb.json"), r#"{"frame":"console","frame_gb":"pocket"}"#).unwrap();
    let page = this_game_page::ThisGamePage::new(
        this_game_page::Subject {
            system: "gb".into(),
            system_name: "Game Boy".into(),
            name: "Tetris".into(),
            rom: rom.clone(),
            hosted: true,
            on_pocket_core: true,
            core: "gambatte".into(),
            runs_on: "Gambatte on pocket-core".into(),
            emu: None,
        },
        &dir,
        crate::emu_settings::Files { system_cfg: dir.join("system.cfg"), root: dir.to_path_buf() },
    );
    assert!(
        page.picture_rows().contains(&this_game_page::Row::Setting("frame_gb")),
        "ThisGamePage::picture_rows must include frame_gb when frame == console"
    );

    // picture::Settings::options() exposes Console (not Picture first), and frame_style() returns Style::V2.
    let s_gb = picture::Settings::load(&dir, "gb", &rom, Default::default());
    let frame_opt = s_gb.options().into_iter().find(|o| o.key == "picture.frame").unwrap();
    let labels: Vec<&str> = frame_opt.values.iter().map(|v| v.label.as_str()).collect();
    assert!(labels.contains(&"Console") && !labels.contains(&"Picture first"), "Mobile sheet options mismatch: {labels:?}");
    assert_eq!(
        s_gb.frame_style("gb"),
        Some(Style::V2(frames_v2::design(Variant::Console, "gb", GbModel::Pocket))),
        "frame_gb=pocket must flow through picture::Settings::frame_style"
    );
    for (gb_val, want_kind) in [("auto", Kind::GameBoy(GbModel::Dmg)), ("dmg", Kind::GameBoy(GbModel::Dmg)), ("pocket", Kind::GameBoy(GbModel::Pocket)), ("color", Kind::GameBoy(GbModel::Color))] {
        let mut s = picture::Settings::load(&dir, "gb", std::path::Path::new("x.gb"), Default::default());
        s.set_values(&[("frame", "console".into()), ("frame_gb", gb_val.into())]).unwrap();
        match s.frame_style("gb") {
            Some(Style::V2(d)) => assert_eq!((d.variant, d.kind), (Variant::Console, want_kind), "gb {gb_val}"),
            other => panic!("expected Style::V2 for gb {gb_val}, got {other:?}"),
        }
    }

    // 2. Geometry & bezel::generate checks across RG Rotate (720x720), RG556 (1920x1080), and portrait phone (1080x2400 touch).
    let systems = [
        ("gba", (240u32, 160u32), 1.5f64),
        ("gb", (160, 144), 160.0 / 144.0),
        ("snes", (256, 224), 4.0 / 3.0),
        ("nds", (256, 384), 256.0 / 384.0),
        ("psx", (320, 240), 4.0 / 3.0),
    ];
    let screens = [
        ("RG Rotate 720x720", (720i32, 720i32), (0, 0, 720, 720), (1440, 1440), false),
        ("RG556 1920x1080", (1920, 1080), (0, 0, 1920, 1080), (1920, 1080), false),
        ("Portrait 1080x2400 touch", (1080, 2400), (0, 48, 1080, 2304), (864, 1843), true),
    ];
    for (label, window, view, logical, touch) in screens {
        for (system, native, aspect) in systems {
            for frame in ["console"] {
                for scaling in ["native", "aspect"] {
                    let mut s = picture::Settings::load(&dir, system, std::path::Path::new("g.rom"), Default::default());
                    s.set_values(&[("frame", frame.into()), ("scaling", scaling.into())]).unwrap();
                    let style = s.frame_style(system).expect("V2 style");
                    assert!(matches!(style, Style::V2(_)), "{label} {system} {frame}: expected Style::V2, got {style:?}");

                    let space = s.place(window, view, logical, native, aspect, touch);
                    assert!(space.game.w > 0 && space.game.h > 0, "{label} {system} {frame} {scaling}: empty game rect");
                    assert!(
                        space.game.x >= 0 && space.game.y >= 0 && space.game.x + space.game.w <= space.size.0 && space.game.y + space.game.h <= space.size.1,
                        "{label} {system} {frame} {scaling}: game {:?} outside space {:?}",
                        space.game, space.size
                    );
                    if !touch {
                        // Controller mode MUST match Linux VideoSettings::picture_rect pixel for pixel!
                        let linux = VideoSettings {
                            scaling: crate::video::Scaling::parse(scaling),
                            frame: FrameMode::parse(frame),
                            ..Default::default()
                        };
                        let want = linux.picture_rect(system, window.0 as u32, window.1 as u32, native.0, native.1, aspect as f32);
                        assert_eq!(
                            (space.game.x as u32, space.game.y as u32, space.game.w as u32, space.game.h as u32),
                            (want.x, want.y, want.w, want.h),
                            "{label} {system} {frame} {scaling}: Android place() drifted from Linux picture_rect"
                        );
                    } else {
                        // Portrait touch: game and frame room must stay clear of the touch pad at the bottom.
                        let room_h = (logical.1 - 510).max(logical.1 / 2);
                        assert!(
                            space.game.y + space.game.h <= room_h,
                            "{label} {system} {frame} {scaling}: game {:?} enters touch pad below {room_h}",
                            space.game
                        );
                    }

                    let pad = if touch { (0, (logical.1 - 510).max(logical.1 / 2)) } else { (0, space.size.1) };
                    let room = picture::Settings::frame_room(space.size, touch, space.game, pad);
                    let plan = s.frame_plan(system, space.size, space.view, room, space.game, native.0);
                    let plan = plan.unwrap_or_else(|| panic!("{label} {system} {frame} {scaling}: missing frame_plan"));
                    assert_eq!(plan.style, style);
                    assert!(plan.hole.x + plan.hole.w <= plan.room.2 && plan.hole.y + plan.hole.h <= plan.room.3);
                    // Verify real CPU frame generation succeeds and leaves the picture hole clear (excluding DS hinge inlay).
                    if scaling == "native" {
                        let b = bezel::generate(plan.style, plan.room.2, plan.room.3, plan.hole, plan.px)
                            .unwrap_or_else(|| panic!("{label} {system} {frame}: bezel::generate returned None"));
                        assert_eq!((b.w, b.h), (plan.room.2, plan.room.3));
                        for by in [plan.hole.y, plan.hole.y + plan.hole.h - 1] {
                            for bx in [plan.hole.x, plan.hole.x + plan.hole.w - 1] {
                                if b.inlay.is_some_and(|r| bx >= r.x && bx < r.x + r.w && by >= r.y && by < r.y + r.h) {
                                    continue;
                                }
                                let a = b.rgba[((by * b.w + bx) * 4 + 3) as usize];
                                assert_eq!(a, 0, "{label} {system} {frame}: frame covers game corner ({bx},{by})");
                            }
                        }
                    }
                }
            }
            // Fullscreen in controller mode fills the whole window and plans no frame.
            if !touch {
                let mut s = picture::Settings::load(&dir, system, std::path::Path::new("g.rom"), Default::default());
                s.set_values(&[("frame", "console".into()), ("scaling", "fullscreen".into())]).unwrap();
                let space = s.place(window, view, logical, native, aspect, false);
                assert_eq!((space.game.x, space.game.y, space.game.w, space.game.h), (0, 0, window.0, window.1));
                let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
                assert!(s.frame_plan(system, space.size, space.view, room, space.game, native.0).is_none());
            }
        }
    }

    // 3. Headless GLES live preview check: render_preview paints visible Console frame around the game.
    if let Some((mut gfx, context, _fbo)) = compositor() {
        gfx.frame_in_background(false);
        let game_img = Image { w: 240, h: 160, px: vec![0x20_c0_40; 240 * 160] };
        let window = (360i32, 360i32);
        let view = (0, 0, 360, 360);
        for frame in ["console"] {
            let mut s = picture::Settings::load(&dir, "gba", std::path::Path::new("a.gba"), Default::default());
            s.set_values(&[("frame", frame.into()), ("scaling", "aspect".into())]).unwrap();
            let space = s.place(window, view, window, (240, 160), 1.5, false);
            let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
            let plan = s.frame_plan("gba", space.size, space.view, room, space.game, 240).unwrap();
            let (rgba, drawn) = gfx
                .render_preview(window, view, (&game_img, space.game), Some(&plan), (space.size, space.view), None)
                .expect("offscreen preview");
            assert!(drawn, "{frame}: synchronous frame must report drawn=true");
            // Top border pixel outside the game hole must show non-black Console frame artwork.
            let border_lit = (0..space.game.y.max(0) as usize).any(|y| {
                (0..360usize).any(|x| {
                    let i = (y * 360 + x) * 4;
                    rgba[i] > 10 || rgba[i + 1] > 10 || rgba[i + 2] > 10
                })
            });
            assert!(border_lit, "{frame}: Picture page live preview drew no visible frame pixels around the game");
        }
        drop(gfx);
        drop(context);
    }
}

/// Structural parity guard for the SimpleTex handheld LCD look across Android and Linux:
/// - Offered on handheld consoles beside LCD grid (including GBA, GB, GBC, NDS, 3DS, PSP, PS Vita), omitted on TV consoles.
/// - Exposes GBA `lcd_colour` on Android's pause menu and passes `(Crisp, SimpleTex, true/false)` into the shared GLES shader.
/// - Renders identical pixels through Android's `Graphics::render_preview` and Linux's `video::Renderer::render_offscreen`
///   with full OLED brightness preservation (brighter than LCD grid), micro-texture grain inside flat cells, pure black,
///   and GBA colour correction when enabled.
#[test]
fn android_simpletex_parity_brightness_texture_and_gba_colours() {
    use crate::{option_table, pause_options, picture_fx as fx, video::{Effect, Scaling, Sharpness, VideoSettings}};

    // 1. Option table & pause_options parity on handhelds vs TV consoles.
    let android_looks = option_table::ANDROID_VALUES.iter().find(|(k, _)| *k == option_table::LOOK).unwrap().1;
    assert!(android_looks.contains(&"simpletex"), "ANDROID_VALUES must offer simpletex");
    for sys in ["gb", "gbc", "gba", "gamegear", "ngpc", "wonderswan", "atarilynx", "pokemini", "nds", "3ds", "psp", "psvita"] {
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        let lcd_pos = vals.iter().position(|&v| v == "lcd").expect("handheld offers lcd");
        assert_eq!(vals.get(lcd_pos + 1).copied(), Some("simpletex"), "{sys}: SimpleTex must stand right next to LCD grid: {vals:?}");
    }
    for sys in ["nes", "snes", "megadrive", "psx", "n64", "dreamcast", "arcade"] {
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        assert!(!vals.contains(&"simpletex"), "{sys}: TV console must not offer SimpleTex: {vals:?}");
    }

    // 2. picture::Settings variant & GBA lcd_colour integration.
    let dir = crate::testutil::TestDir::new("android-simpletex-parity");
    let mut s_gba = picture::Settings::load(&dir, "gba", std::path::Path::new("Minish.gba"), Default::default());
    s_gba.set_values(&[("sharpness", "crisp".into()), ("effect", "simpletex".into()), ("lcd_colour", "off".into())]).unwrap();
    assert_eq!(s_gba.variant("gba"), (Sharpness::Crisp, Effect::SimpleTex, false));
    assert!(pause_options::picture_settings("gba", None, &s_gba.values()).iter().any(|s| s.key == "lcd_colour"), "GBA SimpleTex must show LCD colours row");
    s_gba.set_values(&[("lcd_colour", "on".into())]).unwrap();
    assert_eq!(s_gba.variant("gba"), (Sharpness::Crisp, Effect::SimpleTex, true));
    assert_eq!(s_gba.variant("gbc"), (Sharpness::Crisp, Effect::SimpleTex, false), "GBA LCD colours stay GBA-only");

    // 3. Real GLES pixel-output check on fractional scale (240x160 -> 540x360 = 2.25x and 1080x720 = 4.5x).
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (240u32, 160u32);
    let px: Vec<u32> = (0..w * h).map(|i| {
        let (x, y) = (i % w, i / w);
        if x < 60 && y < 60 { 0x000000 } else if x < 160 { 0x909090 } else { 0xe05040 }
    }).collect();
    let img = Image { w, h, px: px.clone() };
    let (vw, vh) = (1080i32, 720i32); // 4.5x fractional GBA Aspect
    let view = (0, 0, vw, vh);
    let rect = Area::new(0, 0, vw, vh);

    let variants = [
        ("clean", (Sharpness::Crisp, Effect::None, false)),
        ("grid", (Sharpness::Sharp, Effect::Grid, false)),
        ("simpletex", (Sharpness::Crisp, Effect::SimpleTex, false)),
        ("simpletex_gba", (Sharpness::Crisp, Effect::SimpleTex, true)),
    ];
    let mut android_shots: Vec<(&str, Vec<u8>)> = Vec::new();
    {
        let Some((mut gfx, context, _fbo)) = compositor() else { return };
        for (name, var) in variants {
            gfx.variant = var;
            let (rgba, _) = gfx.render_preview((vw, vh), view, (&img, rect), None, ((vw, vh), view), None).expect("android preview");
            android_shots.push((name, rgba));
        }
        drop(gfx);
        drop(context);
    }

    // Compare every variant pixel-for-pixel against Linux's pocket-core Renderer!
    let (gl, _headless) = crate::headless_gl::context().unwrap();
    let mut linux = crate::video::Renderer::new(gl).unwrap();
    let data: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    linux.set_frame_source("gba", &[]);
    linux.upload(&crate::libretro::Frame { width: w, height: h, pitch: (w * 4) as usize, format: crate::libretro::PIXEL_XRGB8888, data });
    for ((name, android_rgba), (_, (sharpness, effect, lcd_colour))) in android_shots.iter().zip(variants) {
        let vs = VideoSettings { scaling: Scaling::Fullscreen, sharpness, effect, lcd_colour, ..Default::default() };
        let linux_rgba = linux.render_offscreen(vw as u32, vh as u32, 1.5, &vs);
        let worst = android_rgba.chunks_exact(4).zip(linux_rgba.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= 2, "{name}: Android GLES pixels drifted from Linux pocket-core by {worst}");
    }

    let mid_luma = |rgba: &[u8]| -> f32 {
        let mut s = 0.0f64;
        let mut n = 0usize;
        for y in 300..500usize {
            for x in 360..600usize {
                let i = (y * vw as usize + x) * 4;
                s += fx::lin(rgba[i + 1] as f32 / 255.0) as f64;
                n += 1;
            }
        }
        (s / n as f64) as f32
    };
    let (l_clean, l_grid, l_st, l_gba) = (mid_luma(&android_shots[0].1), mid_luma(&android_shots[1].1), mid_luma(&android_shots[2].1), mid_luma(&android_shots[3].1));
    assert!((l_st / l_clean - 1.0).abs() < 0.025, "Android SimpleTex must preserve brightness vs Clean (clean={l_clean}, st={l_st})");
    assert!(l_st > l_grid * 1.12, "Android SimpleTex must stay brighter than LCD grid (st={l_st}, grid={l_grid})");
    assert!(l_gba < l_st * 0.85, "GBA LCD colours must darken mid-grey on SimpleTex (st={l_st}, gba={l_gba})");
    // Black corner stays pure black.
    for y in 20..100usize {
        for x in 20..100usize {
            let i = (y * vw as usize + x) * 4;
            assert_eq!(&android_shots[2].1[i..i + 3], &[0, 0, 0], "SimpleTex black corner ({x},{y}) must stay pure OLED black");
        }
    }
    // SimpleTex differs from both Clean and LCD grid.
    assert_ne!(android_shots[2].1, android_shots[0].1, "SimpleTex must differ from Clean");
    assert_ne!(android_shots[2].1, android_shots[1].1, "SimpleTex must differ from LCD grid");
}

/// Structural parity guard for the Trinitron home-console CRT look across Android and Linux:
/// - Offered on TV, home and arcade consoles right beside Old TV, omitted on handheld consoles.
/// - Loads/saves `("crisp", "trinitron")` in Android `picture::Settings` and passes `(Crisp, Trinitron, false)`
///   into the shared GLES shader without needing mipmap copies.
/// - Renders identical pixels through Android's `Graphics::render_preview` and Linux's `video::Renderer::render_offscreen`
///   at 1080p fractional scale (4.5x), with brighter OLED output than Old TV, adaptive scanlines, fine 3-column RGB
///   aperture grille, subtle horizontal halation, and pure OLED black.
#[test]
fn android_trinitron_parity_adaptive_scanlines_grille_halation_and_brightness() {
    use crate::{option_table, pause_options, picture_fx as fx, video::{Effect, Scaling, Sharpness, VideoSettings}};

    // 1. Option table & pause_options parity on TV consoles vs handhelds.
    let android_looks = option_table::ANDROID_VALUES.iter().find(|(k, _)| *k == option_table::LOOK).unwrap().1;
    assert!(android_looks.contains(&"trinitron"), "ANDROID_VALUES must offer trinitron");
    for sys in ["nes", "snes", "megadrive", "mastersystem", "psx", "n64", "pcengine", "saturn", "dreamcast", "arcade", "neogeo", "segacd", "sega32x", "atari2600"] {
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        let oldtv_pos = vals.iter().position(|&v| v == "oldtv").expect("TV console offers oldtv");
        assert_eq!(vals.get(oldtv_pos + 1).copied(), Some("trinitron"), "{sys}: Trinitron must stand right next to Old TV: {vals:?}");
    }
    for sys in ["gb", "gbc", "gba", "gamegear", "ngpc", "wonderswan", "atarilynx", "pokemini", "nds", "3ds", "psp", "psvita"] {
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        assert!(!vals.contains(&"trinitron"), "{sys}: handheld must not offer Trinitron: {vals:?}");
    }

    // 2. picture::Settings persistence & variant selection.
    let dir = crate::testutil::TestDir::new("android-trinitron-parity");
    let mut s_snes = picture::Settings::load(&dir, "snes", std::path::Path::new("Chrono.sfc"), Default::default());
    s_snes.set_values(&[("sharpness", "crisp".into()), ("effect", "trinitron".into())]).unwrap();
    assert_eq!(s_snes.variant("snes"), (Sharpness::Crisp, Effect::Trinitron, false));
    assert_eq!(pause_options::setting_value_of(option_table::LOOK, "snes", None, &s_snes.values()), "trinitron");

    // 3. Real GLES pixel-output check at 1440x1080 (4.5x 320x240 1080p Aspect).
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (320u32, 240u32);
    let px: Vec<u32> = (0..w * h).map(|i| {
        let (x, y) = (i % w, i / w);
        if (80..96).contains(&x) && y < 60 {
            0xffffff // bright vertical bar beside black for horizontal halation check
        } else if x < 120 && y < 60 {
            0x000000 // pure black corner and backdrop beside bright bar
        } else if y < 120 {
            0x303030 // dark band for deep adaptive scanlines
        } else if x < 180 {
            0x808080 // mid-grey band for brightness + neutral RGB aperture grille check
        } else {
            0xe8e8e8 // bright band for wide blooming scanlines
        }
    }).collect();
    let img = Image { w, h, px: px.clone() };
    let (vw, vh) = (1440i32, 1080i32);
    let view = (0, 0, vw, vh);
    let rect = Area::new(0, 0, vw, vh);

    let variants = [
        ("clean", (Sharpness::Crisp, Effect::None, false)),
        ("scanlines", (Sharpness::Crisp, Effect::Scanlines, false)),
        ("oldtv", (Sharpness::Crisp, Effect::Crt, false)),
        ("trinitron", (Sharpness::Crisp, Effect::Trinitron, false)),
    ];
    let mut android_shots: Vec<(&str, Vec<u8>)> = Vec::new();
    {
        let Some((mut gfx, context, _fbo)) = compositor() else { return };
        for (name, var) in variants {
            gfx.variant = var;
            let (rgba, _) = gfx.render_preview((vw, vh), view, (&img, rect), None, ((vw, vh), view), None).expect("android preview");
            android_shots.push((name, rgba));
        }
        drop(gfx);
        drop(context);
    }

    // Compare every variant pixel-for-pixel against Linux's pocket-core Renderer.
    let (gl, _headless) = crate::headless_gl::context().unwrap();
    let mut linux = crate::video::Renderer::new(gl).unwrap();
    let data: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    linux.set_frame_source("psx", &[]);
    linux.upload(&crate::libretro::Frame { width: w, height: h, pitch: (w * 4) as usize, format: crate::libretro::PIXEL_XRGB8888, data });
    for ((name, android_rgba), (_, (sharpness, effect, lcd_colour))) in android_shots.iter().zip(variants) {
        let vs = VideoSettings { scaling: Scaling::Fullscreen, sharpness, effect, lcd_colour, ..Default::default() };
        let linux_rgba = linux.render_offscreen(vw as u32, vh as u32, 4.0 / 3.0, &vs);
        let worst = android_rgba.chunks_exact(4).zip(linux_rgba.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= 2, "{name}: Android GLES pixels drifted from Linux pocket-core by {worst}");
    }

    let at = |rgba: &[u8], x: usize, y: usize| -> [f32; 3] {
        let i = (y * vw as usize + x) * 4;
        [0, 1, 2].map(|c| rgba[i + c] as f32 / 255.0)
    };
    let mid_luma = |rgba: &[u8]| -> f32 {
        let (mut s, mut n) = (0.0f64, 0usize);
        for y in 630..810usize {
            for x in 180..450usize {
                let p = at(rgba, x, y);
                s += ((fx::lin(p[0]) + fx::lin(p[1]) + fx::lin(p[2])) / 3.0) as f64;
                n += 1;
            }
        }
        (s / n as f64) as f32
    };
    let (l_old, l_trin) = (mid_luma(&android_shots[2].1), mid_luma(&android_shots[3].1));
    assert!(l_trin > l_old * 1.12, "Android Trinitron must stay clearly brighter than Old TV (trin={l_trin}, oldtv={l_old})");

    // Pure OLED black corner stays strictly [0, 0, 0].
    for y in 20..120usize {
        for x in 20..120usize {
            let i = (y * vw as usize + x) * 4;
            assert_eq!(&android_shots[3].1[i..i + 3], &[0, 0, 0], "Trinitron black corner ({x},{y}) must stay pure OLED black");
        }
    }
    // 3-column RGB aperture grille in mid-grey band (x = 300, 301, 302 -> R, G, B).
    let (mr, mg, mb) = (at(&android_shots[3].1, 300, 720), at(&android_shots[3].1, 301, 720), at(&android_shots[3].1, 302, 720));
    assert!(mr[0] > mr[1] && mg[1] > mg[0] && mb[2] > mb[0], "Android Trinitron RGB grille: {mr:?} {mg:?} {mb:?}");
    // Subtle horizontal halation right beside the bright vertical bar (texel 96 -> x = 432, 2 px right = x = 434).
    let halo = at(&android_shots[3].1, 434, 137)[1];
    let clean_halo = at(&android_shots[0].1, 434, 137)[1];
    assert!(clean_halo < 0.01 && halo > 0.04 && halo < 0.35, "Android Trinitron horizontal halation: clean={clean_halo}, trin={halo}");

    // Trinitron differs visibly from Clean, Scanlines, and Old TV.
    assert_ne!(android_shots[3].1, android_shots[0].1, "Trinitron must differ from Clean");
    assert_ne!(android_shots[3].1, android_shots[1].1, "Trinitron must differ from Scanlines");
    assert_ne!(android_shots[3].1, android_shots[2].1, "Trinitron must differ from Old TV");
}

/// Structural parity guard for the lightweight 60-fps CRT Phosphor look across Android and Linux:
/// - Offered on TV, home and arcade consoles, omitted on handheld consoles, and kept outside `HEAVY_EFFECTS`.
/// - Loads/saves `("crisp", "phosphor")` and `("sharp", "phosphor")` in Android `picture::Settings` and passes
///   `Effect::CrtPhosphor` into the shared GLES shader with 0 mipmaps.
/// - Renders identical pixels through Android's `Graphics::render_preview` and Linux's `video::Renderer::render_offscreen`
///   at both 640x480 (2-px magenta/green mask) and 1024x768 (3-px RGB aperture grille).
#[test]
fn android_crt_phosphor_parity_640x480_and_1024x768() {
    use crate::{look, option_table, pause_options, video::{Effect, Scaling, Sharpness, VideoSettings}};

    // 1. Option table, small-GPU availability & pause_options parity on TV consoles vs handhelds.
    let android_looks = option_table::ANDROID_VALUES.iter().find(|(k, _)| *k == option_table::LOOK).unwrap().1;
    assert!(android_looks.contains(&"phosphor"), "ANDROID_VALUES must offer phosphor");
    assert!(!look::HEAVY_EFFECTS.contains(&"phosphor"), "CRT Phosphor must stay outside HEAVY_EFFECTS");
    assert!(look::effect_full_speed("phosphor", true), "CRT Phosphor must be full-speed on small GPUs");
    for sys in ["nes", "snes", "megadrive", "mastersystem", "psx", "n64", "pcengine", "saturn", "dreamcast", "arcade", "neogeo"] {
        assert!(look::offered_for(look::Look::CrtPhosphor, Some(sys), true), "{sys}: CRT Phosphor must be offered on small GPUs");
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        assert!(vals.contains(&"phosphor"), "{sys}: TV console must offer CRT Phosphor: {vals:?}");
    }
    for sys in ["gb", "gbc", "gba", "gamegear", "ngpc", "wonderswan", "atarilynx", "pokemini", "nds", "3ds", "psp", "psvita"] {
        assert!(!look::offered_for(look::Look::CrtPhosphor, Some(sys), true), "{sys}: handheld must not offer CRT Phosphor");
        let vals: Vec<_> = pause_options::setting_choices(option_table::LOOK, sys, None).iter().map(|c| c.value).collect();
        assert!(!vals.contains(&"phosphor"), "{sys}: handheld must not offer CRT Phosphor: {vals:?}");
    }

    // 2. picture::Settings persistence & variant selection for both Crisp and Sharp canonical pairs.
    let dir = crate::testutil::TestDir::new("android-crt-phosphor-parity");
    let mut s_snes = picture::Settings::load(&dir, "snes", std::path::Path::new("SuperMetroid.sfc"), Default::default());
    s_snes.set_values(&[("sharpness", "crisp".into()), ("effect", "phosphor".into())]).unwrap();
    assert_eq!(s_snes.variant("snes"), (Sharpness::Crisp, Effect::CrtPhosphor, false));
    assert_eq!(pause_options::setting_value_of(option_table::LOOK, "snes", None, &s_snes.values()), "phosphor");
    s_snes.set_values(&[("sharpness", "sharp".into()), ("effect", "phosphor".into())]).unwrap();
    assert_eq!(s_snes.variant("snes"), (Sharpness::Sharp, Effect::CrtPhosphor, false));
    assert_eq!(pause_options::setting_value_of(option_table::LOOK, "snes", None, &s_snes.values()), "phosphor");

    // 3. Real GLES pixel-output parity at both 640x480 (2-px mask, Sharp) and 1024x768 (3-px mask, Crisp).
    let _lock = crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (320u32, 240u32);
    let px: Vec<u32> = (0..w * h).map(|i| {
        let (x, y) = (i % w, i / w);
        if x < 64 && y < 60 {
            0x000000
        } else if y < 120 {
            0x343434
        } else if x < 160 {
            0x808080
        } else {
            0xe0e0e0
        }
    }).collect();
    let img = Image { w, h, px: px.clone() };
    let cases = [
        ("640x480-sharp", 640i32, 480i32, Sharpness::Sharp),
        ("1024x768-crisp", 1024i32, 768i32, Sharpness::Crisp),
    ];
    let mut android_shots: Vec<(&str, i32, i32, Sharpness, Vec<u8>)> = Vec::new();
    {
        let Some((mut gfx, context, _fbo)) = compositor() else { return };
        for (label, vw, vh, sharpness) in cases {
            let view = (0, 0, vw, vh);
            let rect = Area::new(0, 0, vw, vh);
            gfx.variant = (sharpness, Effect::CrtPhosphor, false);
            let (rgba, _) = gfx.render_preview((vw, vh), view, (&img, rect), None, ((vw, vh), view), None).expect("android preview");
            android_shots.push((label, vw, vh, sharpness, rgba));
        }
        drop(gfx);
        drop(context);
    }
    let (gl, _headless) = crate::headless_gl::context().unwrap();
    let mut linux = crate::video::Renderer::new(gl).unwrap();
    let data: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    linux.set_frame_source("snes", &[]);
    linux.upload(&crate::libretro::Frame { width: w, height: h, pitch: (w * 4) as usize, format: crate::libretro::PIXEL_XRGB8888, data });
    for (label, vw, vh, sharpness, android_rgba) in android_shots {
        let vs = VideoSettings { scaling: Scaling::Fullscreen, sharpness, effect: Effect::CrtPhosphor, ..Default::default() };
        let linux_rgba = linux.render_offscreen(vw as u32, vh as u32, 4.0 / 3.0, &vs);
        let worst = android_rgba.chunks_exact(4).zip(linux_rgba.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        assert!(worst <= 2, "CRT Phosphor {label}: Android GLES pixels drifted from Linux pocket-core by {worst}");
    }
}

#[test]
fn cold_launch_case_covers_only_the_initial_blank_game_pictures() {
    use crate::libretro::{Frame, PIXEL_XRGB8888, PIXEL_RGB565, PIXEL_0RGB1555};
    use std::time::{Duration, Instant};
    let now = Instant::now();
    for (system, format, bytes) in [("snes", PIXEL_RGB565, 2), ("nds", PIXEL_XRGB8888, 4), ("gba", PIXEL_0RGB1555, 2)] {
        let pitch = 8 * bytes + 12;
        let mut frame = Frame { width: 8, height: 4, pitch, format, data: vec![255; 4 * pitch] };
        for row in frame.data.chunks_mut(pitch) {
            for p in row[..8 * bytes].chunks_mut(bytes) {
                p.fill(0);
                if format == PIXEL_XRGB8888 { p[3] = 255; }
                if format == PIXEL_0RGB1555 { p[1] = 128; }
            }
        }
        let mut start = video::Opening::default();
        assert!(start.waiting(now, None, false));
        assert!(start.waiting(now + Duration::from_secs(12), Some(&frame), false), "{system}: blank intro");
        let black = frame.clone();
        frame.data.fill(255);
        assert!(start.waiting(now + Duration::from_secs(12), Some(&frame), false), "{system}: white boot clear");
        frame.data[2 * pitch..].copy_from_slice(&black.data[2 * pitch..]);
        assert!(start.waiting(now + Duration::from_secs(12), Some(&frame), false), "{system}: two flat panels");
        frame = black;
        assert!(start.waiting(now + Duration::from_secs(12), Some(&frame), false), "{system}: black following white");
        let mut text = crate::text::Text::builtin();
        let mut pixels = Vec::new();
        for panel in [(720,720), (640,480), (960,720), (1024,768), (1280,720), (1920,1080), (2560,1600)] {
            assert!(start.paint(&mut pixels, &mut text, panel, "Intro"));
            assert!(pixels.iter().any(|&p| p & 0xffffff != 0), "{system} {panel:?}: the start view shows its title");
            assert!(!start.paint(&mut pixels, &mut text, panel, "Intro"), "reuse until resize");
        }
        frame.data[3 * pitch + 7 * bytes] = 1;
        assert!(!start.waiting(now + Duration::from_secs(13), Some(&frame), false), "first lit pixel");
        frame.data[3 * pitch + 7 * bytes] = 0;
        assert!(!start.waiting(now + Duration::from_secs(14), Some(&frame), false), "later fades belong to the game");
        assert!(!video::Opening::default().waiting(now, Some(&frame), true), "pause always wins");
        let mut stalled = video::Opening::default();
        assert!(stalled.waiting(now, None, false));
        assert!(!stalled.waiting(now + Duration::from_secs(21), None, false), "a missing picture cannot hold the cover forever");
    }
}

/// A cold start shows the game's own cover large and centred on black, its title and "Starting…" under it; a game
/// without a cover shows its title alone. Never the plain brown case, on any panel the player runs on.
#[test]
fn cold_start_view_shows_the_games_own_cover_or_its_title_on_black() {
    let dir = crate::testutil::TestDir::new("android-start-cover");
    // A cover with four coloured quarters, saved where the Handheld view keeps covers for its path of the game.
    let (cw, ch) = (300u32, 420u32);
    let quarter = |x: u32, y: u32| match (x * 2 / cw, y * 2 / ch) { (0, 0) => 0xd02020, (1, 0) => 0x2040d0, (0, _) => 0x20b040, _ => 0xe0c020 };
    let art = Image { w: cw, h: ch, px: (0..cw * ch).map(|i| quarter(i % cw, i / cw)).collect() };
    let (files, handheld) = (dir.join("files"), dir.join("files/handheld"));
    let shelf_game = std::path::PathBuf::from("/storage/emulated/0/ROMs/psx/Colin McRae Rally 2.0 (Europe).chd");
    video::png(&crate::covers::cover_path(&handheld, "psx", &shelf_game), &art).unwrap();
    let copy = files.join("direct-content/0123456789abcdef/Colin McRae Rally 2.0 (Europe).chd");
    let cover = video::launch_cover(&[(handheld.clone(), shelf_game.clone()), (files.clone(), copy.clone())], "psx", 1200).expect("the shelf's cover");
    assert_eq!(cover.px, art.px, "the cover the shelf shows, as it is");
    assert!(video::launch_cover(&[(files.clone(), copy.clone())], "psx", 1200).is_none(), "no cover: nothing made up");

    let brownish = |p: u32| {
        let (r, g, b) = ((p >> 16 & 0xff) as i32, (p >> 8 & 0xff) as i32, (p & 0xff) as i32);
        (r - 0x80).abs() < 48 && (g - 0x50).abs() < 48 && (b - 0x38).abs() < 48 && r - g >= 20 && r - b >= 40
    };
    let title = "Colin McRae Rally 2.0";
    let mut text = crate::text::Text::builtin();
    for panel in [(720u32, 720u32), (640, 480), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)] {
        let (w, h) = (panel.0 as i32, panel.1 as i32);
        let at = |px: &[u32], x: i32, y: i32| px[(y * w + x) as usize] & 0xffffff;
        // With the cover: its quarters at their places, large and centred, crisp at the panel's own pixels.
        let mut start = video::Opening::with_cover(Some(cover.clone()));
        let mut pixels = Vec::new();
        let (_, drawn) = crate::text::boxes::capture_drawn(|| assert!(start.paint(&mut pixels, &mut text, panel, title)));
        let lit = |p: u32| p == 0xd02020 || p == 0x2040d0 || p == 0x20b040 || p == 0xe0c020;
        let rows: Vec<i32> = (0..h).filter(|&y| (0..w).any(|x| lit(at(&pixels, x, y)))).collect();
        let cols: Vec<i32> = (0..w).filter(|&x| (0..h).any(|y| lit(at(&pixels, x, y)))).collect();
        let (top, bottom, left, right) = (rows[0], *rows.last().unwrap(), cols[0], *cols.last().unwrap());
        let (shown_w, shown_h) = (right - left + 1, bottom - top + 1);
        assert!(shown_h * 100 >= h * 44 && shown_h * 100 <= h * 58 || shown_w * 100 >= w * 66, "{panel:?}: cover {shown_w}x{shown_h}");
        assert!(shown_w * 100 <= w * 71, "{panel:?}: cover at most 70 % of the width");
        assert!(((left + right) - (w - 1)).abs() <= 2, "{panel:?}: centred across ({left}..{right})");
        assert!((shown_w * ch as i32 - shown_h * cw as i32).abs() <= ch as i32 * 2, "{panel:?}: the cover keeps its shape ({shown_w}x{shown_h})");
        let (qx, qy) = (left + shown_w / 4, top + shown_h / 4);
        assert_eq!(at(&pixels, qx, qy), 0xd02020, "{panel:?}: top left quarter");
        assert_eq!(at(&pixels, right - shown_w / 4, qy), 0x2040d0, "{panel:?}: top right quarter");
        assert_eq!(at(&pixels, qx, bottom - shown_h / 4), 0x20b040, "{panel:?}: bottom left quarter");
        assert_eq!(at(&pixels, right - shown_w / 4, bottom - shown_h / 4), 0xe0c020, "{panel:?}: bottom right quarter");
        assert_eq!((at(&pixels, 0, 0), at(&pixels, w - 1, h - 1)), (0, 0), "{panel:?}: black ground");
        let around = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| x < left || x > right || y < top || y > bottom);
        let brown = around.into_iter().find(|&(x, y)| brownish(at(&pixels, x, y)));
        assert!(brown.is_none(), "{panel:?}: no plain case around the cover {left}..{right} {top}..{bottom}: {brown:?} {:06x}", brown.map_or(0, |(x, y)| at(&pixels, x, y)));
        let n = crate::scaled_layout::native_divisor_for(crate::scaled_layout::Paint::Native, panel).unwrap_or(1) as i32;
        let inside = |(x0, y0, x1, y1): (i32, i32, i32, i32)| x0 >= 0 && y0 >= 0 && x1 <= w * n && y1 <= h * n;
        let title_box = drawn.iter().find(|(_, _, s)| title.starts_with(s.trim_end_matches('\u{2026}').trim()) && !s.is_empty()).unwrap_or_else(|| panic!("{panel:?}: title drawn, {drawn:?}"));
        let starting = drawn.iter().find(|(_, _, s)| s.starts_with("Starting")).unwrap_or_else(|| panic!("{panel:?}: Starting drawn, {drawn:?}"));
        for (rect, cut, s) in &drawn {
            assert!(!cut && inside(*rect), "{panel:?}: {s:?} inside the screen {rect:?}");
        }
        assert!(title_box.0 .1 > bottom * n && starting.0 .1 > title_box.0 .3, "{panel:?}: cover, title, Starting from the top");
        assert!(starting.0 .3 < h * n * 97 / 100, "{panel:?}: room under Starting");

        // Without a cover: the title alone on the black, centred, larger; no case.
        let mut bare = video::Opening::default();
        let (_, drawn) = crate::text::boxes::capture_drawn(|| assert!(bare.paint(&mut pixels, &mut text, panel, title)));
        assert!(!pixels.iter().any(|&p| brownish(p & 0xffffff)), "{panel:?}: no plain case without a cover");
        assert!(pixels.iter().filter(|&&p| p & 0xffffff != 0).count() > 200, "{panel:?}: the title is to be seen");
        assert!(drawn.iter().any(|(_, _, s)| s.starts_with("Starting")), "{panel:?}: Starting without a cover");
        let first = drawn.iter().find(|(_, _, s)| title.starts_with(s.as_str()) && !s.is_empty()).expect("title without a cover");
        assert!(((first.0 .0 + first.0 .2) - w * n).abs() <= 4 * n, "{panel:?}: title centred {:?}", first.0);
        for (rect, cut, s) in &drawn {
            assert!(!cut && inside(*rect), "{panel:?}: {s:?} inside the screen {rect:?}");
        }
        // A long name wraps into lines that stay on the screen.
        let long = "The Legend of the Extremely Long Title: Chapter Two of the Special Collectors Edition";
        let (_, drawn) = crate::text::boxes::capture_drawn(|| assert!(video::Opening::with_cover(Some(cover.clone())).paint(&mut pixels, &mut text, panel, long)));
        assert!(drawn.len() >= 2, "{panel:?}: {drawn:?}");
        for (rect, cut, s) in &drawn {
            assert!(!cut && inside(*rect), "{panel:?}: {s:?} inside the screen {rect:?}");
        }
        // No title at all still says what happens.
        let (_, drawn) = crate::text::boxes::capture_drawn(|| assert!(video::Opening::default().paint(&mut pixels, &mut text, panel, "")));
        assert!(drawn.iter().any(|(_, _, s)| s.starts_with("Starting")), "{panel:?}: an empty title still says Starting");
    }
}

/// Settings → Games → RomM → Box art from RomM first is the same on Android as on Linux: the RomM page is shown with
/// Android's profile too (`device::hides_in`), a paired page has the row on both, and its On reaches the box art run of
/// either (`romm::covers_first`, through the platform's own way to the server).
#[test]
fn romm_box_art_from_romm_first_is_not_dropped_on_android() {
    use crate::romm_page::{Action, RommPage, Row, Summary};
    for android in [false, true] {
        assert!(!crate::device::hides_in("romm", false, false, android), "the RomM page, android={android}");
    }
    let account = crate::romm::Account { server: "http://nas:8080".into(), user: "player".into(), saves: true, ..Default::default() };
    let mut page = RommPage::new(Some(account), None, Some(Summary { games: 3, systems: 1, ..Summary::default() }));
    page.sel = page.rows().iter().position(|r| *r == Row::ArtFirst).expect("the row on a paired page");
    let Action::SetShelf(prefs) = page.press(crate::pad::Button::East, crate::pad::Button::East, crate::pad::Button::South) else { panic!("A switches it") };
    let dir = crate::testutil::TestDir::new("romm-first-android");
    prefs.save(&dir).unwrap();
    assert!(crate::romm_shelf::Prefs::load(&dir).romm_first, "kept where the box art run of both platforms reads it");
}

/// Android GBA shader colour correction must match Linux (`VideoSettings::lcd_colours`): when the core already
/// corrects colours (`core_colour`), the shader's LCD colour pass steps back across every LCD-colour-capable look,
/// and stays off across Picture setting edits (`derive`) until the core option is switched back off.
#[test]
fn android_gba_core_colour_disables_double_shader_correction() {
    use crate::core_options::FileOption;
    use crate::video::{Effect, Sharpness};

    let dir = crate::testutil::TestDir::new("android-gba-core-colour");
    let mut s = picture::Settings::load(&dir, "gba", std::path::Path::new("Minish.gba"), Default::default());
    let core_on = [FileOption {
        key: "mgba_color_correction".into(),
        current: "GBA".into(),
        ..Default::default()
    }];
    let core_off = [FileOption {
        key: "mgba_color_correction".into(),
        current: "OFF".into(),
        ..Default::default()
    }];

    for (effect_val, expected_effect) in [
        ("grid", Effect::Grid),
        ("simpletex", Effect::SimpleTex),
        ("pixeltrans", Effect::PixelTransparency),
    ] {
        s.sync_core_colour(&core_off);
        s.set_values(&[
            ("sharpness", "crisp".into()),
            ("effect", effect_val.into()),
            ("lcd_colour", "on".into()),
        ]).unwrap();
        assert_eq!(
            s.variant("gba"),
            (Sharpness::Crisp, expected_effect, true),
            "{effect_val}: shader LCD colours apply when core colour correction is off"
        );
        assert_eq!(s.variant("gba").2, s.video.lcd_colours("gba"), "{effect_val}: Android matches Linux with core_colour=false");

        s.sync_core_colour(&core_on);
        assert_eq!(
            s.variant("gba"),
            (Sharpness::Crisp, expected_effect, false),
            "{effect_val}: core colour correction disables shader LCD colours to prevent double correction"
        );
        assert_eq!(s.variant("gba").2, s.video.lcd_colours("gba"), "{effect_val}: Android matches Linux with core_colour=true");

        // Changing another Picture option triggers `derive()`; core_colour must not be silently cleared.
        s.set_values(&[("scaling", "fullscreen".into())]).unwrap();
        assert_eq!(
            s.variant("gba"),
            (Sharpness::Crisp, expected_effect, false),
            "{effect_val}: derive() preserves active core_colour"
        );
    }

    // Turning the core option back off restores shader LCD colour correction immediately.
    s.sync_core_colour(&core_off);
    assert_eq!(s.variant("gba"), (Sharpness::Crisp, Effect::PixelTransparency, true));
}
