//! Exercise the Android core's real negotiation on the host, without creating a GPU context.
use crate::android_test_hw as hw;
use crate::libretro::{StartError, VulkanNote};
use crate::resume_gate::FirstContext;
use std::ffi::{c_char, c_void};
#[repr(C)]
struct Request {
    kind: u32, reset: Option<unsafe extern "C" fn()>,
    framebuffer: Option<unsafe extern "C" fn() -> usize>,
    proc_address: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
    depth: bool, stencil: bool, bottom_left: bool, major: u32, minor: u32,
    cache: bool, destroy: Option<unsafe extern "C" fn()>, debug: bool,
}
#[test]
fn saturn_can_request_gles31_and_desktop_contexts_are_refused() {
    let _turn = hw::test_turn();
    hw::set_gles_max_minor_override_for_test(Some(1));
    let mut r=Request {kind:5,reset:None,framebuffer:None,proc_address:None,depth:true,stencil:true,bottom_left:true,major:3,minor:1,cache:false,destroy:None,debug:false};
    unsafe {
        assert_eq!(hw::environment(14,(&mut r as *mut Request).cast()),Some(true),"YabaSanshiro needs GLES 3.1 before its first frame");
        assert!(r.framebuffer.is_some()&&r.proc_address.is_some());
        r.kind=3;assert_eq!(hw::environment(14,(&mut r as *mut Request).cast()),Some(false));
        r.kind=5;r.major=4;assert_eq!(hw::environment(14,(&mut r as *mut Request).cast()),Some(false));
        assert_eq!(hw::environment(14,std::ptr::null_mut()),Some(false));
    }
    hw::set_gles_max_minor_override_for_test(Some(0));
    let mut r31=Request {kind:5,reset:None,framebuffer:None,proc_address:None,depth:true,stencil:true,bottom_left:true,major:3,minor:1,cache:false,destroy:None,debug:false};
    assert_eq!(unsafe { hw::environment(14,(&mut r31 as *mut Request).cast()) }, Some(false), "GLES 3.1 must be refused on a 3.0-only EGL");
}

#[test]
fn azahar_and_dolphin_gles32_negotiation_fallback_and_shared_context() {
    let _turn = hw::test_turn();
    const ENV_SET_HW_RENDER: u32 = 14;
    const ENV_SET_HW_SHARED_CONTEXT: u32 = 44 | 0x10000;

    // 1. Bounds: explicit kind=4 3.2/3.1 requests (Azahar) must NOT silently downgrade below minor;
    //    generic kind=4 (0.0 or 3.0) upgrades 3.2 -> 3.1 -> 3.0. kind=5 stays strict.
    assert_eq!(hw::gles_minor_bounds(4, 3, 2), Some((2, 2)));
    assert_eq!(hw::gles_minor_bounds(4, 3, 1), Some((1, 1)));
    assert_eq!(hw::gles_minor_bounds(4, 3, 0), Some((2, 0)));
    assert_eq!(hw::gles_minor_bounds(4, 0, 0), Some((2, 0)));
    assert_eq!(hw::gles_minor_bounds(4, 3, 3), None);
    assert_eq!(hw::gles_minor_bounds(5, 3, 2), Some((2, 2)));
    assert_eq!(hw::gles_minor_bounds(5, 3, 1), Some((1, 1)));
    assert_eq!(hw::gles_minor_bounds(5, 3, 0), Some((0, 0)));
    assert_eq!(hw::gles_minor_bounds(5, 3, 3), None);
    assert_eq!(hw::gles_minor_bounds(2, 2, 0), Some((0, 0)));
    assert_eq!(hw::gles_minor_bounds(3, 3, 2), None);

    // 2. Fallback ladder: generic kind=4 walks 3.2 -> 3.1 -> 3.0; explicit 3.2 (Azahar/Dolphin) refuses downgrade.
    let mut tried = Vec::new();
    let res = hw::create_gles_with_fallback(2, 0, |m| {
        tried.push(m);
        (m == 2).then_some("es32")
    });
    assert_eq!(res, Some(("es32", 2)));
    assert_eq!(tried, [2]);

    tried.clear();
    let res = hw::create_gles_with_fallback(2, 0, |m| {
        tried.push(m);
        (m == 0).then_some("es30")
    });
    assert_eq!(res, Some(("es30", 0)));
    assert_eq!(tried, [2, 1, 0], "generic kind=4 must walk 3.2 -> 3.1 -> 3.0 on a GLES 3.0-only GPU");

    tried.clear();
    let res = hw::create_gles_with_fallback(2, 2, |m| {
        tried.push(m);
        (m == 0).then_some("es30")
    });
    assert_eq!(res, None, "explicit GLES 3.2 (Azahar/Dolphin) must never silently downgrade to 3.0");
    assert_eq!(tried, [2]);

    // 3. Azahar (kind=4, 3.2): refused when EGL lacks 3.2, accepted only when EGL provides 3.2.
    let make_req = |kind, major, minor| Request {
        kind, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: true, bottom_left: true, major, minor,
        cache: false, destroy: None, debug: false,
    };
    hw::reset();
    assert!(!hw::shared_context_requested());
    for max_minor in [0, 1] {
        hw::set_gles_max_minor_override_for_test(Some(max_minor));
        let mut azahar_cb = make_req(4, 3, 2);
        assert_eq!(
            unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut azahar_cb as *mut Request).cast()) },
            Some(false),
            "Azahar GLES 3.2 must be refused when EGL only reaches 3.{max_minor}"
        );
        assert!(azahar_cb.framebuffer.is_none());
    }
    hw::set_gles_max_minor_override_for_test(Some(2));
    let mut azahar_cb = make_req(4, 3, 2);
    unsafe {
        assert_eq!(hw::environment(ENV_SET_HW_RENDER, (&mut azahar_cb as *mut Request).cast()), Some(true));
        assert!(azahar_cb.framebuffer.is_some() && azahar_cb.proc_address.is_some());
        assert_eq!(hw::environment(ENV_SET_HW_SHARED_CONTEXT, std::ptr::null_mut()), Some(true));
    }
    assert!(hw::shared_context_requested(), "SET_HW_SHARED_CONTEXT must be accepted and recorded");

    // 4. Dolphin (kind=5, OPENGLES_VERSION): probes EGL before returning true so Dolphin's
    //    3.2 -> 3.1 -> 3.0 retry loop selects the exact highest GLES version EGL supports.
    for (egl_max, expected_accepted) in [(2u32, 2u32), (1, 1), (0, 0)] {
        hw::reset();
        hw::set_gles_max_minor_override_for_test(Some(egl_max));
        let mut accepted = None;
        let mut tried_minors = Vec::new();
        for minor in [2u32, 1, 0] {
            tried_minors.push(minor);
            let mut cb = make_req(5, 3, minor);
            if unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut cb as *mut Request).cast()) } == Some(true) {
                assert!(cb.framebuffer.is_some() && cb.proc_address.is_some());
                accepted = Some(minor);
                break;
            }
            assert!(cb.framebuffer.is_none(), "refused 3.{minor} must not populate callbacks");
        }
        assert_eq!(accepted, Some(expected_accepted), "Dolphin retry on GLES 3.{egl_max} GPU");
        let want_tries: Vec<u32> = (expected_accepted..=2).rev().collect();
        assert_eq!(tried_minors, want_tries);
    }

    // Without an active EGL context (and no test override), GLES 3.2 must never be promised blindly.
    hw::reset();
    hw::set_gles_max_minor_override_for_test(None);
    let mut dolphin_no_egl = make_req(5, 3, 2);
    assert_eq!(unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut dolphin_no_egl as *mut Request).cast()) }, Some(false));
    let mut azahar_no_egl = make_req(4, 3, 2);
    assert_eq!(unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut azahar_no_egl as *mut Request).cast()) }, Some(false));

    // If real headless EGL is available, probing and creating Azahar's context enforces actual 3.2 (never silent 3.0).
    if let Ok((_gl, _headless)) = crate::headless_gl::context() {
        hw::reset();
        let mut cb = make_req(4, 3, 2);
        if unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut cb as *mut Request).cast()) } == Some(true) {
            let core = hw::HwContext::create(16, 16, FirstContext::for_test()).unwrap().unwrap();
            assert_eq!(core.gles_minor(), Some(2), "accepted Azahar 3.2 must create a 3.2 context");
            assert_eq!(core.renderer_label(), "GLES 3.2 (isolated EGL context)");
            drop(core);
        }
    }

    hw::reset();
    assert!(!hw::shared_context_requested(), "reset() must clear shared context flag");
}

#[test]
fn a_new_gles_scene_stays_visible_when_the_core_leaves_no_read_buffer() {
    use glow::HasContext;
    let _turn = hw::test_turn();
    let (gl, headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES readback skipped: {error}; POCKET_REQUIRE_GL=1 requires it"); return; }
    };
    eprintln!("Android readback through {}", headless.renderer);
    hw::reset();
    let mut r=Request {kind:4,reset:None,framebuffer:None,proc_address:None,depth:false,stencil:false,bottom_left:false,major:3,minor:0,cache:false,destroy:None,debug:false};
    unsafe { assert_eq!(hw::environment(14,(&mut r as *mut Request).cast()),Some(true)); }
    let core = hw::HwContext::create(8, 8, FirstContext::for_test()).unwrap().unwrap();
    core.core_current();
    unsafe {
        let fbo = std::num::NonZeroU32::new(r.framebuffer.unwrap()() as u32).map(glow::NativeFramebuffer);
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.25, 0.5, 0.75, 1.0);
        // A core's scene passes may leave arbitrary GL state behind. Both the
        // shared path and the fallback still read the visible colour attachment.
        for shared in [true, false] {
            if !shared { core.use_cpu_capture(); }
            assert_eq!(core.shared(), shared);
            for selected in [glow::COLOR_ATTACHMENT0, glow::NONE, glow::COLOR_ATTACHMENT1] {
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.read_buffer(selected);
                assert_eq!(gl.get_error(), glow::NO_ERROR);
                assert!(hw::video_refresh(usize::MAX as *const c_void, 8, 8));
                let picture = core.capture(core.picture().unwrap());
                assert_eq!(gl.get_error(), glow::NO_ERROR, "the frame remains readable after a scene pass");
                assert!(picture.to_rgb().chunks_exact(3).all(|p| p[0].abs_diff(64) <= 1 && p[1].abs_diff(128) <= 1 && p[2].abs_diff(191) <= 1));
                assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), selected as i32, "the core keeps its own read-buffer state");
            }
        }
    }
    // Shared mode uses zero-copy ping-pong with dedicated per-slot read FBOs (0 overrides on `self.fbo`);
    // CPU capture mode reads directly from `self.fbo` and overrides NONE + COLOR_ATTACHMENT1 (2 overrides).
    assert_eq!(hw::read_buffer_overrides(), 2, "zero overrides in shared zero-copy mode, two in CPU capture mode");
    drop(core);
    hw::reset();
}

#[test]
fn gles_ping_pong_alternates_textures_and_isolates_tentative_core_draws() {
    use glow::HasContext;
    let _turn = hw::test_turn();
    let (gl, _headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES ping-pong test skipped: {error}; POCKET_REQUIRE_GL=1 requires it"); return; }
    };
    hw::reset();
    let mut r = Request {
        kind: 4, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: true, bottom_left: false, major: 3, minor: 0,
        cache: false, destroy: None, debug: false,
    };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let fbo_cb = r.framebuffer.expect("framebuffer callback");
    let core = hw::HwContext::create(16, 16, FirstContext::for_test()).unwrap().unwrap();
    assert!(core.shared(), "headless GLES 3 must enable shared zero-copy ping-pong");
    let fbo_id = unsafe { fbo_cb() };
    let fbo = std::num::NonZeroU32::new(fbo_id as u32).map(glow::NativeFramebuffer);

    // Frame 1: red
    core.core_current();
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(1.0, 0.0, 0.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
    }
    assert!(hw::video_refresh(usize::MAX as *const c_void, 16, 16));
    let pic1 = core.picture().expect("frame 1");
    core.frontend_current();
    core.after_sampling();

    // Frame 2: green into the swapped attachment (same FBO handle, different texture)
    core.core_current();
    assert_eq!(unsafe { fbo_cb() }, fbo_id, "FBO handle stays constant across ping-pong swaps");
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.0, 1.0, 0.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
    }
    assert!(hw::video_refresh(usize::MAX as *const c_void, 16, 16));
    let pic2 = core.picture().expect("frame 2");
    assert_ne!(pic1.texture, pic2.texture, "consecutive frames must publish distinct ping-pong textures");
    core.frontend_current();
    core.after_sampling();

    // Core draws tentatively (blue) into the next slot and submits a duplicate (NULL) instead of a new frame:
    // pic2 must remain completely intact (green) with zero corruption.
    core.core_current();
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.0, 0.0, 1.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    assert!(!hw::video_refresh(std::ptr::null(), 16, 16));
    let captured = core.capture(pic2);
    let rgb = captured.to_rgb();
    assert!(
        rgb.chunks_exact(3).all(|p| p[0] <= 1 && p[1] >= 254 && p[2] <= 1),
        "published ping-pong texture must stay intact when core renders tentatively into the spare slot"
    );

    // Frame 3: publishing blue returns slot 0's texture again.
    assert!(hw::video_refresh(usize::MAX as *const c_void, 16, 16));
    let pic3 = core.picture().expect("frame 3");
    assert_eq!(pic3.texture, pic1.texture, "ping-pong cycles back to the first slot texture");
    let captured3 = core.capture(pic3);
    let rgb3 = captured3.to_rgb();
    assert!(rgb3.chunks_exact(3).all(|p| p[0] <= 1 && p[1] <= 1 && p[2] >= 254));
    drop(core);
    hw::reset();
}

#[test]
fn a_recreated_activity_context_is_never_used_to_activate_the_old_core() {
    let _turn = hw::test_turn();
    let context = || match crate::headless_gl::context() {
        Ok(context) => Some(context),
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(_) => None,
    };
    let Some((_gl, original)) = context() else { return };
    let core = hw::HwContext::for_test(8, 8, true);
    assert!(core.try_core_current());
    core.frontend_current();
    let Some((_gl, replacement)) = context() else { return };
    assert!(!core.try_core_current(), "the new Activity cannot re-enter the old share group");
    assert!(!core.activate_for_cleanup(), "GL cleanup cannot run with the replacement context current");
    drop(core); // No stale-window panic and no GL commands into the replacement context.
    drop(replacement);
    drop(original);
}

#[test]
fn android_hw_context_teardown_runs_callback_once_before_object_release() {
    use glow::HasContext;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DESTROYS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn on_destroy() {
        DESTROYS.fetch_add(1, Ordering::SeqCst);
    }

    let _turn = hw::test_turn();
    let (gl, _headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(_) => return,
    };

    // Explicit `destroy_callback` (CoreSession::drop order) followed by `Drop` (GL object delete):
    // callback runs once with no GL error, and `Drop` does not invoke it again.
    DESTROYS.store(0, Ordering::SeqCst);
    hw::reset();
    let mut r = Request {
        kind: 4, reset: None, framebuffer: None, proc_address: None,
        depth: false, stencil: false, bottom_left: false, major: 3, minor: 0,
        cache: false, destroy: Some(on_destroy), debug: false,
    };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let mut core = hw::HwContext::create(8, 8, FirstContext::for_test()).unwrap().unwrap();
    core.destroy_callback();
    assert_eq!(DESTROYS.load(Ordering::SeqCst), 1, "context_destroy runs once on destroy_callback");
    assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);
    core.destroy_callback();
    assert_eq!(DESTROYS.load(Ordering::SeqCst), 1, "a second destroy_callback is a no-op");
    drop(core);
    assert_eq!(DESTROYS.load(Ordering::SeqCst), 1, "Drop does not re-run context_destroy after destroy_callback");
    assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);

    // Direct `Drop` without prior `destroy_callback`: runs `context_destroy` once before GL deletes.
    DESTROYS.store(0, Ordering::SeqCst);
    let core = hw::HwContext::create(8, 8, FirstContext::for_test()).unwrap().unwrap();
    drop(core);
    assert_eq!(DESTROYS.load(Ordering::SeqCst), 1, "Drop runs context_destroy once when destroy_callback was not called");
    assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);
    hw::reset();
}

#[test]
fn android_hw_fbo_resizes_for_3x_resolution_preserving_core_bindings_and_pixels() {
    use glow::HasContext;
    let _turn = hw::test_turn();
    let (gl, headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES resize test skipped: {error}; POCKET_REQUIRE_GL=1 requires it"); return; }
    };
    eprintln!("Android FBO resize through {}", headless.renderer);

    hw::reset();
    let mut r = Request {
        kind: 4, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: true, bottom_left: false, major: 3, minor: 0,
        cache: false, destroy: None, debug: false,
    };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let fbo_cb = r.framebuffer.expect("framebuffer callback");

    // Start at 2x (1280x960) and grow to 3x Dreamcast (1920x1440).
    let core = hw::HwContext::create(1280, 960, FirstContext::for_test()).unwrap().unwrap();
    let initial_fbo_id = unsafe { fbo_cb() };
    assert_ne!(initial_fbo_id, 0);
    assert_eq!(core.size(), (1280, 960));

    // Render an initial 1280x960 frame and keep its Picture across the resize.
    core.core_current();
    let fbo = std::num::NonZeroU32::new(initial_fbo_id as u32).map(glow::NativeFramebuffer);
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.0, 0.75, 0.25, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    assert!(hw::video_refresh(usize::MAX as *const c_void, 1280, 960));
    let before = core.picture().expect("initial 2x picture");
    assert_eq!(before.size, (1280, 960));
    assert_eq!(before.texture_size, (1280, 960));
    let before_mip = core.picture_for_mipmaps(before).expect("initial mipmap crop");
    assert_eq!(before_mip.size, (1280, 960));

    // Bind arbitrary core GL state (custom texture, renderbuffer, separate draw/read FBOs, PBO)
    // to verify resize restores every binding and never trips on a bound PIXEL_UNPACK_BUFFER.
    let (custom_tex, custom_rb, custom_draw_fbo, custom_read_fbo, custom_pbo) = unsafe {
        let tex = gl.create_texture().unwrap();
        let rb = gl.create_renderbuffer().unwrap();
        let draw_fbo = gl.create_framebuffer().unwrap();
        let read_fbo = gl.create_framebuffer().unwrap();
        let pbo = gl.create_buffer().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw_fbo));
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read_fbo));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(pbo));
        gl.buffer_data_size(glow::PIXEL_UNPACK_BUFFER, 16, glow::STATIC_DRAW);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
        (tex, rb, draw_fbo, read_fbo, pbo)
    };

    // Simulate SET_SYSTEM_AV_INFO growing to 3x (1920x1440) before the next frame renders.
    core.resize(1920, 1440).expect("resize to 1920x1440");
    assert_eq!(core.size(), (1920, 1440));
    assert_eq!(unsafe { fbo_cb() }, initial_fbo_id, "FBO handle stays identical across resize");

    unsafe {
        assert_eq!(gl.get_error(), glow::NO_ERROR);
        assert_eq!(gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) as u32, custom_tex.0.get(), "TEXTURE_BINDING_2D preserved");
        assert_eq!(gl.get_parameter_i32(glow::RENDERBUFFER_BINDING) as u32, custom_rb.0.get(), "RENDERBUFFER_BINDING preserved");
        assert_eq!(gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32, custom_draw_fbo.0.get(), "DRAW_FRAMEBUFFER_BINDING preserved");
        assert_eq!(gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) as u32, custom_read_fbo.0.get(), "READ_FRAMEBUFFER_BINDING preserved");
        assert_eq!(gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING) as u32, custom_pbo.0.get(), "PIXEL_UNPACK_BUFFER_BINDING preserved");
    }

    // Previously delivered held Picture stays readable until the next frame replaces it.
    let held_before = core.capture(before);
    assert_eq!((held_before.width, held_before.height), (1280, 960));
    let held_rgb = held_before.to_rgb();
    assert!(held_rgb[0] <= 1 && held_rgb[1].abs_diff(191) <= 1 && held_rgb[2].abs_diff(64) <= 1);

    // Core renders a 1920x1440 frame into the same FBO with a distinct corner pattern past 1280x960.
    let draw_3x_frame = |corner: [f32; 3]| unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.disable(glow::SCISSOR_TEST);
        gl.clear_color(0.0, 0.0, 0.5, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(1500, 1100, 420, 340);
        gl.clear_color(corner[0], corner[1], corner[2], 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    };
    let pixel_at = |rgb: &[u8], w: usize, x: usize, y: usize| -> [u8; 3] {
        let i = (y * w + x) * 3;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    };

    // Exercise both shared GPU copy path and CPU capture fallback at 1920x1440.
    for (shared, corner, expected) in [
        (true, [1.0, 0.5, 0.25], [255u8, 128u8, 64u8]),
        (false, [0.25, 1.0, 0.5], [64u8, 255u8, 128u8]),
    ] {
        if !shared {
            core.use_cpu_capture();
        }
        draw_3x_frame(corner);
        // Leave custom PBO/texture/FBO bindings active to verify picture() handles them cleanly too.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(custom_tex));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(custom_draw_fbo));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(custom_read_fbo));
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(custom_pbo));
        }
        assert!(hw::video_refresh(usize::MAX as *const c_void, 1920, 1440));
        let pic = core.picture().expect("3x 1920x1440 picture must be delivered");
        assert_eq!(pic.size, (1920, 1440));
        assert_eq!(pic.texture_size, (1920, 1440));
        if shared {
            let mip = core.picture_for_mipmaps(pic).expect("3x mipmap crop");
            assert_eq!(mip.size, (1920, 1440));
            assert_eq!(mip.texture_size, (1920, 1440));
        }
        unsafe {
            assert_eq!(gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) as u32, custom_tex.0.get());
            assert_eq!(gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32, custom_draw_fbo.0.get());
            assert_eq!(gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) as u32, custom_read_fbo.0.get());
            assert_eq!(gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING) as u32, custom_pbo.0.get());
            assert_eq!(gl.get_error(), glow::NO_ERROR);
        }
        let frame = core.capture(pic);
        assert_eq!((frame.width, frame.height), (1920, 1440));
        let rgb = frame.to_rgb();
        let bg = pixel_at(&rgb, 1920, 16, 16);
        let far = pixel_at(&rgb, 1920, 1700, 1250);
        assert!(bg[0] <= 1 && bg[1] <= 1 && bg[2].abs_diff(128) <= 1, "shared={shared}: background pixel {bg:?}");
        assert!(
            far[0].abs_diff(expected[0]) <= 1 && far[1].abs_diff(expected[1]) <= 1 && far[2].abs_diff(expected[2]) <= 1,
            "shared={shared}: corner pixel past 1280x960 got {far:?}, expected {expected:?}"
        );
    }

    // Oversize requests past 4096 are cleanly rejected without modifying FBO size or leaking errors.
    assert!(core.resize(4097, 1440).is_err());
    assert!(core.resize(1920, 5000).is_err());
    assert_eq!(core.size(), (1920, 1440));
    assert!(hw::video_refresh(usize::MAX as *const c_void, 5000, 5000));
    assert!(core.picture().is_none());
    assert_eq!(core.size(), (1920, 1440));
    assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);

    unsafe {
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_buffer(custom_pbo);
        gl.delete_framebuffer(custom_draw_fbo);
        gl.delete_framebuffer(custom_read_fbo);
        gl.delete_renderbuffer(custom_rb);
        gl.delete_texture(custom_tex);
    }
    drop(core);
    hw::reset();
}

#[test]
fn android_hw_picture_auto_grows_fbo_when_core_raises_resolution_without_av_info() {
    use glow::HasContext;
    let _turn = hw::test_turn();
    let (gl, _headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(_) => return,
    };

    hw::reset();
    let mut r = Request {
        kind: 4, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: false, bottom_left: false, major: 3, minor: 0,
        cache: false, destroy: None, debug: false,
    };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let fbo_id = r.framebuffer.expect("framebuffer callback");

    let core = hw::HwContext::create(640, 480, FirstContext::for_test()).unwrap().unwrap();
    let handle = unsafe { fbo_id() };
    assert_eq!(core.size(), (640, 480));

    // Core suddenly delivers 1920x1440 without prior SET_SYSTEM_AV_INFO:
    // the oversized transition frame grows the FBO for subsequent frames instead of freezing forever.
    assert!(hw::video_refresh(usize::MAX as *const c_void, 1920, 1440));
    assert!(core.picture().is_none(), "transition frame rendered into old FBO is skipped");
    assert_eq!(core.size(), (1920, 1440), "FBO grew automatically to match incoming frame");
    assert_eq!(unsafe { fbo_id() }, handle, "FBO handle remains unchanged");

    // Next frame renders into the resized FBO and is delivered with full 1920x1440 pixels.
    core.core_current();
    unsafe {
        let fbo = std::num::NonZeroU32::new(handle as u32).map(glow::NativeFramebuffer);
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.0, 0.0, 0.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(1600, 1200, 200, 200);
        gl.clear_color(0.5, 0.25, 1.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    assert!(hw::video_refresh(usize::MAX as *const c_void, 1920, 1440));
    let pic = core.picture().expect("next 1920x1440 frame arrives after auto-resize");
    assert_eq!(pic.size, (1920, 1440));
    assert_eq!(pic.texture_size, (1920, 1440));
    let frame = core.capture(pic);
    let rgb = frame.to_rgb();
    let idx = (1300 * 1920 + 1700) * 3;
    assert!(
        rgb[idx].abs_diff(128) <= 1 && rgb[idx + 1].abs_diff(64) <= 1 && rgb[idx + 2] >= 254,
        "pixel at (1700, 1300) got {:?}",
        &rgb[idx..idx + 3]
    );
    drop(core);
    hw::reset();
}

#[test]
fn android_hw_resize_marks_context_broken_when_rollback_fails() {
    use glow::HasContext;
    let _turn = hw::test_turn();
    let (gl, _headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES rollback test skipped: {error}; POCKET_REQUIRE_GL=1 requires it"); return; }
    };

    hw::reset();
    let mut r = Request {
        kind: 4, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: true, bottom_left: false, major: 3, minor: 0,
        cache: false, destroy: None, debug: false,
    };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let fbo_cb = r.framebuffer.expect("framebuffer callback");

    let core = hw::HwContext::create(640, 480, FirstContext::for_test()).unwrap().unwrap();
    let initial_fbo_id = unsafe { fbo_cb() };
    assert_ne!(initial_fbo_id, 0);
    assert!(!core.is_broken());
    assert!(core.fbo().is_some());
    assert_eq!(core.size(), (640, 480));

    // 1. Target allocation fails, rollback to 640x480 succeeds: FBO stays usable at previous size.
    let mut attempts = Vec::new();
    let res = core.resize_with_allocator(1280, 960, |size| {
        attempts.push(size);
        if size == (1280, 960) {
            // Exercise real GL error rejection in allocate_storage by exceeding driver max dimension by 1.
            let max_tex = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }.max(4096) as u32;
            let max_rb = unsafe { gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE) }.max(4096) as u32;
            let too_wide = max_tex.max(max_rb) + 1;
            let oversized = unsafe { core.allocate_storage_for_test((too_wide, 64)) };
            assert!(oversized.is_err(), "oversized GL attachment allocation ({too_wide}x64) must fail");
            oversized
        } else {
            unsafe { core.allocate_storage_for_test(size) }
        }
    });
    assert!(res.is_err(), "failed growth must return an error");
    assert_eq!(attempts, vec![(1280, 960), (640, 480)], "rollback restores previous size");
    assert!(!core.is_broken(), "successful rollback keeps context valid");
    assert_eq!(core.size(), (640, 480));
    assert!(core.fbo().is_some());
    assert_eq!(unsafe { fbo_cb() }, initial_fbo_id);

    // A frame at the restored 640x480 size still renders and captures cleanly.
    core.core_current();
    let fbo = std::num::NonZeroU32::new(initial_fbo_id as u32).map(glow::NativeFramebuffer);
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.clear_color(0.5, 0.25, 0.75, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    assert!(hw::video_refresh(usize::MAX as *const c_void, 640, 480));
    let recovered = core.picture().expect("restored FBO still delivers frames");
    let frame = core.capture(recovered);
    let rgb = frame.to_rgb();
    assert!(rgb[0].abs_diff(128) <= 1 && rgb[1].abs_diff(64) <= 1 && rgb[2].abs_diff(191) <= 1);

    // 2. Target allocation fails AND rollback also fails (incomplete FBO):
    //    context MUST be marked broken, size cleared to (0, 0), fbo() None, libretro callback 0,
    //    and subsequent picture() / resize() calls must refuse to use the incomplete FBO.
    let mut failed_attempts = Vec::new();
    let err = core
        .resize_with_allocator(1920, 1440, |size| {
            failed_attempts.push(size);
            // Leave the real FBO incomplete by detaching both colour and depth-stencil attachments
            // (a depth-only FBO is still complete in GLES 3.0), simulating failed attachment recovery.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, None);
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                assert_ne!(status, glow::FRAMEBUFFER_COMPLETE);
            }
            Err(format!("Incomplete resized core framebuffer for {}x{}", size.0, size.1))
        })
        .expect_err("failed resize + failed rollback must return Err");
    assert!(err.contains("rollback"), "error must report failed rollback: {err}");
    assert_eq!(failed_attempts, vec![(1920, 1440), (640, 480)]);
    assert!(core.is_broken(), "failed rollback must mark HwContext broken");
    assert_eq!(core.size(), (0, 0), "broken HwContext must clear size to (0, 0)");
    assert!(core.fbo().is_none(), "broken HwContext must not expose an incomplete FBO");
    assert_eq!(unsafe { fbo_cb() }, 0, "libretro framebuffer callback must not return incomplete FBO");

    assert!(hw::video_refresh(usize::MAX as *const c_void, 640, 480));
    assert!(core.picture().is_none(), "broken HwContext must not deliver pictures from incomplete FBO");
    assert!(core.resize(640, 480).is_err(), "subsequent resize on broken HwContext must stay rejected");
    assert!(core.is_broken());
    assert_eq!(core.size(), (0, 0));
    assert!(core.fbo().is_none());

    drop(core);
    assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);
    hw::reset();
}

use crate::android_test_hw as hw_render;
#[path = "../android/player/src/core_session.rs"]
mod core_session;
#[path = "../android/player/src/player_live.rs"]
mod player_live;
/// The liveness flags are process-wide: their tests take turns.
static LIVE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn player_live_flag_generation_ignores_late_drop_of_previous_session() {
    let _guard = LIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    assert!(!player_live::is_alive(), "no player active before claim");
    assert_eq!(player_live::current_generation(), 0);

    let first = player_live::LiveFlag::claim();
    let gen1 = first.generation();
    assert!(gen1 > 0, "generation must be non-zero");
    assert!(player_live::is_alive());
    assert_eq!(player_live::current_generation(), gen1);

    // Simulate a replacement session claiming a newer generation before the old one finishes dropping.
    let second = player_live::LiveFlag::claim();
    let gen2 = second.generation();
    assert!(gen2 > gen1, "generations must strictly increase");
    assert!(player_live::is_alive());
    assert_eq!(player_live::current_generation(), gen2);

    // Late drop of the older session MUST NOT clear the newer session's active generation.
    drop(first);
    assert!(player_live::is_alive(), "late drop of old session must not clear PLAYER_ALIVE for new session");
    assert_eq!(player_live::current_generation(), gen2);

    // Dropping the active session clears PLAYER_ALIVE back to 0.
    drop(second);
    assert!(!player_live::is_alive(), "dropping active generation clears PLAYER_ALIVE");
    assert_eq!(player_live::current_generation(), 0);
}

#[test]
fn a_retiring_player_stays_alive_until_its_saves_are_settled_and_noted() {
    let _guard = LIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    // A session: its LiveFlag (and the save lock before it) goes when the player is dropped.
    struct Session(#[allow(dead_code)] player_live::LiveFlag);
    let session = Session(player_live::LiveFlag::claim());
    assert!(player_live::is_alive());
    let mut seen_while_noting = None;
    let mut order = Vec::new();
    player_live::retire(session, |_| order.push(player_live::is_alive()), || {
        // The settle and the launcher's copy-back note run after the lock went; the shelf must not hear "ended" yet.
        seen_while_noting = Some(player_live::is_alive());
    });
    assert_eq!(order, [true], "what it holds is put on the card first");
    assert_eq!(seen_while_noting, Some(true), "the player counted as gone before its saves were noted");
    assert!(!player_live::is_alive(), "alive once the teardown finished");
}

#[test]
fn vulkan_preferred_hw_render_and_gles_fallback_follow_availability_and_core() {
    let _turn = hw::test_turn();
    const ENV_SET_HW_RENDER: u32 = 14;
    const ENV_GET_PREFERRED_HW_RENDER: u32 = 56;
    const ENV_GET_HW_RENDER_INTERFACE: u32 = 0x10029;
    const ENV_SET_NEGOTIATION: u32 = 0x1002b;
    const ENV_GET_NEGOTIATION_SUPPORT: u32 = 0x10049;

    // 1. Vulkan available: Vulkan-capable cores get RETRO_HW_CONTEXT_VULKAN (6), GLES-only cores keep GLES 3 (4).
    hw::vulkan::set_availability_override_for_test(Some(true));
    for core in ["ppsspp", "swanstation", "dolphin", "azahar", "parallel_n64", "beetle_psx_hw"] {
        hw::reset();
        hw::core_loading(core);
        let mut pref = 0u32;
        assert_eq!(unsafe { hw::environment(ENV_GET_PREFERRED_HW_RENDER, (&mut pref as *mut u32).cast()) }, Some(true));
        assert_eq!(pref, hw::vulkan::CONTEXT_VULKAN, "{core}: should prefer Vulkan when available");
    }
    for core in ["flycast", "mupen64plus_next", "yabasanshiro", ""] {
        hw::reset();
        hw::core_loading(core);
        let mut pref = 0u32;
        assert_eq!(unsafe { hw::environment(ENV_GET_PREFERRED_HW_RENDER, (&mut pref as *mut u32).cast()) }, Some(true));
        assert_eq!(pref, 4, "{core}: GLES-only build must receive GLES 3 as preferred");
    }

    // SET_HW_RENDER accepts Vulkan (6) even for cores not in the preferred list (e.g. a future Vulkan-enabled Flycast).
    hw::reset();
    let mut r = Request {
        kind: hw::vulkan::CONTEXT_VULKAN, reset: None, framebuffer: None, proc_address: None,
        depth: false, stencil: false, bottom_left: false, major: 1, minor: 1,
        cache: true, destroy: None, debug: false,
    };
    assert_eq!(unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut r as *mut Request).cast()) }, Some(true));
    assert!(r.framebuffer.is_none() && r.proc_address.is_none(), "Vulkan leaves GL-only callbacks unset");

    // Negotiation support query returns v2 for Vulkan (0), 0 for other APIs.
    let mut sup = hw::vulkan::NegotiationHeader { interface_type: hw::vulkan::CONTEXT_NEGOTIATION_INTERFACE_VULKAN, interface_version: 0 };
    assert_eq!(unsafe { hw::environment(ENV_GET_NEGOTIATION_SUPPORT, (&mut sup as *mut hw::vulkan::NegotiationHeader).cast()) }, Some(true));
    assert_eq!(sup.interface_version, hw::vulkan::CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION);
    let mut d3d = hw::vulkan::NegotiationHeader { interface_type: 1, interface_version: 99 };
    assert_eq!(unsafe { hw::environment(ENV_GET_NEGOTIATION_SUPPORT, (&mut d3d as *mut hw::vulkan::NegotiationHeader).cast()) }, Some(true));
    assert_eq!(d3d.interface_version, 0, "unknown negotiation API must report version 0");

    // v1 negotiation (5 fields only) and v2 negotiation (7 fields) are both accepted; invalid ones refused.
    let v1 = hw::vulkan::NegotiationV1 {
        interface_type: hw::vulkan::CONTEXT_NEGOTIATION_INTERFACE_VULKAN,
        interface_version: 1,
        get_application_info: None,
        create_device: None,
        destroy_device: None,
    };
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, &v1 as *const _ as *mut _) }, Some(true));
    let v2 = hw::vulkan::NegotiationV2 {
        v1: hw::vulkan::NegotiationV1 { interface_version: 2, ..v1 },
        create_instance: None,
        create_device2: None,
    };
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, &v2 as *const _ as *mut _) }, Some(true));
    let bad_ver = hw::vulkan::NegotiationV1 { interface_version: 0, ..v1 };
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, &bad_ver as *const _ as *mut _) }, Some(false));
    let bad_type = hw::vulkan::NegotiationV1 { interface_type: 1, ..v1 };
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, &bad_type as *const _ as *mut _) }, Some(false));
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, std::ptr::null_mut()) }, Some(false));

    // GET_HW_RENDER_INTERFACE returns false until a live Vulkan context is created.
    let mut iface: *const hw::vulkan::RetroHwRenderInterfaceVulkan = std::ptr::null();
    assert_eq!(unsafe { hw::environment(ENV_GET_HW_RENDER_INTERFACE, (&mut iface as *mut *const hw::vulkan::RetroHwRenderInterfaceVulkan).cast()) }, Some(false));
    assert!(iface.is_null());
    assert_eq!(hw::vulkan::HW_RENDER_INTERFACE_VULKAN_VERSION, 5);

    // 2. Vulkan unavailable (device without libvulkan.so): clean fallback to GLES 3 everywhere.
    hw::vulkan::set_availability_override_for_test(Some(false));
    hw::reset();
    hw::core_loading("ppsspp");
    let mut pref = 0u32;
    assert_eq!(unsafe { hw::environment(ENV_GET_PREFERRED_HW_RENDER, (&mut pref as *mut u32).cast()) }, Some(true));
    assert_eq!(pref, 4, "must fall back to GLES 3 when libvulkan.so is unavailable");
    assert_eq!(unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut r as *mut Request).cast()) }, Some(false), "Vulkan request refused without Vulkan");
    assert_eq!(unsafe { hw::environment(ENV_SET_NEGOTIATION, &v2 as *const _ as *mut _) }, Some(false));
    let mut sup_off = hw::vulkan::NegotiationHeader { interface_type: hw::vulkan::CONTEXT_NEGOTIATION_INTERFACE_VULKAN, interface_version: 9 };
    assert_eq!(unsafe { hw::environment(ENV_GET_NEGOTIATION_SUPPORT, (&mut sup_off as *mut hw::vulkan::NegotiationHeader).cast()) }, Some(true));
    assert_eq!(sup_off.interface_version, 0, "negotiation support reports 0 without Vulkan");
    // Core retries GLES 3 after Vulkan refusal and succeeds.
    r.kind = 4;
    assert_eq!(unsafe { hw::environment(ENV_SET_HW_RENDER, (&mut r as *mut Request).cast()) }, Some(true));
    assert!(r.framebuffer.is_some() && r.proc_address.is_some());
}

#[test]
fn vulkan_context_lifecycle_runs_reset_wait_destroy_and_destroy_device_in_order() {
    use std::sync::Mutex;
    static LOG: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    unsafe extern "C" fn on_reset() { LOG.lock().unwrap().push("context_reset"); }
    unsafe extern "C" fn on_destroy() { LOG.lock().unwrap().push("context_destroy"); }
    unsafe extern "C" fn on_destroy_device() { LOG.lock().unwrap().push("destroy_device"); }
    let take = || std::mem::take(&mut *LOG.lock().unwrap());

    let _turn = hw::test_turn();
    take();

    // Core-negotiated Vulkan device: reset -> wait -> context_destroy -> wait -> destroy_device, once only.
    let mut guard = hw::vulkan::LifecycleGuard::start(FirstContext::for_test(), Some(on_reset), Some(on_destroy), Some(on_destroy_device), true).unwrap();
    assert_eq!(take(), ["context_reset"]);
    guard.destroy_callback(|| LOG.lock().unwrap().push("vkDeviceWaitIdle"));
    assert_eq!(take(), ["vkDeviceWaitIdle", "context_destroy", "vkDeviceWaitIdle", "destroy_device"]);
    guard.destroy_callback(|| LOG.lock().unwrap().push("vkDeviceWaitIdle"));
    assert!(take().is_empty(), "second destroy_callback must be a no-op");

    // Frontend-created instance and device (the core made neither): destroy_device is not called.
    let mut guard = hw::vulkan::LifecycleGuard::start(FirstContext::for_test(), Some(on_reset), Some(on_destroy), Some(on_destroy_device), false).unwrap();
    assert_eq!(take(), ["context_reset"]);
    guard.destroy_callback(|| LOG.lock().unwrap().push("vkDeviceWaitIdle"));
    assert_eq!(take(), ["vkDeviceWaitIdle", "context_destroy", "vkDeviceWaitIdle"]);
}

#[test]
fn an_auto_core_whose_vulkan_start_fails_starts_again_on_gles() {
    let _turn = hw::test_turn();
    hw::vulkan::clear_failed_start_for_test();
    // The probe found a Vulkan GPU, but this device's real Vulkan start fails.
    hw::vulkan::set_availability_override_for_test(Some(true));
    let mut starts = Vec::new();
    let started = hw::start_with_gles_fallback(|| {
        // A fresh load of the core: it asks what to render with, then requests that.
        hw::reset();
        hw::core_loading("dolphin");
        let mut preferred = 0u32;
        assert_eq!(unsafe { hw::environment(56, (&mut preferred as *mut u32).cast()) }, Some(true));
        let mut r = Request {
            kind: preferred, reset: None, framebuffer: None, proc_address: None,
            depth: false, stencil: false, bottom_left: false, major: 3, minor: 0,
            cache: false, destroy: None, debug: false,
        };
        assert_eq!(unsafe { hw::environment(14, (&mut r as *mut Request).cast()) }, Some(true));
        starts.push(preferred);
        if hw::vulkan_requested() {
            hw::Start::VulkanFailed("vkCreateDevice failed (-3)".into())
        } else {
            hw::Start::Ready("started on GLES")
        }
    });
    assert_eq!(started, Ok("started on GLES"), "the game starts instead of failing");
    assert_eq!(starts, [hw::vulkan::CONTEXT_VULKAN, 4], "one Vulkan attempt, then exactly one fresh start on GLES 3");

    // A start that fails for another reason is not repeated.
    hw::vulkan::clear_failed_start_for_test();
    let mut attempts = 0;
    let failed: Result<(), StartError> = hw::start_with_gles_fallback(|| {
        attempts += 1;
        hw::Start::Failed("missing BIOS".into())
    });
    assert_eq!((failed, attempts), (Err("missing BIOS".into()), 1));

    // retro_load_game failing AFTER accepting Vulkan (SET_HW_RENDER) still triggers the single GLES fallback retry.
    hw::vulkan::clear_failed_start_for_test();
    let mut load_apis = Vec::new();
    let recovered = hw::start_core_with_gles_fallback(
        || {
            hw::reset();
            hw::core_loading("dolphin");
            let mut preferred = 0u32;
            assert_eq!(unsafe { hw::environment(56, (&mut preferred as *mut u32).cast()) }, Some(true));
            let mut r = Request {
                kind: preferred, reset: None, framebuffer: None, proc_address: None,
                depth: false, stencil: false, bottom_left: false, major: 3, minor: 0,
                cache: false, destroy: None, debug: false,
            };
            assert_eq!(unsafe { hw::environment(14, (&mut r as *mut Request).cast()) }, Some(true));
            load_apis.push(preferred);
            if hw::vulkan_requested() {
                Err("retro_load_game rejected Vulkan".into())
            } else {
                Ok("loaded on GLES")
            }
        },
        Ok,
    );
    assert_eq!(recovered, Ok("loaded on GLES"));
    assert_eq!(load_apis, [hw::vulkan::CONTEXT_VULKAN, 4]);

    // context_reset requesting RETRO_ENVIRONMENT_SHUTDOWN (cmd 7) fails Vulkan init and retries once on GLES.
    hw::vulkan::clear_failed_start_for_test();
    let mut reset_apis = Vec::new();
    let recovered = hw::start_core_with_gles_fallback(
        || {
            hw::reset();
            hw::core_loading("dolphin");
            let mut preferred = 0u32;
            assert_eq!(unsafe { hw::environment(56, (&mut preferred as *mut u32).cast()) }, Some(true));
            let mut r = Request {
                kind: preferred, reset: None, framebuffer: None, proc_address: None,
                depth: false, stencil: false, bottom_left: false, major: 3, minor: 0,
                cache: false, destroy: None, debug: false,
            };
            assert_eq!(unsafe { hw::environment(14, (&mut r as *mut Request).cast()) }, Some(true));
            reset_apis.push(preferred);
            Ok(preferred)
        },
        |api| {
            hw::clear_shutdown_requested();
            if api == hw::vulkan::CONTEXT_VULKAN {
                assert_eq!(unsafe { hw::environment(7, std::ptr::null_mut()) }, Some(true));
                assert!(hw::shutdown_requested());
                return Err("Vulkan context_reset failed".into());
            }
            assert!(!hw::shutdown_requested());
            Ok("running on GLES")
        },
    );
    assert_eq!(recovered, Ok("running on GLES"));
    assert_eq!(reset_apis, [hw::vulkan::CONTEXT_VULKAN, 4]);

    // A non-Vulkan retro_load_game failure is never retried.
    hw::vulkan::clear_failed_start_for_test();
    let mut non_vk_attempts = 0;
    let err: Result<(), StartError> = hw::start_core_with_gles_fallback(
        || {
            hw::reset();
            non_vk_attempts += 1;
            Err("missing BIOS".into())
        },
        |_: ()| Ok(()),
    );
    assert_eq!((err, non_vk_attempts), (Err("missing BIOS".into()), 1));
}

#[test]
fn vulkan_always_uses_top_left_origin_and_isolates_failed_cores_and_high_ceilings() {
    let _turn = hw::test_turn();
    hw::vulkan::clear_failed_start_for_test();
    hw::vulkan::set_availability_override_for_test(Some(true));

    // 1. Dolphin leaves bottom_left_origin=true from its shared GLES/Vulkan setup; Vulkan must always use top-left (false).
    hw::reset();
    hw::core_loading("dolphin");
    let mut vk_req = Request {
        kind: hw::vulkan::CONTEXT_VULKAN, reset: None, framebuffer: None, proc_address: None,
        depth: true, stencil: false, bottom_left: true, major: 1, minor: 1,
        cache: false, destroy: None, debug: false,
    };
    assert_eq!(unsafe { hw::environment(14, (&mut vk_req as *mut Request).cast()) }, Some(true));
    assert_eq!(hw::requested_bottom_left(), Some(false), "Vulkan must ignore bottom_left_origin=true");

    // GLES still honors bottom_left_origin=true.
    hw::reset();
    hw::core_loading("dolphin");
    let mut gles_req = Request { kind: 4, major: 3, minor: 0, bottom_left: true, ..vk_req };
    assert_eq!(unsafe { hw::environment(14, (&mut gles_req as *mut Request).cast()) }, Some(true));
    assert_eq!(hw::requested_bottom_left(), Some(true), "GLES must keep bottom_left_origin=true");

    // 2. One core failing Vulkan in :player must not poison unrelated cores launched later in the same process.
    hw::vulkan::clear_failed_start_for_test();
    hw::vulkan::disable_after_failed_start_for("azahar");
    for (core, expected) in [("azahar", 4), ("dolphin", hw::vulkan::CONTEXT_VULKAN), ("ppsspp", hw::vulkan::CONTEXT_VULKAN), ("swanstation", hw::vulkan::CONTEXT_VULKAN)] {
        hw::reset();
        hw::core_loading(core);
        let mut pref = 0u32;
        assert_eq!(unsafe { hw::environment(56, (&mut pref as *mut u32).cast()) }, Some(true));
        assert_eq!(pref, expected, "core {core}: Vulkan availability must be isolated per core");
    }

    // 3. High-ceiling max geometry (Azahar 10x: base 800x960, max 4000x4800) clamps safely to <= 4096 while preserving Dolphin 2x (1280x1152).
    assert_eq!(hw::initial_dimensions(800, 960, 4000, 4800), (4000, 4096));
    assert_eq!(hw::initial_dimensions(640, 528, 1280, 1152), (1280, 1152));
    assert_eq!(hw::initial_dimensions(320, 240, 1024, 512), (1024, 512));

    // 4. Vulkan total pixel budget caps frame memory (<= 4096*4096 = 16_777_216 px) while permitting tall dual-screen stacks.
    assert!(hw::vulkan::frame_within_budget(800, 4800), "tall dual-screen stack 800x4800 fits pixel budget");
    assert!(hw::vulkan::frame_within_budget(4000, 4096), "clamped Azahar ceiling 4000x4096 fits pixel budget");
    assert!(hw::vulkan::frame_within_budget(4096, 4096), "4096x4096 fits exact pixel budget");
    assert!(hw::vulkan::frame_within_budget(8192, 2048), "wide 8192x2048 fits exact pixel budget");
    assert!(!hw::vulkan::frame_within_budget(8192, 8192), "8192x8192 (512 MiB across 2 slots) must be rejected");
    assert!(!hw::vulkan::frame_within_budget(4097, 4096), "just above 16_777_216 px budget must be rejected");
    assert!(!hw::vulkan::frame_within_budget(8193, 1), "edge above 8192 must be rejected");
    assert!(!hw::vulkan::frame_within_budget(0, 480), "zero edge must be rejected");
    assert!(!hw::vulkan::frame_within_budget(800, 0), "zero height must be rejected");
}

#[allow(dead_code)]
#[path = "../android/player/src/play_cards.rs"]
mod cards;
#[test]
fn sega_touch_pad_offers_six_saturn_buttons_and_dreamcast_triggers() {
    for (system, expected) in [("saturn",vec![(0,"A"),(8,"B"),(10,"C"),(1,"X"),(9,"Y"),(11,"Z"),(12,"L"),(13,"R")]),("dreamcast",vec![(0,"A"),(8,"B"),(1,"X"),(9,"Y"),(12,"L"),(13,"R")])] {
        for (bit, label) in expected {
            assert!(cards::touch_bits(system).contains(&bit),"{system}: touch {label} is missing");
            assert_eq!(cards::touch_label(system,bit as usize),label,"{system}: the touch label must match the core");
        }
        assert!(!cards::touch_bits(system).contains(&2),"Neither console has Select");
    }
}
#[test]
fn a_dreamcast_cdi_on_the_sd_card_is_on_the_shelf() {
    use pocket_ui::document_library::{scan,Document};
    let games=scan(vec![Document {uri:"content://sd/game".into(),id:"game".into(),authority:"sd".into(),relative:"dreamcast/Test.cdi".into(),root_name:String::new(),sheet:String::new(),size:900<<20}]);
    assert_eq!(games.len(),1,"A CDI supported by Flycast must not disappear from the shelf");
    assert_eq!(games[0].system_id,"dreamcast");
    assert!(pocket_ui::document_library::takes("dreamcast").contains(&"cdi"));
}

#[test]
fn sega_controls_are_named_before_the_first_game() {
    for system in ["saturn","dreamcast"] {
        let lines=cards::control_lines(system,"",&[],false);
        assert!(!lines.iter().any(|s|s.contains("Play with the D-pad")),"{system}: the bundled core's verified pad should already be explained");
    }
}

#[test]
fn dreamcast_touch_arrows_move_the_stick_without_swallowing_its_trigger() {
    let (axes, consumed) = cards::touch_analog("dreamcast",(1<<4)|(1<<7)|(1<<13))
        .expect("Dreamcast games such as Sonic need the analog stick when using touch arrows");
    assert_eq!(axes,[32767,-32767,0,0]);
    assert_eq!(consumed & (1<<13),0,"R remains the Dreamcast trigger, never a C arrow");
    assert_eq!(cards::touch_analog("dreamcast",0).unwrap().0,[0;4],"Lifting the finger releases the stick");
    assert_eq!(cards::touch_analog("n64",1<<13).unwrap().0,[0,0,32767,0],"The N64 C arrow keeps its right-stick mapping");
    assert!(cards::touch_analog("saturn",1<<7).is_none(),"The Saturn digital pad stays digital");
}


// Test the actual pad painter as well as the controls card's table.
use cards as play_cards;
#[path = "../android/player/src/player_touch.rs"]
mod painted_touch;
#[test]
fn painted_sega_buttons_reach_every_console_button_shown_on_the_controls_card() {
    for system in ["saturn", "dreamcast"] {
        for (w,h) in [(1280,720),(720,1280)] {
            let mut pixels=vec![0;w*h];
            let mut canvas=crate::gfx::Canvas::new(&mut pixels,w as u32,h as u32);
            let (areas,_,_)=painted_touch::touch_controls(&mut canvas,&mut crate::text::Text::builtin(),system,(w as i32,h as i32),1.0,None,0);
            for bit in cards::touch_bits(system) {
                let (area,_)=areas.iter().find(|(_,b)|*b==u16::from(bit)).unwrap_or_else(||panic!("{system}: the painted {} button is missing",cards::touch_label(system,bit as usize)));
                assert!(area.w>0 && area.h>0);
                let x=(area.x+area.w/2).clamp(0,w as i32-1) as usize;
                let y=(area.y+area.h/2).clamp(0,h as i32-1) as usize;
                assert_ne!(pixels[y*w+x],0,"{system}: an active button must be visible");
            }
            assert!(!areas.iter().any(|(_,b)|*b==2),"Sega consoles must not show Select");
            if system=="dreamcast" {assert!(!areas.iter().any(|(_,b)|[10,11].contains(b)),"Dreamcast L/R are analog-trigger bits, not L1/R1");}
        }
    }
}

#[test]
fn sega32x_and_fds_touch_pads_expose_six_buttons_and_disk_side_controls() {
    for system in ["sega32x", "segacd"] {
        for (bit, label) in [(1u8, "A"), (0, "B"), (8, "C"), (10, "X"), (9, "Y"), (11, "Z")] {
            assert!(cards::touch_bits(system).contains(&bit), "{system} missing touch {label}");
            assert_eq!(cards::touch_label(system, bit as usize), label);
        }
    }
    assert!(cards::touch_bits("fds").contains(&10), "fds touch pad must include L1 (Side flip)");
    assert!(cards::touch_bits("fds").contains(&11), "fds touch pad must include R1 (Disk switch)");
    assert_eq!(cards::touch_label("fds", 10), "Side");
    assert_eq!(cards::touch_label("fds", 11), "Disk");
}

use crate as ui;
#[path = "../android/player/src/player_lower_core.rs"]
mod player_lower_core;

mod player_lower_core_tests {
    use super::player_lower_core::{CompanionInputs, CompanionState, LowerPresentKey, LowerPresentTracker, PictureSlot};
    use std::sync::{atomic::AtomicU64, Arc, Mutex};

    use crate::companion_deck::{self as deck, Action, Decision, Hit};
    use std::path::Path;

    fn inputs(base: &Path) -> CompanionInputs<'_> {
        CompanionInputs {
            fast_forward: false, muted: false, base, title: "Test", no_states: None,
            trophies_file: Some((base.with_extension("json"), base.to_owned())),
        }
    }

    // Exercise the same tap and last fingerprint check as the player, with a file-backed test core.
    fn tap_slot(comp: &mut CompanionState, base: &Path, hit: Hit, generation: u64) -> Option<Decision> {
        let (x, y, w, h) = comp.layout.rect(hit).unwrap();
        let point = ((x + w / 2) as f32, (y + h / 2) as f32);
        let now = comp.now_ms();
        let (_, decision) = deck::tap(&mut comp.model, &comp.layout, comp.painted, generation, point, base, now)?;
        match decision {
            Decision::Arm(a) => comp.model.armed = Some(a),
            Decision::Act(Action::Save(i, print)) => {
                assert_eq!(print, crate::lower_deck::slot_fingerprint(base));
                crate::state_file::lay_out(&crate::slots::state_path(base, i), b"replacement").unwrap();
            }
            _ => {}
        }
        Some(decision)
    }

    #[test]
    fn companion_two_paints_before_poll_keep_occupied_cards_and_trophies() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Game");
        let slot = crate::slots::state_path(&base, 0);
        std::fs::write(&slot, b"original").unwrap();
        let pictures = Arc::new(Mutex::new(PictureSlot::default()));
        let mut comp = CompanionState::new((960, 720), None, 160.0, pictures.clone(), Arc::default());
        comp.schedule_now(inputs(&base), true);
        comp.wait_worker_idle();
        comp.schedule_now(CompanionInputs { fast_forward: true, ..inputs(&base) }, false);
        comp.wait_worker_idle();
        assert_eq!(comp.worker_paint_count(), 2);
        let frame = pictures.lock().unwrap().take_pending().unwrap();
        comp.poll_completed();
        assert_eq!(frame.generation, comp.painted);
        let save = tap_slot(&mut comp, &base, Hit::Save(0), frame.generation);
        assert_eq!(std::fs::read(&slot).unwrap(), b"original");
        assert!(matches!(save, Some(Decision::Arm(_))));
        assert!(comp.model.slots[0].filled && comp.model.trophies.is_some());
    }

    #[test]
    fn companion_only_confirms_on_the_painted_question() {
        for hit in [Hit::Save(0), Hit::Load(0)] {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().join("Game");
            let slot = crate::slots::state_path(&base, 0);
            std::fs::write(&slot, b"original").unwrap();
            let pictures = Arc::new(Mutex::new(PictureSlot::default()));
            let mut comp = CompanionState::new((960, 720), None, 160.0, pictures.clone(), Arc::default());
            comp.schedule_now(inputs(&base), true);
            comp.wait_worker_idle();
            comp.poll_completed();
            let first = pictures.lock().unwrap().take_pending().unwrap();
            assert!(matches!(tap_slot(&mut comp, &base, hit, first.generation), Some(Decision::Arm(_))));
            // Hold the next render until both taps have landed on the same picture.
            let early = tap_slot(&mut comp, &base, hit, first.generation);
            assert_eq!(std::fs::read(&slot).unwrap(), b"original");
            assert_eq!(early, None);
            comp.schedule_now(inputs(&base), true);
            comp.wait_worker_idle();
            comp.poll_completed();
            let question = pictures.lock().unwrap().take_pending().unwrap();
            assert!(first.pixels != question.pixels);
            assert_eq!(tap_slot(&mut comp, &base, hit, first.generation), None);
            let decision = tap_slot(&mut comp, &base, hit, question.generation);
            if hit == Hit::Save(0) {
                assert!(matches!(decision, Some(Decision::Act(Action::Save(0, _)))));
                assert_eq!(std::fs::read(&slot).unwrap(), b"replacement");
            } else {
                assert!(matches!(decision, Some(Decision::Act(Action::Load(0, _)))));
                assert_eq!(crate::state_file::read(&slot).unwrap(), b"original");
            }
        }
    }

    #[test]
    fn companion_discards_pending_questions_across_pause_and_resize() {
        for hit in [Hit::Save(0), Hit::Load(0)] {
            for pause in [true, false] {
                let dir = tempfile::tempdir().unwrap();
                let base = dir.path().join("Game");
                let slot = crate::slots::state_path(&base, 0);
                std::fs::write(&slot, b"original").unwrap();
                let pictures = Arc::new(Mutex::new(PictureSlot::default()));
                let mut comp = CompanionState::new((960, 720), None, 160.0, pictures.clone(), Arc::default());
                comp.schedule_now(inputs(&base), true);
                comp.wait_worker_idle();
                comp.poll_completed();
                let initial = pictures.lock().unwrap().take_pending().unwrap().generation;
                assert!(matches!(tap_slot(&mut comp, &base, hit, initial), Some(Decision::Arm(_))));
                comp.schedule_now(inputs(&base), true);
                comp.wait_worker_idle();
                let stale = pictures.lock().unwrap().take_pending().unwrap().generation;
                if pause {
                    comp.tick(true, None);
                } else {
                    comp.reconfigure((720, 720), None, 160.0, None);
                }
                comp.poll_completed();
                assert_eq!(tap_slot(&mut comp, &base, hit, stale), None);
                comp.tick(false, Some(inputs(&base)));
                comp.wait_worker_idle();
                comp.poll_completed();
                let fresh = pictures.lock().unwrap().take_pending().unwrap();
                assert_eq!(fresh.width, if pause { 960 } else { 720 });
                assert!(matches!(tap_slot(&mut comp, &base, hit, fresh.generation), Some(Decision::Arm(_))));
                assert_eq!(std::fs::read(&slot).unwrap(), b"original");
            }
        }
    }

    #[test]
    fn companion_worker_offloads_paint_reuses_buffer_and_skips_clean_polls() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Sonic");
        let pictures = Arc::new(Mutex::new(PictureSlot::default()));
        let generation = Arc::new(AtomicU64::new(0));
        let mut comp = CompanionState::new((640, 480), Some(320.0), 320.0, Arc::clone(&pictures), Arc::clone(&generation));

        let make_inputs = |ff: bool| CompanionInputs {
            fast_forward: ff,
            muted: false,
            base: &base,
            title: "Sonic CD",
            no_states: None,
            trophies_file: None,
        };

        // 1. Initial open: worker paints on a dedicated background thread (never on the caller/GL thread).
        let caller_thread = std::thread::current().id();
        let _ = comp.tick(false, Some(make_inputs(false)));
        comp.wait_worker_idle();
        assert_eq!(comp.worker_paint_count(), 1, "initial open must paint once on the worker");
        assert!(comp.tick(false, Some(make_inputs(false))), "first completed frame must report fresh=true");
        assert_ne!(
            comp.last_worker_thread(),
            Some(caller_thread),
            "companion software rendering must run off the game GL thread"
        );
        assert_eq!(comp.painted, 1);

        let frame1 = pictures.lock().unwrap().take_pending().expect("first painted frame");
        assert_eq!((frame1.width, frame1.height, frame1.generation), (640, 480, 1));
        assert_eq!(frame1.pixels.len(), 640 * 480);
        assert!(frame1.pixels.iter().all(|&p| (p & 0xff00_0000) == 0xff00_0000));
        let ptr0 = frame1.pixels.as_ptr();
        let cap0 = frame1.pixels.capacity();
        pictures.lock().unwrap().recycle(frame1.pixels);
        assert_eq!(pictures.lock().unwrap().spare_capacity(), cap0);

        // 2. Five clean 500 ms disk polls with unchanged files and unchanged UI state: zero repaints!
        for _ in 0..5 {
            comp.force_look_due();
            let fresh = comp.tick(false, Some(make_inputs(false)));
            comp.wait_worker_idle();
            assert!(!fresh, "clean disk poll must not mark fresh");
        }
        assert_eq!(comp.worker_paint_count(), 1, "unchanged 500 ms disk polls must skip painting completely");
        assert!(pictures.lock().unwrap().take_pending().is_none());

        // 3. UI state toggle (fast-forward on): paints once and reuses the exact same pixel buffer allocation!
        let _ = comp.tick(false, Some(make_inputs(true)));
        comp.wait_worker_idle();
        assert_eq!(comp.worker_paint_count(), 2);
        assert!(comp.tick(false, Some(make_inputs(true))));
        let frame2 = pictures.lock().unwrap().take_pending().expect("second painted frame");
        assert_eq!(frame2.generation, 2);
        assert_eq!(frame2.pixels.as_ptr(), ptr0, "steady-state companion paint must reuse the pooled Vec<u32>");
        assert_eq!(frame2.pixels.capacity(), cap0);
        pictures.lock().unwrap().recycle(frame2.pixels);

        // 4. Real save slot written to disk: next disk poll detects fingerprint change, repaints once, reuses buffer.
        let slot0 = crate::slots::state_path(&base, 0);
        std::fs::write(&slot0, b"state-bytes").unwrap();
        comp.force_look_due();
        let _ = comp.tick(false, Some(make_inputs(true)));
        comp.wait_worker_idle();
        assert_eq!(comp.worker_paint_count(), 3, "slot file creation must trigger one dirty repaint");
        assert!(comp.tick(false, Some(make_inputs(true))));
        assert!(comp.model.slots[0].filled, "worker must sync newly detected filled slot back to GL state");
        let frame3 = pictures.lock().unwrap().take_pending().expect("third painted frame");
        assert_eq!(frame3.pixels.as_ptr(), ptr0, "disk-triggered repaint must still reuse the pooled Vec<u32>");
        pictures.lock().unwrap().recycle(frame3.pixels);

        // 5. Closing releases the pooled buffer cleanly.
        drop(comp);
        pictures.lock().unwrap().clear();
        assert_eq!(pictures.lock().unwrap().spare_capacity(), 0);
    }

    #[test]
    fn lower_present_tracker_skips_idle_120hz_and_duplicate_redraws_and_redraws_on_state_change() {
        use crate::{
            ds_dual::Half,
            video_program::{Effect, Sharpness},
        };
        let mut tracker = LowerPresentTracker::default();
        let base_key = LowerPresentKey {
            picture_gen: 1,
            half: Some(Half::Bottom),
            variant: (Sharpness::Sharp, Effect::None, false),
            pt_strength: crate::picture_fx::PtStrength::Authentic,
            upscaled_3d: false,
            has_last: true,
            surface: Some((1, (1920, 1080))),
        };

        // Initial draw on newly attached surface.
        assert!(tracker.should_draw(1, base_key, true));
        tracker.record_result(base_key, true);
        assert_eq!(tracker.draws(), 1);

        // 60 idle 120 Hz rest refreshes (`ticks == 0`) with unchanged state: ZERO redraws.
        for _ in 0..60 {
            assert!(
                !tracker.should_draw(0, base_key, false),
                "ticks == 0 with unchanged lower state must skip redundant EGL redraw"
            );
            tracker.record_skipped();
        }
        assert_eq!(tracker.draws(), 1);
        assert_eq!(tracker.skipped_idle(), 60);

        // Core tick ran (`ticks == 1`) but submitted a duplicate frame (`picture_gen` unchanged): ZERO redraws.
        assert!(!tracker.should_draw(1, base_key, false));

        // New picture delivered (`picture_gen` bumped): redraws immediately.
        let key2 = LowerPresentKey { picture_gen: 2, ..base_key };
        assert!(tracker.should_draw(1, key2, false));
        tracker.record_result(key2, true);
        assert_eq!(tracker.draws(), 2);

        // While paused (`ticks == 0`), swapping screens (`Bottom -> Top`) redraws immediately.
        let key_swapped = LowerPresentKey { half: Some(Half::Top), ..key2 };
        assert!(tracker.should_draw(0, key_swapped, false));
        tracker.record_result(key_swapped, true);

        // While paused (`ticks == 0`), changing shader variant redraws immediately.
        let key_shader = LowerPresentKey { variant: (Sharpness::Sharp, Effect::PixelTransparency, false), ..key_swapped };
        assert!(tracker.should_draw(0, key_shader, false));
        tracker.record_result(key_shader, true);

        // Changing Pixel Transparency strength redraws the lower screen immediately too.
        let key_pt = LowerPresentKey { pt_strength: crate::picture_fx::PtStrength::Subtle, ..key_shader };
        assert!(tracker.should_draw(0, key_pt, false));
        tracker.record_result(key_pt, true);

        // While paused (`ticks == 0`), resizing the lower surface redraws immediately.
        let key_resized = LowerPresentKey { surface: Some((1, (1080, 1920))), ..key_pt };
        assert!(tracker.should_draw(0, key_resized, false));
        tracker.record_result(key_resized, true);

        // No surface attached and no wake needed: skipped cleanly.
        let key_none = LowerPresentKey { surface: None, ..key_resized };
        assert!(!tracker.should_draw(0, key_none, false));

        // Surface disappeared while main screen showed a split (`surface_needs_draw == true`): must run so wake() fires,
        // and recording `drawn = false` invalidates `last_drawn` so the next attached surface redraws.
        assert!(tracker.should_draw(0, key_none, true));
        tracker.record_result(key_none, false);
        assert!(tracker.should_draw(0, key_resized, false));
    }

    #[test]
    fn scaled_layout_and_type_scale_thread_overrides_do_not_leak_across_threads() {
        crate::scaled_layout::set_step((1280, 960), (640, 480));
        assert_eq!(crate::scaled_layout::step(), 2);
        let worker_result = std::thread::spawn(|| {
            crate::scaled_layout::with_step((1920, 1080), (1920, 1080), || {
                crate::type_scale::with_ppi(Some(400.0), (1920, 1080), (1920, 1080), || {
                    (crate::scaled_layout::step(), crate::scaled_layout::grid(), crate::type_scale::density())
                })
            })
        })
        .join()
        .unwrap();
        assert_eq!(worker_result.0, 1);
        assert_eq!(worker_result.1, 1);
        assert!(worker_result.2.is_some());
        assert_eq!(crate::scaled_layout::step(), 2, "worker thread override must not touch main thread step");
    }
}

/// A core with a thread of its own is still loaded after a start that failed: the next one needs a new process, so what it does
/// about Vulkan is on the card, and only for what failed.
#[test]
fn a_start_that_ends_its_process_leaves_the_next_one_another_way() {
    let _turn = hw::test_turn();
    let dir = tempfile::tempdir().unwrap();
    let (file, core) = (dir.path().join("vulkan-notes.json"), dir.path().join("ppsspp_libretro.so"));
    std::fs::write(&core, b"core").unwrap();
    let offered = |core_id: &str| {
        let mut wanted = 0u32;
        assert_eq!(unsafe { hw::environment(56, (&mut wanted as *mut u32).cast()) }, Some(true));
        assert_eq!(wanted == hw::vulkan::CONTEXT_VULKAN, hw::vulkan::available_for(core_id));
        wanted == hw::vulkan::CONTEXT_VULKAN
    };
    // A start in a new process, as the player makes it.
    let start = |app: Option<&str>, core_id: &str, game: &str| {
        hw::vulkan::new_process_for_test(app);
        hw::vulkan::set_availability_override_for_test(Some(true));
        hw::reset();
        hw::core_loading(core_id);
        hw::vulkan::starting(&file, &core, core_id, game);
        offered(core_id)
    };
    assert!(start(None, "ppsspp", "a"), "nothing noted yet");
    assert!(!hw::vulkan::note_start(VulkanNote::None), "nothing to do another way");
    assert!(start(None, "ppsspp", "a"), "a start that says nothing about Vulkan changes nothing");

    // The game wasn't loaded: it may as well be the game.
    assert!(hw::vulkan::note_start(VulkanNote::ThisGame));
    assert!(!offered("ppsspp"), "not in this process either");
    assert!(!start(None, "ppsspp", "a"));
    assert!(start(None, "ppsspp", "b"), "another game of the core keeps Vulkan");
    assert!(start(None, "dolphin", "a"), "another core keeps Vulkan");

    // The core's own graphics didn't start.
    assert!(!start(None, "ppsspp", "a"));
    assert!(start(None, "ppsspp", "b") && hw::vulkan::note_start(VulkanNote::ThisCore));
    assert!(!start(None, "ppsspp", "a") && !start(None, "ppsspp", "c"), "every game of the core");
    assert!(start(None, "dolphin", "c"));

    // Another version of the app may do better, and so may another file of the core.
    assert!(start(Some("99.0"), "ppsspp", "a"), "a new version of the app tries again");
    assert!(!start(None, "ppsspp", "a"), "looking alone changes nothing");
    std::fs::write(&core, b"a newer core").unwrap();
    assert!(start(None, "ppsspp", "a"), "another file of the core tries again");
    assert!(hw::vulkan::note_start(VulkanNote::ThisGame));
    assert!(!start(None, "ppsspp", "a") && start(None, "ppsspp", "c"), "the note about the older file is gone");

    std::fs::write(&file, b"{").unwrap();
    assert!(start(None, "ppsspp", "a"), "a damaged note stops nothing");
    hw::vulkan::new_process_for_test(None);
}

/// No second load in the process a core was left in: its library is the same one, with a thread at work.
#[test]
fn a_core_left_loaded_is_not_started_again_in_its_process() {
    let _turn = hw::test_turn();
    hw::vulkan::set_availability_override_for_test(Some(true));
    let ask_for_vulkan = || {
        hw::reset();
        hw::core_loading("ppsspp");
        let mut r = Request {
            kind: hw::vulkan::CONTEXT_VULKAN, reset: None, framebuffer: None, proc_address: None,
            depth: false, stencil: false, bottom_left: false, major: 1, minor: 0,
            cache: false, destroy: None, debug: false,
        };
        assert_eq!(unsafe { hw::environment(14, (&mut r as *mut Request).cast()) }, Some(true));
    };
    for (at_load, note) in [(true, VulkanNote::ThisGame), (false, VulkanNote::ThisCore)] {
        let left = StartError::Abandoned { line: "it didn't start".into(), note };
        let (mut loads, mut starts) = (0, 0);
        let result: Result<(), StartError> = hw::start_core_with_gles_fallback(
            || {
                ask_for_vulkan();
                loads += 1;
                if at_load { Err(left.clone()) } else { Ok(()) }
            },
            |()| {
                starts += 1;
                Err(left.clone())
            },
        );
        assert_eq!((result, loads, starts), (Err(left.clone()), 1, u32::from(!at_load)));

        // Left loaded by the second try, on OpenGL ES: whoever hears of it still learns that this process is used up.
        let mut loads = 0;
        let result: Result<(), StartError> = hw::start_core_with_gles_fallback(
            || {
                loads += 1;
                if loads == 1 { ask_for_vulkan() } else { hw::reset() }
                if loads == 1 { Err(StartError::Failed("no Vulkan".into())) } else if at_load { Err(left.clone()) } else { Ok(()) }
            },
            |()| Err(left.clone()),
        );
        assert_eq!((result, loads), (Err(left), 2));
        hw::vulkan::new_process_for_test(None);
        hw::vulkan::set_availability_override_for_test(Some(true));
    }
}

/// Android takes the window and its context away while a game is on (`nativeStop(false)`). A core that draws with OpenGL ES can't be
/// taken down then, so the process ends there: by that time the battery save as the game has it, the writes under way and the
/// launcher's note are on the card.
#[test]
fn a_game_that_loses_its_window_has_its_save_on_the_card_before_the_process_ends() {
    use std::sync::{Arc, Mutex};
    let _turn = hw::test_turn();
    let _live = LIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let _globals = crate::libretro::core_test_globals();
    let (_gl, _headless) = match crate::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES teardown test skipped: {error}; POCKET_REQUIRE_GL=1 requires it"); return; }
    };
    let dir = crate::testutil::TestDir::new("gles-stop");
    let so = crate::libretro::build_stub_core(&dir, "stub_libretro.so", &[]);
    std::fs::write(dir.join("Game.gb"), b"rom").unwrap();
    std::fs::write(dir.join("Game.srm"), [b'A'; 64]).unwrap();
    let core = crate::libretro::Core::load(&so, &dir.join("Game.gb"), &dir, &dir, &[]).unwrap();
    hw::reset();
    let mut r = Request { kind: 4, reset: None, framebuffer: None, proc_address: None, depth: false, stencil: false, bottom_left: false, major: 3, minor: 0, cache: false, destroy: None, debug: false };
    unsafe { assert_eq!(hw::environment(14, (&mut r as *mut Request).cast()), Some(true)); }
    let mut session = core_session::CoreSession::new(core).unwrap_or_else(|_| panic!("the core starts"));
    assert!(session.hw.is_some(), "it draws with OpenGL ES");
    session.memory(0).unwrap().fill(b'B');
    session.write_sram_in_background();
    session.memory(0).unwrap().fill(b'C');
    session.frontend_current();
    // Another context is current: the core's can't be had any more.
    let _other = crate::headless_gl::context().unwrap();
    let (said, save) = (Arc::new(Mutex::new(Vec::new())), dir.join("Game.srm"));
    let note = { let (said, save) = (said.clone(), save.clone()); move |who: &str| said.lock().unwrap().push((who.to_string(), std::fs::read(&save).unwrap()[0])) };
    let (put, end) = (note.clone(), note.clone());
    let rest = session.core.writes_left();
    hw::before_any_end(move || { rest.wait(); end("the end"); });
    let gone = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        player_live::retire(session, |s| { let _ = s.keep_battery(true); put("put"); }, || note("after"));
    }));
    hw::nothing_left();
    assert!(gone.is_err(), "the process ends here; on a host it panics instead");
    assert_eq!(*said.lock().unwrap(), [("put".to_string(), b'C'), ("the end".to_string(), b'C')]);
}

/// Whatever ends the process while a game is on, what was handed to the card writer is on the card and noted first. A game that is
/// gone has nothing left to say.
#[test]
fn every_end_of_the_process_waits_for_the_saves_under_way() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _turn = hw::test_turn();
    let ends: [fn(); 3] = [|| hw::stop_lost_player(), || hw::stop_lost_vulkan_device(), || hw::end_process()];
    for end in ends {
        static WRITTEN: AtomicUsize = AtomicUsize::new(0);
        WRITTEN.store(0, Ordering::SeqCst);
        let writer = crate::save_writer::SaveWriter::with(|_, bytes| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            WRITTEN.store(bytes.len(), Ordering::SeqCst);
            Ok(())
        });
        let rest = writer.rest();
        let noted = std::sync::Arc::new(AtomicUsize::new(0));
        let at = noted.clone();
        hw::before_any_end(move || { rest.wait(); at.store(WRITTEN.load(Ordering::SeqCst), Ordering::SeqCst); });
        writer.submit("Game.srm".into(), b"SAVE-B".to_vec());
        assert!(std::panic::catch_unwind(end).is_err(), "the process ends here; on a host it panics instead");
        assert_eq!(noted.load(Ordering::SeqCst), 6);
        hw::nothing_left();
        noted.store(0, Ordering::SeqCst);
        assert!(std::panic::catch_unwind(end).is_err());
        assert_eq!(noted.load(Ordering::SeqCst), 0, "said once");
    }
}

/// The graphics can go while the game starts, in a call from the core: the process ends there, so what the next start needs is
/// written first. Once the game shows, nothing of the sort is said any more.
#[test]
fn graphics_lost_while_the_game_starts_are_noted_before_the_process_ends() {
    let _turn = hw::test_turn();
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let listen = || {
        let said = said.clone();
        hw::until_it_shows(move |vulkan| said.lock().unwrap().push(vulkan));
    };
    // The process ends in both; on a host they panic instead.
    let lose = |vulkan: bool| std::panic::catch_unwind(move || if vulkan { hw::stop_lost_vulkan_device() } else { hw::stop_lost_player() }).unwrap_err();
    listen();
    lose(true);
    assert_eq!(*said.lock().unwrap(), [true]);
    lose(true);
    assert_eq!(*said.lock().unwrap(), [true], "said once");
    listen();
    lose(false);
    assert_eq!(*said.lock().unwrap(), [true, false], "OpenGL ES says nothing about Vulkan");
    listen();
    hw::it_shows();
    lose(true);
    assert_eq!(said.lock().unwrap().len(), 2, "a game that was seen started fine");
}
