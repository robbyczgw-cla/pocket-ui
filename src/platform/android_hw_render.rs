//! Hardware-rendered core negotiation for the private Android player (OpenGL ES 2/3 and Vulkan).
//! GLES cores own an isolated shared EGL context; Vulkan cores render via `retro_hw_render_interface_vulkan`
//! and hand frames into the Activity's GLES compositor via zero-copy `AHardwareBuffer` (or CPU staging fallback).
use crate::libretro::StartError;
use crate::resume_gate::FirstContext;
use glow::HasContext;
use std::{
    cell::Cell,
    ffi::{c_char, c_uint, c_void},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
};

#[path = "android_vulkan.rs"]
pub(crate) mod vulkan;
#[cfg_attr(test, allow(unused_imports))]
pub use vulkan::{note_start, starting};

pub(crate) type Callback = unsafe extern "C" fn();
#[repr(C)]
struct CallbackInfo {
    kind: c_uint,
    reset: Option<Callback>,
    framebuffer: Option<unsafe extern "C" fn() -> usize>,
    proc_address: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
    depth: bool,
    stencil: bool,
    bottom_left: bool,
    major: c_uint,
    minor: c_uint,
    cache: bool,
    destroy: Option<Callback>,
    debug: bool,
}
const ENV_SET_HW_RENDER: c_uint = 14;
const ENV_GET_PREFERRED_HW_RENDER: c_uint = 56;
const ENV_GET_HW_RENDER_INTERFACE: c_uint = 41 | 0x10000;
const ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE: c_uint = 43 | 0x10000;
const ENV_SET_HW_SHARED_CONTEXT: c_uint = 44 | 0x10000;
const ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT: c_uint = 73 | 0x10000;
const ENV_GET_CLEAR_ALL_THREAD_WAITS_CB: c_uint = 3 | 0x800000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RequestApi {
    Gles { preferred_minor: c_uint, min_minor: c_uint },
    Vulkan,
}
#[derive(Clone, Copy)]
struct Request {
    api: RequestApi,
    reset: Option<Callback>,
    destroy: Option<Callback>,
    depth: bool,
    stencil: bool,
    bottom_left: bool,
}
static REQUEST: Mutex<Option<Request>> = Mutex::new(None);
static NEGOTIATION: Mutex<Option<vulkan::Negotiation>> = Mutex::new(None);
static CORE_ID: Mutex<String> = Mutex::new(String::new());
static FRAME: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static FBO: AtomicU32 = AtomicU32::new(0);
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static SHARED_CONTEXT: AtomicBool = AtomicBool::new(false);
static READ_BUFFER_OVERRIDES: AtomicU32 = AtomicU32::new(0);
pub fn read_buffer_overrides() -> u32 { READ_BUFFER_OVERRIDES.load(Ordering::Relaxed) }
pub(crate) fn clear_shutdown_requested() { SHUTDOWN_REQUESTED.store(false, Ordering::Release); }
pub(crate) fn shutdown_requested() -> bool { SHUTDOWN_REQUESTED.load(Ordering::Acquire) }
pub fn shared_context_requested() -> bool { SHARED_CONTEXT.load(Ordering::Relaxed) }

/// The player's EGL context generation: it moves on when Android replaced the GLSurfaceView's context under a running
/// game (`PlayerActivity` saw `onSurfaceCreated` again). GL and EGL names made in an earlier generation belong to a
/// context that is gone; nothing deletes or binds them in its replacement.
static EGL_GENERATION: AtomicU32 = AtomicU32::new(1);
/// The current EGL context generation (see [`egl_context_replaced`]).
pub fn egl_generation() -> u32 { EGL_GENERATION.load(Ordering::Acquire) }
/// Android replaced the player's EGL context: every GL or EGL object of the earlier one is left to the driver.
pub fn egl_context_replaced() { EGL_GENERATION.fetch_add(1, Ordering::AcqRel); }

/// Who may free what when a hardware-rendered core's frontend side goes. The three kinds of objects have separate
/// owners: GL names (textures, framebuffers, syncs) live in the frontend's GL context, EGL images in its EGL display,
/// and Vulkan objects in the core's own device, which outlives both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrontendCleanup {
    /// GL names may be deleted: the context that made them is the one current on this thread.
    pub gl: bool,
    /// EGL images may be destroyed: their display still belongs to the generation that made them.
    pub egl: bool,
}

impl FrontendCleanup {
    /// `made_in`: the [`egl_generation`] the objects were made in; `now`: the current one; `context_current`: a GL
    /// context is current on the dropping thread.
    pub(crate) fn decide(made_in: u32, now: u32, context_current: bool) -> Self {
        let same = made_in == now;
        Self { gl: same && context_current, egl: same }
    }
}

/// Determines `(preferred_minor, min_minor)` for a libretro GLES `SET_HW_RENDER` request.
///
/// - `kind == 2` (`OPENGLES2`): uses a GLES 3.0 context (backwards compatible with GLES 2).
/// - `kind == 4` (`OPENGLES3`): generic GLES 3 requests (`0.0` or `3.0`) prefer `3.2` with clean
///   fallback down to `3.0`. Explicit `3.1`/`3.2` requests (e.g. Azahar asking for `kind=4, 3.2`)
///   enforce `min_minor == minor` so they are never silently downgraded to `3.0`.
/// - `kind == 5` (`OPENGLES_VERSION`): requires exact `major == 3` and `minor <= 2` without silent downgrade.
pub(crate) fn gles_minor_bounds(kind: c_uint, major: c_uint, minor: c_uint) -> Option<(c_uint, c_uint)> {
    match kind {
        2 => Some((0, 0)),
        4 => {
            if major > 3 || (major == 3 && minor > 2) {
                return None;
            }
            if major == 3 && minor > 0 {
                Some((minor, minor))
            } else {
                Some((2, 0))
            }
        }
        5 if major == 3 && minor <= 2 => Some((minor, minor)),
        _ => None,
    }
}

/// Validates a GLES `SET_HW_RENDER` request and verifies real EGL support for any `min_minor > 0`
/// before acknowledging the request, so cores such as Dolphin (`OPENGLES_VERSION` 3.2 -> 3.1 -> 3.0)
/// and Azahar (explicit 3.2) only get `true` for versions EGL can actually create.
pub(crate) fn negotiate_gles_request(
    kind: c_uint,
    major: c_uint,
    minor: c_uint,
    mut supports_minor: impl FnMut(c_uint) -> bool,
) -> Option<(c_uint, c_uint)> {
    let (preferred, min) = gles_minor_bounds(kind, major, minor)?;
    if min > 0 && !supports_minor(min) {
        return None;
    }
    Some((preferred, min))
}

#[cfg(test)]
static GLES_MAX_MINOR_OVERRIDE: Mutex<Option<c_uint>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn set_gles_max_minor_override_for_test(max_minor: Option<c_uint>) {
    *GLES_MAX_MINOR_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = max_minor;
}

/// The turn of a test that uses this module's process-wide state (the request, the frame, the shared-context flag, the
/// EGL generation, the GLES and Vulkan overrides). It starts from a clean state and leaves one, also when it panics.
#[cfg(test)]
pub(crate) struct TestTurn(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
pub(crate) fn test_turn() -> TestTurn {
    static EGL_TEST: Mutex<()> = Mutex::new(());
    let turn = TestTurn(EGL_TEST.lock().unwrap_or_else(|e| e.into_inner()));
    clean_test_state();
    turn
}

#[cfg(test)]
fn clean_test_state() {
    set_gles_max_minor_override_for_test(None);
    vulkan::set_availability_override_for_test(None);
    vulkan::clear_failed_start_for_test();
    reset();
}

#[cfg(test)]
impl Drop for TestTurn {
    // Runs before the lock in it is let go.
    fn drop(&mut self) {
        clean_test_state();
    }
}

unsafe fn egl_supports_gles_minor(minor: c_uint) -> bool {
    #[cfg(test)]
    if let Some(max_minor) = *GLES_MAX_MINOR_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) {
        return minor <= max_minor;
    }
    let display = eglGetCurrentDisplay();
    let frontend = eglGetCurrentContext();
    let mut id = 0;
    let mut count = 0;
    let mut config = ptr::null_mut();
    if display.is_null()
        || frontend.is_null()
        || eglQueryContext(display, frontend, 0x3028, &mut id) == 0
        || eglChooseConfig(display, [0x3028, id, 0x3038].as_ptr(), &mut config, 1, &mut count) == 0
        || count != 1
    {
        let _ = eglGetError();
        return false;
    }
    let ctx = eglCreateContext(
        display,
        config,
        frontend,
        [0x3098, 3, 0x30fb, minor as i32, 0x3038].as_ptr(),
    );
    if ctx.is_null() {
        let _ = eglGetError();
        return false;
    }
    eglDestroyContext(display, ctx);
    true
}

/// Attempts GLES 3.x context creation from `preferred_minor` down to `min_minor`, returning the
/// created handle and the minor version that succeeded.
pub(crate) fn create_gles_with_fallback<T>(
    preferred_minor: c_uint,
    min_minor: c_uint,
    mut try_create: impl FnMut(c_uint) -> Option<T>,
) -> Option<(T, c_uint)> {
    let mut minor = preferred_minor.min(2);
    let floor = min_minor.min(minor);
    loop {
        if let Some(ctx) = try_create(minor) {
            return Some((ctx, minor));
        }
        if minor <= floor {
            return None;
        }
        minor -= 1;
    }
}

fn current_core_id() -> String {
    CORE_ID.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Records which core is currently loading so `RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER` only
/// advertises Vulkan to cores whose binary supports it.
pub fn core_loading(core_id: &str) {
    *CORE_ID.lock().unwrap_or_else(|e| e.into_inner()) = core_id.to_string();
}
#[link(name = "EGL")]
extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
    fn eglGetCurrentDisplay() -> *mut c_void;
    fn eglGetCurrentContext() -> *mut c_void;
    fn eglGetError() -> i32;
    fn eglGetCurrentSurface(which: i32) -> *mut c_void;
    fn eglQueryContext(display: *mut c_void, context: *mut c_void, attribute: i32, value: *mut i32) -> u32;
    fn eglChooseConfig(display: *mut c_void, attributes: *const i32, configs: *mut *mut c_void, count: i32, found: *mut i32) -> u32;
    fn eglCreateContext(display: *mut c_void, config: *mut c_void, share: *mut c_void, attributes: *const i32) -> *mut c_void;
    fn eglMakeCurrent(display: *mut c_void, draw: *mut c_void, read: *mut c_void, context: *mut c_void) -> u32;
    fn eglDestroyContext(display: *mut c_void, context: *mut c_void) -> u32;
}
unsafe extern "C" fn framebuffer() -> usize {
    FBO.load(Ordering::Relaxed) as usize
}
unsafe extern "C" fn proc_address(name: *const c_char) -> *const c_void {
    if name.is_null() {
        ptr::null()
    } else {
        eglGetProcAddress(name)
    }
}
unsafe extern "C" fn clear_waits(_: c_uint, _: *mut c_void) -> bool {
    true
}
pub fn reset() {
    *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *NEGOTIATION.lock().unwrap_or_else(|e| e.into_inner()) = None;
    CORE_ID.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *FRAME.lock().unwrap_or_else(|e| e.into_inner()) = None;
    FBO.store(0, Ordering::Relaxed);
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    SHARED_CONTEXT.store(false, Ordering::Relaxed);
    READ_BUFFER_OVERRIDES.store(0, Ordering::Relaxed);
}
pub fn video_refresh(data: *const c_void, width: c_uint, height: c_uint) -> bool {
    if data.is_null() {
        vulkan::on_video_refresh_dupe();
        return false;
    }
    if data as usize != usize::MAX {
        return false;
    }
    let _ = vulkan::on_video_refresh_hw(width, height);
    *FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Some((width, height));
    true
}
/// # Safety
/// `data` follows the libretro environment command's ABI.
pub unsafe fn environment(cmd: c_uint, data: *mut c_void) -> Option<bool> {
    Some(match cmd {
        7 => {
            SHUTDOWN_REQUESTED.store(true, Ordering::Release);
            true
        }
        ENV_SET_HW_RENDER => {
            if data.is_null() {
                return Some(false);
            }
            let cb = &mut *data.cast::<CallbackInfo>();
            let core_id = current_core_id();
            if cb.kind == vulkan::CONTEXT_VULKAN {
                if !vulkan::available_for(&core_id) {
                    eprintln!("SET_HW_RENDER rejected Vulkan for core={core_id} (Vulkan disabled)");
                    return Some(false);
                }
                cb.framebuffer = None;
                cb.proc_address = None;
                *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Request {
                    api: RequestApi::Vulkan,
                    reset: cb.reset,
                    destroy: cb.destroy,
                    depth: cb.depth,
                    stencil: cb.stencil,
                    // Vulkan images always use a top-left origin in libretro (matching RetroArch's Vulkan driver,
                    // which ignores bottom_left_origin; cores like Dolphin leave bottom_left_origin=true from GLES).
                    bottom_left: false,
                });
                return Some(true);
            }
            let Some((preferred_minor, min_minor)) =
                negotiate_gles_request(cb.kind, cb.major, cb.minor, |minor| egl_supports_gles_minor(minor))
            else {
                eprintln!(
                    "SET_HW_RENDER rejected for core={core_id}: kind={} major={} minor={}",
                    cb.kind, cb.major, cb.minor
                );
                return Some(false);
            };
            cb.framebuffer = Some(framebuffer);
            cb.proc_address = Some(proc_address);
            *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Request {
                api: RequestApi::Gles { preferred_minor, min_minor },
                reset: cb.reset,
                destroy: cb.destroy,
                depth: cb.depth,
                stencil: cb.stencil,
                bottom_left: cb.bottom_left,
            });
            true
        }
        ENV_GET_PREFERRED_HW_RENDER => {
            if data.is_null() {
                false
            } else {
                let core_id = current_core_id();
                *data.cast::<c_uint>() = vulkan::preferred_hw_render(vulkan::available_for(&core_id), &core_id, false);
                true
            }
        }
        ENV_GET_HW_RENDER_INTERFACE => vulkan::get_hw_render_interface(data),
        ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE => {
            let core_id = current_core_id();
            let Some(neg) = vulkan::parse_negotiation(data, vulkan::available_for(&core_id)) else {
                return Some(false);
            };
            *NEGOTIATION.lock().unwrap_or_else(|e| e.into_inner()) = Some(neg);
            true
        }
        ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT => {
            let core_id = current_core_id();
            vulkan::query_negotiation_support(data, vulkan::available_for(&core_id))
        }
        // The core always gets its own isolated EGL context whose GL state persists across frames.
        ENV_SET_HW_SHARED_CONTEXT => {
            SHARED_CONTEXT.store(true, Ordering::Relaxed);
            true
        }
        ENV_GET_CLEAR_ALL_THREAD_WAITS_CB => {
            if data.is_null() {
                false
            } else {
                *data.cast::<Option<unsafe extern "C" fn(c_uint, *mut c_void) -> bool>>() = Some(clear_waits);
                true
            }
        }
        _ => return None,
    })
}
fn shared_entry_points(resolve: impl Fn(*const c_char) -> *const c_void) -> bool {
    [
        c"glFenceSync",
        c"glClientWaitSync",
        c"glDeleteSync",
        c"glGenSamplers",
        c"glSamplerParameteri",
        c"glBindSampler",
        c"glDeleteSamplers",
    ].iter().all(|name| !resolve(name.as_ptr()).is_null())
}

fn has_wait_sync(resolve: impl Fn(*const c_char) -> *const c_void) -> bool {
    !resolve(c"glWaitSync".as_ptr()).is_null()
}

fn has_invalidate_framebuffer(resolve: impl Fn(*const c_char) -> *const c_void) -> bool {
    !resolve(c"glInvalidateFramebuffer".as_ptr()).is_null()
}

pub(crate) fn created_fence(result: Result<glow::Fence, String>) -> Option<glow::Fence> {
    // glow's native wrapper returns Ok even when the driver returns NULL.
    result.ok().filter(|fence| !fence.0.is_null())
}

type LastWord = Box<dyn FnOnce(bool) + Send>;

/// What the player still has to put on the card when the graphics are lost while the game starts (`until_it_shows`).
static LAST_WORD: Mutex<Option<LastWord>> = Mutex::new(None);

/// From before the core's graphics start until `it_shows`: a loss of them ends the process, and `last_word` runs before that.
/// It gets whether they were Vulkan's. Any thread may run it.
pub fn until_it_shows(last_word: impl FnOnce(bool) + Send + 'static) {
    *LAST_WORD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(last_word));
}

/// The game's first picture is there, or its start is over in another way.
pub fn it_shows() {
    *LAST_WORD.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn say_last_word(vulkan: bool) {
    let word = LAST_WORD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(word) = word {
        word(vulkan);
    }
}

type Put = std::sync::Arc<dyn Fn() + Send + Sync>;

/// What has to reach the card before this process may end ([`before_any_end`]).
static PUT: Mutex<Option<Put>> = Mutex::new(None);

/// For as long as a game is there: whatever ends the process here runs `put` first, on whatever thread that is. It must not call
/// into the core or its graphics.
pub fn before_any_end(put: impl Fn() + Send + Sync + 'static) {
    *PUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(put));
}

/// The game is gone and everything of it on the card.
pub fn nothing_left() {
    *PUT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What [`before_any_end`] was given, for an end that goes past this module.
pub fn put_on_card() {
    let put = PUT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(put) = put {
        put();
    }
}

/// This process ends at once: no exit handler, and no destructor of a core or its graphics.
pub fn end_process() -> ! {
    put_on_card();
    #[cfg(target_os = "android")]
    unsafe { libc::_exit(0) }
    #[cfg(not(target_os = "android"))]
    panic!("the player ends its process");
}

/// The core may have a worker inside its library and its GPU objects are gone.
/// End the separate :player process without running core or GL destructors.
/// The launcher can reopen the last successfully saved moment.
pub fn stop_lost_player() -> ! {
    let error = unsafe { eglGetError() };
    eprintln!("Player EGL context is unavailable ({error:#x})");
    say_last_word(false);
    put_on_card();
    #[cfg(target_os = "android")]
    unsafe { libc::_exit(0) }
    #[cfg(not(target_os = "android"))]
    panic!("Player EGL context is unavailable ({error:#x})");
}

/// The same end when the core's Vulkan device is lost (or a frame fence hangs): nothing it submitted can be trusted to
/// finish, so neither the core nor its GPU objects are torn down.
pub fn stop_lost_vulkan_device() -> ! {
    eprintln!("Player Vulkan device is lost");
    say_last_word(true);
    put_on_card();
    #[cfg(target_os = "android")]
    unsafe { libc::_exit(0) }
    #[cfg(not(target_os = "android"))]
    panic!("Player Vulkan device is lost");
}

/// The core asked for Vulkan (`SET_HW_RENDER`) during its load.
pub fn vulkan_requested() -> bool {
    matches!(*REQUEST.lock().unwrap_or_else(|e| e.into_inner()), Some(Request { api: RequestApi::Vulkan, .. }))
}

/// Clamps high-ceiling `max_width`/`max_height` (e.g. Azahar reporting 10x max_height = 4800 while rendering 800x960)
/// to 4096 whenever the base geometry fits inside 4096, keeping GLES FBOs within safe limits while preserving upscaled
/// max sizes for cores that render up to `max_width x max_height`.
pub fn initial_dimensions(base_w: u32, base_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    (max_w.min(4096).max(base_w).max(1), max_h.min(4096).max(base_h).max(1))
}

#[cfg(test)]
pub(crate) fn requested_bottom_left() -> Option<bool> {
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).map(|r| r.bottom_left)
}

/// How one start of a core went (`start_with_gles_fallback`).
pub enum Start<T> {
    Ready(T),
    /// The core loaded with Vulkan, but its renderer could not be built. The attempt's core is already torn down.
    VulkanFailed(String),
    Failed(StartError),
}

/// Starts a core; when Vulkan passed the probe but the core's real Vulkan start fails, starts a fresh instance of the
/// core exactly once more with Vulkan switched off for this process, so it negotiates OpenGL ES instead of not starting.
/// A core that is still loaded with a thread at work (`StartError::Abandoned`) can't be started again in this process.
pub fn start_with_gles_fallback<T>(mut start: impl FnMut() -> Start<T>) -> Result<T, StartError> {
    match start() {
        Start::Ready(started) => Ok(started),
        Start::Failed(error) => Err(error),
        Start::VulkanFailed(error) => {
            let core_id = current_core_id();
            eprintln!("Vulkan start failed for core={core_id} ({error}); starting the core again on OpenGL ES");
            vulkan::disable_after_failed_start_for(&core_id);
            match start() {
                Start::Ready(started) => Ok(started),
                Start::Failed(gone @ StartError::Abandoned { .. }) => Err(gone),
                Start::VulkanFailed(again) => Err(format!("{error}; OpenGL ES start: {again}").into()),
                Start::Failed(again) => Err(format!("{error}; OpenGL ES start: {}", again.line()).into()),
            }
        }
    }
}

/// Loads a core and builds its renderer. If Vulkan was requested and either `load` (`retro_load_game`) or `init`
/// (Vulkan context creation / `context_reset`) fails, tears down that attempt, disables Vulkan for this process, and
/// retries once on OpenGL ES.
pub fn start_core_with_gles_fallback<C, S>(
    mut load: impl FnMut() -> Result<C, StartError>,
    mut init: impl FnMut(C) -> Result<S, StartError>,
) -> Result<S, StartError> {
    start_with_gles_fallback(|| {
        let core = match load() {
            Ok(core) => core,
            Err(StartError::Failed(error)) if vulkan_requested() => return Start::VulkanFailed(error),
            Err(error) => return Start::Failed(error),
        };
        let vulkan = vulkan_requested();
        match init(core) {
            Ok(session) => Start::Ready(session),
            Err(StartError::Failed(error)) if vulkan => Start::VulkanFailed(error),
            Err(error) => Start::Failed(error),
        }
    })
}

/// The texture is owned by this core session and shared with the Activity's GLES context.
#[derive(Clone, Copy)]
pub struct Picture {
    pub texture: glow::Texture,
    pub size: (u32, u32),
    pub bottom_left: bool,
    pub texture_size: (u32, u32),
    serial: u64,
}

#[derive(Clone, Copy)]
struct Crop {
    texture: glow::Texture,
    size: (u32, u32),
    serial: u64,
}

const MAX_FRAMEBUFFER_SIZE: u32 = 4096;

unsafe fn query_max_framebuffer_size(gl: &glow::Context, has_depth_or_stencil: bool) -> u32 {
    let mut limit = MAX_FRAMEBUFFER_SIZE;
    let max_tex = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE);
    if max_tex > 0 {
        limit = limit.min(max_tex as u32);
    }
    if has_depth_or_stencil {
        let max_rb = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE);
        if max_rb > 0 {
            limit = limit.min(max_rb as u32);
        }
    }
    limit.max(1)
}

unsafe fn clear_gl_errors(gl: &glow::Context) {
    for _ in 0..16 {
        match gl.get_error() {
            glow::NO_ERROR => break,
            glow::CONTEXT_LOST => stop_lost_player(),
            _ => {}
        }
    }
}

fn non_zero_gl_id(value: i32) -> Option<std::num::NonZeroU32> {
    u32::try_from(value).ok().and_then(std::num::NonZeroU32::new)
}

/// All methods are called on the Activity's EGL thread. The core may retain arbitrary GL state (GLES)
/// or submit Vulkan work into the bridge (Vulkan).
pub struct HwContext(Backend);

enum Backend {
    Gles(Box<GlesContext>),
    Vulkan(Box<vulkan::VulkanContext>),
}

struct ColorSlot {
    texture: glow::Texture,
    /// Dedicated FBO for readback or mipmap cropping when this slot is published (not bound on `self.fbo`).
    fbo: Option<glow::Framebuffer>,
    size: Cell<(u32, u32)>,
}

/// GPU-side cross-context fence and ping-pong attachment state for GLES 3 shared rendering.
/// Uses server-side `glWaitSync` (zero CPU stall) when GLES 3 exposes `glWaitSync`, falling back
/// cleanly to bounded `glClientWaitSync` when absent, and discards transient depth/stencil tiles via
/// `glInvalidateFramebuffer` on tile-based mobile GPUs (Adreno/Mali).
pub(crate) struct GlesSync {
    produced: Cell<Option<glow::Fence>>,
    slot_sampled: [Cell<Option<glow::Fence>>; 2],
    crop_sampled: Cell<Option<glow::Fence>>,
    render_slot: Cell<usize>,
    published_slot: Cell<usize>,
    sampled_crop: Cell<bool>,
    shared: Cell<bool>,
    has_wait_sync: bool,
    has_invalidate_framebuffer: bool,
}

impl GlesSync {
    pub(crate) fn new(shared: bool, has_wait_sync: bool, has_invalidate_framebuffer: bool) -> Self {
        Self {
            produced: Cell::new(None),
            slot_sampled: [const { Cell::new(None) }; 2],
            crop_sampled: Cell::new(None),
            render_slot: Cell::new(0),
            published_slot: Cell::new(0),
            sampled_crop: Cell::new(false),
            shared: Cell::new(shared),
            has_wait_sync,
            has_invalidate_framebuffer,
        }
    }

    pub(crate) fn shared(&self) -> bool {
        self.shared.get()
    }

    pub(crate) fn render_slot(&self) -> usize {
        self.render_slot.get()
    }

    unsafe fn fence_into(&self, gl: &glow::Context, pending: &Cell<Option<glow::Fence>>) {
        if let Some(old) = pending.take() {
            gl.delete_sync(old);
        }
        match created_fence(gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)) {
            Some(fence) => {
                // Flush the producer context so the fence is visible in the GPU command stream
                // before the consumer context executes `glWaitSync`.
                gl.flush();
                pending.set(Some(fence));
            }
            None => self.finish_for_readback(gl),
        }
    }

    /// Consumes a cross-context fence in the consumer context: GPU-side `glWaitSync` when available
    /// (zero CPU stall), otherwise bounded `glClientWaitSync` fallback.
    unsafe fn consume_fence(&self, gl: &glow::Context, pending: &Cell<Option<glow::Fence>>) {
        let Some(fence) = pending.take() else { return };
        if self.has_wait_sync {
            gl.wait_sync(fence, 0, glow::TIMEOUT_IGNORED);
            gl.delete_sync(fence);
        } else {
            self.complete_blocking_fence(gl, fence);
        }
    }

    unsafe fn complete_blocking(&self, gl: &glow::Context, pending: &Cell<Option<glow::Fence>>) {
        let Some(fence) = pending.take() else { return };
        self.complete_blocking_fence(gl, fence);
    }

    unsafe fn complete_blocking_fence(&self, gl: &glow::Context, fence: glow::Fence) {
        let budget = 250_000_000;
        let mut wait = gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, budget);
        if wait == glow::TIMEOUT_EXPIRED {
            self.shared.set(false);
            eprintln!("Player EGL fence exceeded its frame budget; using CPU capture");
            // Give the pending work one last bounded chance before any
            // readback or drawing can touch the same texture.
            wait = gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, budget);
        }
        gl.delete_sync(fence);
        match wait {
            glow::ALREADY_SIGNALED | glow::CONDITION_SATISFIED => (),
            glow::WAIT_FAILED => self.finish_for_readback(gl),
            _ => {
                eprintln!("Player EGL frame fence still did not signal ({wait:#x})");
                stop_lost_player();
            }
        }
    }

    unsafe fn finish_for_readback(&self, gl: &glow::Context) {
        self.shared.set(false);
        gl.finish();
        if gl.get_error() == glow::CONTEXT_LOST {
            stop_lost_player();
        }
        eprintln!("Player EGL sync is unavailable; using CPU capture");
    }

    /// Finishes the core's render pass in the core context: discards depth/stencil tiles, flushes
    /// a producer fence for the just-rendered slot, and swaps `fbo`'s `COLOR_ATTACHMENT0` to the
    /// ping-pong spare texture (zero copy) before queuing the spare slot's GPU-side sampled fence.
    /// Returns the published slot index whose texture holds the completed frame.
    pub(crate) unsafe fn finish_core_frame(
        &self,
        gl: &glow::Context,
        fbo: glow::Framebuffer,
        depth: bool,
        stencil: bool,
        prepare_next: impl FnOnce(usize) -> Option<glow::Texture>,
    ) -> usize {
        let published = self.render_slot.get();
        let old_draw_fbo = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
        let mut bound_fbo = old_draw_fbo == fbo.0.get() as i32;

        // 1. Invalidate depth/stencil BEFORE flushing or changing FBO attachments so TBDR GPUs discard
        //    the tile buffers instead of storing them to RAM.
        if self.has_invalidate_framebuffer && (depth || stencil) {
            if !bound_fbo {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
                bound_fbo = true;
            }
            if stencil {
                gl.invalidate_framebuffer(glow::DRAW_FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]);
            } else {
                gl.invalidate_framebuffer(glow::DRAW_FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT]);
            }
        }

        if self.shared.get() {
            // 2. Signal the completed color buffer before touching the next render slot.
            self.fence_into(gl, &self.produced);
            if self.shared.get() {
                let next = published ^ 1;
                if let Some(next_texture) = prepare_next(next) {
                    if !bound_fbo {
                        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
                        bound_fbo = true;
                    }
                    // 3. Zero-copy ping-pong: attach the spare texture to `self.fbo` for the next core frame.
                    gl.framebuffer_texture_2d(
                        glow::DRAW_FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(next_texture),
                        0,
                    );
                    self.render_slot.set(next);
                    self.published_slot.set(published);
                    self.sampled_crop.set(false);
                    // 4. Synchronize GPU writes to `next` after the frontend finished sampling it (zero CPU stall).
                    self.consume_fence(gl, &self.slot_sampled[next]);
                } else {
                    self.shared.set(false);
                    eprintln!("Player shared GLES ping-pong slot unavailable; using CPU capture");
                }
            }
        }

        if bound_fbo && old_draw_fbo != fbo.0.get() as i32 {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, non_zero_gl_id(old_draw_fbo).map(glow::NativeFramebuffer));
        }
        published
    }

    /// Called after the frontend EGL context becomes current to wait GPU-side for the latest frame.
    pub(crate) unsafe fn on_frontend_current(&self, gl: &glow::Context) {
        self.consume_fence(gl, &self.produced);
    }

    /// Called after the core EGL context becomes current to wait GPU-side if the active slot has a pending fence.
    pub(crate) unsafe fn on_core_current(&self, gl: &glow::Context) {
        self.consume_fence(gl, &self.slot_sampled[self.render_slot.get()]);
    }

    /// Records that the frontend will sample the mipmap crop texture on this frame (including cache hits).
    pub(crate) fn note_crop_sampled(&self) {
        self.sampled_crop.set(true);
    }

    /// Called in the frontend EGL context immediately after sampling the published texture.
    pub(crate) unsafe fn on_after_sampling(&self, gl: &glow::Context) {
        if self.shared.get() {
            if self.sampled_crop.replace(false) {
                self.fence_into(gl, &self.crop_sampled);
            } else {
                self.fence_into(gl, &self.slot_sampled[self.published_slot.get()]);
            }
        } else {
            self.finish_for_readback(gl);
        }
    }

    /// Waits GPU-side before overwriting the mipmap crop texture in the core context.
    pub(crate) unsafe fn before_crop_write(&self, gl: &glow::Context) {
        self.consume_fence(gl, &self.crop_sampled);
    }

    /// Publishes a freshly populated mipmap crop texture to the frontend context.
    pub(crate) unsafe fn after_crop_write(&self, gl: &glow::Context) {
        self.fence_into(gl, &self.produced);
        self.sampled_crop.set(true);
    }

    /// Waits on pending GPU work before reallocating texture storage on a rare resize.
    unsafe fn drain_for_resize(&self, gl: &glow::Context) {
        self.complete_blocking(gl, &self.produced);
        self.complete_blocking(gl, &self.slot_sampled[0]);
        self.complete_blocking(gl, &self.slot_sampled[1]);
        self.complete_blocking(gl, &self.crop_sampled);
    }

    unsafe fn delete_all_fences(&self, gl: &glow::Context) {
        for cell in [&self.produced, &self.slot_sampled[0], &self.slot_sampled[1], &self.crop_sampled] {
            if let Some(fence) = cell.take() {
                gl.delete_sync(fence);
            }
        }
    }
}

struct GlesContext {
    display: *mut c_void,
    frontend: *mut c_void,
    detached_cleanup: Cell<bool>,
    core: *mut c_void,
    draw: Cell<*mut c_void>,
    read: Cell<*mut c_void>,
    gl: glow::Context,
    fbo: glow::Framebuffer,
    slots: [Option<ColorSlot>; 2],
    sync: GlesSync,
    cropped: Cell<Option<Crop>>,
    serial: Cell<u64>,
    captures: Cell<u64>,
    depth: Option<glow::Renderbuffer>,
    request: Request,
    actual_minor: c_uint,
    size: Cell<(u32, u32)>,
    broken: Cell<bool>,
    max_size: u32,
    oversize_logged: Cell<(u32, u32)>,
    initialized: bool,
}

impl HwContext {
    #[cfg(all(test, not(target_os = "android")))]
    pub(crate) fn for_test(width: u32, height: u32, bottom_left: bool) -> Self {
        reset();
        let mut cb = CallbackInfo {
            kind: 4, reset: None, framebuffer: None, proc_address: None,
            depth: true, stencil: false, bottom_left, major: 3, minor: 0,
            cache: false, destroy: None, debug: false,
        };
        assert_eq!(unsafe { environment(14, (&mut cb as *mut CallbackInfo).cast()) }, Some(true));
        Self::create(width, height, FirstContext::for_test()).unwrap().unwrap()
    }

    pub fn renderer_label(&self) -> &'static str {
        match &self.0 {
            Backend::Gles(g) => match g.actual_minor {
                2 => "GLES 3.2 (isolated EGL context)",
                1 => "GLES 3.1 (isolated EGL context)",
                _ => "GLES 3.0 (isolated EGL context)",
            },
            Backend::Vulkan(v) => v.renderer_label(),
        }
    }

    pub fn gles_minor(&self) -> Option<u32> {
        match &self.0 {
            Backend::Gles(g) => Some(g.actual_minor),
            Backend::Vulkan(_) => None,
        }
    }

    pub fn use_cpu_capture(&self) {
        match &self.0 {
            Backend::Gles(g) => g.use_cpu_capture(),
            Backend::Vulkan(v) => v.use_cpu_capture(),
        }
    }

    /// The renderer the core asked for while it loaded; None for one that draws itself. `first`: the right to its first
    /// `context_reset`. After an error a core with a thread of its own is left as it is, with all that was made for it.
    pub fn create(width: u32, height: u32, first: FirstContext) -> Result<Option<Self>, String> {
        let Some(request) = *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) else {
            return Ok(None);
        };
        let (width, height) = (width.max(1), height.max(1));
        match request.api {
            RequestApi::Vulkan => {
                // Vulkan allocates per-frame AHB/staging buffers for actual delivered dimensions, not max_width x max_height.
                // High-ceiling cores (e.g. Azahar reporting 10x max_height = 4800 while rendering 800x960) must not be rejected here.
                if !vulkan::frame_within_budget(width, height) {
                    return Err(format!(
                        "Core Vulkan framebuffer exceeds pixel budget ({width}x{height}, max edge {}, max pixels {})",
                        vulkan::MAX_FRAME_EDGE,
                        vulkan::MAX_FRAME_PIXELS,
                    ));
                }
                let negotiation = *NEGOTIATION.lock().unwrap_or_else(|e| e.into_inner());
                let vk = vulkan::VulkanContext::create(
                    request.bottom_left,
                    request.reset,
                    request.destroy,
                    negotiation,
                    first,
                )?;
                Ok(Some(Self(Backend::Vulkan(Box::new(vk)))))
            }
            RequestApi::Gles { preferred_minor, min_minor } => {
                if width > MAX_FRAMEBUFFER_SIZE || height > MAX_FRAMEBUFFER_SIZE {
                    return Err(format!("Core GLES framebuffer exceeds {MAX_FRAMEBUFFER_SIZE} pixels ({width}x{height})"));
                }
                let gles = GlesContext::create(width, height, preferred_minor, min_minor, request, first)?;
                Ok(Some(Self(Backend::Gles(Box::new(gles)))))
            }
        }
    }

    pub fn try_core_current(&self) -> bool {
        match &self.0 {
            Backend::Gles(g) => g.try_core_current(),
            Backend::Vulkan(v) => {
                if v.device_lost() {
                    stop_lost_vulkan_device();
                }
                v.wait_next_slot_sampled();
                true
            }
        }
    }

    pub fn core_current(&self) {
        match &self.0 {
            Backend::Gles(g) => g.core_current(),
            Backend::Vulkan(v) => {
                if v.device_lost() {
                    stop_lost_vulkan_device();
                }
                v.wait_next_slot_sampled();
            }
        }
    }

    pub fn activate_for_cleanup(&self) -> bool {
        match &self.0 {
            Backend::Gles(g) => g.activate_for_cleanup(),
            Backend::Vulkan(v) => !v.device_lost(),
        }
    }

    pub fn frontend_current(&self) {
        if let Backend::Gles(g) = &self.0 {
            g.frontend_current();
        }
    }

    pub fn shared(&self) -> bool {
        match &self.0 {
            Backend::Gles(g) => g.shared(),
            Backend::Vulkan(v) => v.shared(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match &self.0 {
            Backend::Gles(g) => g.size(),
            Backend::Vulkan(_) => (0, 0),
        }
    }

    pub fn is_broken(&self) -> bool {
        match &self.0 {
            Backend::Gles(g) => g.is_broken(),
            Backend::Vulkan(v) => v.device_lost(),
        }
    }

    pub fn fbo(&self) -> Option<glow::Framebuffer> {
        match &self.0 {
            Backend::Gles(g) => g.fbo(),
            Backend::Vulkan(_) => None,
        }
    }

    /// Grow the core's GLES framebuffer attachments to hold frames up to `width`x`height`.
    /// Vulkan allocates per-frame targets on demand and needs no upfront FBO resize.
    pub fn resize(&self, width: u32, height: u32) -> Result<(), String> {
        match &self.0 {
            Backend::Gles(g) => g.resize(width, height),
            Backend::Vulkan(_) => Ok(()),
        }
    }

    #[cfg(test)]
    pub fn resize_with_allocator(
        &self,
        width: u32,
        height: u32,
        allocate: impl FnMut((u32, u32)) -> Result<(), String>,
    ) -> Result<(), String> {
        match &self.0 {
            Backend::Gles(g) => g.resize_with_allocator(width, height, allocate),
            Backend::Vulkan(_) => Ok(()),
        }
    }

    #[cfg(test)]
    pub unsafe fn allocate_storage_for_test(&self, size: (u32, u32)) -> Result<(), String> {
        match &self.0 {
            Backend::Gles(g) => g.allocate_storage_for_test(size),
            Backend::Vulkan(_) => Ok(()),
        }
    }

    pub fn picture(&self) -> Option<Picture> {
        match &self.0 {
            Backend::Gles(g) => g.picture(),
            Backend::Vulkan(v) => {
                if v.device_lost() {
                    stop_lost_vulkan_device();
                }
                let size = FRAME.lock().unwrap_or_else(|e| e.into_inner()).take()?;
                let pic = v.picture(size);
                if v.device_lost() {
                    stop_lost_vulkan_device();
                }
                pic
            }
        }
    }

    pub fn picture_for_mipmaps(&self, picture: Picture) -> Option<Picture> {
        match &self.0 {
            Backend::Gles(g) => g.picture_for_mipmaps(picture),
            Backend::Vulkan(v) => v.picture_for_mipmaps(picture),
        }
    }

    pub fn after_sampling(&self) {
        match &self.0 {
            Backend::Gles(g) => g.after_sampling(),
            Backend::Vulkan(v) => v.after_sampling(),
        }
    }

    pub fn captures(&self) -> u64 {
        match &self.0 {
            Backend::Gles(g) => g.captures(),
            Backend::Vulkan(v) => v.captures(),
        }
    }

    pub fn capture(&self, picture: Picture) -> crate::libretro::Frame {
        match &self.0 {
            Backend::Gles(g) => g.capture(picture),
            Backend::Vulkan(v) => v.capture(picture),
        }
    }

    pub fn destroy_callback(&mut self) {
        match &mut self.0 {
            Backend::Gles(g) => g.destroy_callback(),
            Backend::Vulkan(v) => v.destroy_callback(),
        }
    }
}

impl GlesContext {
    fn use_cpu_capture(&self) {
        self.sync.shared.set(false);
    }

    fn create(width: u32, height: u32, preferred_minor: c_uint, min_minor: c_uint, request: Request, first: FirstContext) -> Result<Self, String> {
        unsafe {
            let display = eglGetCurrentDisplay();
            let frontend = eglGetCurrentContext();
            let (draw, read) = (eglGetCurrentSurface(0x3059), eglGetCurrentSurface(0x305a));
            let mut id = 0;
            let mut count = 0;
            let mut config = ptr::null_mut();
            if display.is_null()
                || frontend.is_null()
                || eglQueryContext(display, frontend, 0x3028, &mut id) == 0
                || eglChooseConfig(display, [0x3028, id, 0x3038].as_ptr(), &mut config, 1, &mut count) == 0
                || count != 1
            {
                return Err("Cannot find the Activity EGL config".into());
            }
            let Some((core, actual_minor)) = create_gles_with_fallback(preferred_minor, min_minor, |minor| {
                let ctx = eglCreateContext(display, config, frontend, [0x3098, 3, 0x30fb, minor as i32, 0x3038].as_ptr());
                (!ctx.is_null()).then_some(ctx)
            }) else {
                return Err(format!("{} 3.{}", crate::i18n::tr("This core needs OpenGL ES"), min_minor));
            };
            if eglMakeCurrent(display, draw, read, core) == 0 {
                eglDestroyContext(display, core);
                return Err("Cannot activate core EGL context".into());
            }
            let gl = glow::Context::from_loader_function_cstr(|n| eglGetProcAddress(n.as_ptr()));
            let wait_sync = has_wait_sync(|name| eglGetProcAddress(name));
            let invalidate_fb = has_invalidate_framebuffer(|name| eglGetProcAddress(name));
            // Once the EGL context exists, hold it in an owner before allocating GL objects.
            let allocation = (|| -> Result<_, String> {
                let max_size = query_max_framebuffer_size(&gl, request.depth || request.stencil);
                if width > max_size || height > max_size {
                    return Err(format!("Core framebuffer exceeds {max_size} pixels"));
                }
                let fbo = gl.create_framebuffer()?;
                let allocate_color = || -> Result<glow::Texture, String> {
                    let color = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(color));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width as i32, height as i32, 0,
                        glow::RGBA, glow::UNSIGNED_BYTE, None,
                    );
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    if gl.get_error() != glow::NO_ERROR {
                        gl.delete_texture(color);
                        return Err("Cannot allocate a GLES game texture".into());
                    }
                    Ok(color)
                };
                let attach_read_fbo = |texture: glow::Texture| -> Option<glow::Framebuffer> {
                    let read_fbo = gl.create_framebuffer().ok()?;
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(read_fbo));
                    gl.framebuffer_texture_2d(
                        glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0,
                    );
                    if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                        gl.delete_framebuffer(read_fbo);
                        return None;
                    }
                    Some(read_fbo)
                };
                let slot0_tex = allocate_color()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(slot0_tex), 0);
                let depth = if request.depth || request.stencil {
                    let d = gl.create_renderbuffer()?;
                    gl.bind_renderbuffer(glow::RENDERBUFFER, Some(d));
                    let (format, attachment) = if request.stencil {
                        (glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT)
                    } else {
                        (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)
                    };
                    gl.renderbuffer_storage(glow::RENDERBUFFER, format, width as i32, height as i32);
                    gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, attachment, glow::RENDERBUFFER, Some(d));
                    Some(d)
                } else {
                    None
                };
                if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                    return Err("Incomplete core framebuffer".into());
                }
                // Double-buffered ping-pong color attachments on the same FBO handle: the published slot
                // stays intact for frontend sampling and duplicate frames with zero texture copy.
                let mut slot0_fbo = None;
                let mut slot1 = None;
                if shared_entry_points(|name| eglGetProcAddress(name)) {
                    if let Some(fbo0) = attach_read_fbo(slot0_tex) {
                        if let Ok(tex1) = allocate_color() {
                            if let Some(fbo1) = attach_read_fbo(tex1) {
                                slot0_fbo = Some(fbo0);
                                slot1 = Some(ColorSlot {
                                    texture: tex1,
                                    fbo: Some(fbo1),
                                    size: Cell::new((width, height)),
                                });
                            } else {
                                gl.delete_texture(tex1);
                                gl.delete_framebuffer(fbo0);
                            }
                        } else {
                            gl.delete_framebuffer(fbo0);
                        }
                    }
                }
                let slot0 = ColorSlot {
                    texture: slot0_tex,
                    fbo: slot0_fbo,
                    size: Cell::new((width, height)),
                };
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.bind_texture(glow::TEXTURE_2D, Some(slot0_tex));
                Ok((fbo, [Some(slot0), slot1], depth, max_size))
            })();
            let (fbo, slots, depth, max_size) = match allocation {
                Ok(v) => v,
                Err(e) => {
                    eglMakeCurrent(display, draw, read, frontend);
                    eglDestroyContext(display, core);
                    return Err(e);
                }
            };
            let shared = slots[1].is_some();
            let mut result = Self {
                display,
                frontend,
                detached_cleanup: Cell::new(false),
                core,
                draw: Cell::new(draw),
                read: Cell::new(read),
                gl,
                fbo,
                slots,
                sync: GlesSync::new(shared, wait_sync, invalidate_fb),
                cropped: Cell::new(None),
                serial: Cell::new(0),
                captures: Cell::new(0),
                depth,
                request,
                actual_minor,
                size: Cell::new((width, height)),
                broken: Cell::new(false),
                max_size,
                oversize_logged: Cell::new((0, 0)),
                initialized: false,
            };
            FBO.store(fbo.0.get(), Ordering::Relaxed);
            let watched = first.watched();
            let started = first.start(|| {
                if let Some(reset) = request.reset {
                    reset();
                }
            });
            if let Err(e) = started {
                if watched {
                    std::mem::forget(result);
                }
                return Err(e.to_string());
            }
            result.initialized = true;
            result.frontend_current();
            eprintln!(
                "Android core GLES 3.{actual_minor} framebuffer: {width}x{height} (shared_context={}, wait_sync={wait_sync}, invalidate={invalidate_fb})",
                shared_context_requested(),
            );
            Ok(result)
        }
    }
    /// EGL may replace the window surface without replacing the share group.
    /// A different frontend context is a new session, even on the same thread.
    pub fn try_core_current(&self) -> bool {
        unsafe {
            let current = eglGetCurrentContext();
            if current == self.core {
                self.sync.on_core_current(&self.gl);
                return true;
            }
            if current != self.frontend {
                return false;
            }
            let (draw, read) = (eglGetCurrentSurface(0x3059), eglGetCurrentSurface(0x305a));
            if eglMakeCurrent(self.display, draw, read, self.core) == 0 {
                return false;
            }
            self.draw.set(draw);
            self.read.set(read);
            self.sync.on_core_current(&self.gl);
            true
        }
    }

    pub fn core_current(&self) {
        if !self.try_core_current() {
            stop_lost_player();
        }
    }

    /// GLSurfaceView can release its window before dropping the player thread.
    /// Finish normal core cleanup using the old context without its window if
    /// the driver still owns that context.
    pub fn activate_for_cleanup(&self) -> bool {
        if self.try_core_current() {
            return true;
        }
        unsafe {
            if !eglGetCurrentContext().is_null() || eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), self.core) == 0 {
                return false;
            }
            self.detached_cleanup.set(true);
            self.sync.on_core_current(&self.gl);
        }
        true
    }

    pub fn frontend_current(&self) {
        unsafe {
            let current = eglGetCurrentContext();
            if current == self.frontend {
                self.sync.on_frontend_current(&self.gl);
                return;
            }
            if current != self.core {
                return;
            }
            if eglMakeCurrent(self.display, self.draw.get(), self.read.get(), self.frontend) == 0 {
                stop_lost_player();
            }
            self.sync.on_frontend_current(&self.gl);
        }
    }

    pub fn shared(&self) -> bool {
        self.sync.shared()
    }

    pub fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    pub fn is_broken(&self) -> bool {
        self.broken.get()
    }

    pub fn fbo(&self) -> Option<glow::Framebuffer> {
        (!self.broken.get()).then_some(self.fbo)
    }

    fn mark_broken(&self) {
        self.broken.set(true);
        self.size.set((0, 0));
        if let Some(mut crop) = self.cropped.get() {
            crop.size = (0, 0);
            crop.serial = 0;
            self.cropped.set(Some(crop));
        }
        FBO.store(0, Ordering::Relaxed);
    }

    /// Grow the core's framebuffer attachments to hold frames up to `width`x`height`
    /// while keeping the FBO handle unchanged and preserving the core's GL bindings.
    pub fn resize(&self, width: u32, height: u32) -> Result<(), String> {
        self.resize_with(width, height, |size| unsafe { self.allocate_storage(size) })
    }

    #[cfg(test)]
    pub fn resize_with_allocator(
        &self,
        width: u32,
        height: u32,
        allocate: impl FnMut((u32, u32)) -> Result<(), String>,
    ) -> Result<(), String> {
        self.resize_with(width, height, allocate)
    }

    fn resize_with(
        &self,
        width: u32,
        height: u32,
        mut allocate: impl FnMut((u32, u32)) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.broken.get() {
            return Err("GLES core framebuffer is invalid after failed resize".into());
        }
        if width > self.max_size || height > self.max_size {
            return Err(format!("Core framebuffer {width}x{height} exceeds {} pixels", self.max_size));
        }
        if width == 0 || height == 0 {
            return Ok(());
        }
        let current = self.size.get();
        let target = (current.0.max(width), current.1.max(height));
        if target == current {
            return Ok(());
        }
        let was_frontend = unsafe { eglGetCurrentContext() == self.frontend };
        self.core_current();
        unsafe { self.sync.drain_for_resize(&self.gl) };
        let result = allocate(target);
        match result {
            Ok(()) => {
                if let Some(mut crop) = self.cropped.get() {
                    crop.size = (0, 0);
                    crop.serial = 0;
                    self.cropped.set(Some(crop));
                }
                self.size.set(target);
                eprintln!("Android core GLES 3 framebuffer resized: {}x{}", target.0, target.1);
                if was_frontend {
                    self.frontend_current();
                }
                Ok(())
            }
            Err(error) => {
                let out = match allocate(current) {
                    Ok(()) => Err(error),
                    Err(rollback_error) => {
                        self.mark_broken();
                        Err(format!(
                            "{error}; rollback to {}x{} failed: {rollback_error}",
                            current.0, current.1
                        ))
                    }
                };
                if was_frontend {
                    self.frontend_current();
                }
                out
            }
        }
    }

    #[cfg(test)]
    pub unsafe fn allocate_storage_for_test(&self, size: (u32, u32)) -> Result<(), String> {
        self.allocate_storage(size)
    }

    unsafe fn allocate_storage(&self, (width, height): (u32, u32)) -> Result<(), String> {
        let slot = self.slots[self.sync.render_slot()]
            .as_ref()
            .ok_or_else(|| "Missing active GLES color slot".to_string())?;
        let gl = &self.gl;
        let old_tex = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
        let old_pbo = gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING);
        let old_rb = self.depth.map(|_| gl.get_parameter_i32(glow::RENDERBUFFER_BINDING));
        let old_draw_fbo = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
        let old_read_fbo = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);

        clear_gl_errors(gl);

        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, Some(slot.texture));
        gl.tex_image_2d(
            glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width as i32, height as i32, 0,
            glow::RGBA, glow::UNSIGNED_BYTE, None,
        );
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(slot.texture), 0,
        );
        if let Some(d) = self.depth {
            let (format, attachment) = if self.request.stencil {
                (glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT)
            } else {
                (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)
            };
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(d));
            gl.renderbuffer_storage(glow::RENDERBUFFER, format, width as i32, height as i32);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, attachment, glow::RENDERBUFFER, Some(d));
        }
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        let error = gl.get_error();

        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, non_zero_gl_id(old_draw_fbo).map(glow::NativeFramebuffer));
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, non_zero_gl_id(old_read_fbo).map(glow::NativeFramebuffer));
        if let Some(rb) = old_rb {
            gl.bind_renderbuffer(glow::RENDERBUFFER, non_zero_gl_id(rb).map(glow::NativeRenderbuffer));
        }
        gl.bind_texture(glow::TEXTURE_2D, non_zero_gl_id(old_tex).map(glow::NativeTexture));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, non_zero_gl_id(old_pbo).map(glow::NativeBuffer));

        if error == glow::CONTEXT_LOST {
            stop_lost_player();
        }
        if error != glow::NO_ERROR {
            clear_gl_errors(gl);
            return Err(format!("Cannot resize GLES core framebuffer ({error:#x})"));
        }
        if status != glow::FRAMEBUFFER_COMPLETE {
            return Err(format!("Incomplete resized core framebuffer ({status:#x})"));
        }
        slot.size.set((width, height));
        Ok(())
    }

    unsafe fn resize_slot(&self, index: usize, (width, height): (u32, u32)) -> bool {
        let Some(slot) = self.slots[index].as_ref() else { return false };
        let Some(read_fbo) = slot.fbo else { return false };
        let gl = &self.gl;
        // Wait for any in-flight frontend sampling of this spare slot before reallocating its texture.
        self.sync.complete_blocking(gl, &self.sync.slot_sampled[index]);
        let old_tex = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
        let old_pbo = gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING);
        let old_draw_fbo = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
        let old_read_fbo = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);

        clear_gl_errors(gl);

        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, Some(slot.texture));
        gl.tex_image_2d(
            glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width as i32, height as i32, 0,
            glow::RGBA, glow::UNSIGNED_BYTE, None,
        );
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(read_fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(slot.texture), 0);
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        let error = gl.get_error();

        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, non_zero_gl_id(old_draw_fbo).map(glow::NativeFramebuffer));
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, non_zero_gl_id(old_read_fbo).map(glow::NativeFramebuffer));
        gl.bind_texture(glow::TEXTURE_2D, non_zero_gl_id(old_tex).map(glow::NativeTexture));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, non_zero_gl_id(old_pbo).map(glow::NativeBuffer));

        if error == glow::CONTEXT_LOST {
            stop_lost_player();
        }
        if error != glow::NO_ERROR || status != glow::FRAMEBUFFER_COMPLETE {
            clear_gl_errors(gl);
            return false;
        }
        slot.size.set((width, height));
        true
    }

    /// Consume a new hardware delivery. Ping-pong attachment swapping publishes the completed color
    /// texture directly with zero texture copy while keeping the previous frame intact on duplicates.
    pub fn picture(&self) -> Option<Picture> {
        let size = FRAME.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        if self.broken.get() {
            return None;
        }
        let (width, height) = size;
        if width == 0 || height == 0 {
            return None;
        }
        let current_size = self.size.get();
        if width > current_size.0 || height > current_size.1 {
            if let Err(error) = self.resize(width, height) {
                if self.oversize_logged.get() != size {
                    self.oversize_logged.set(size);
                    eprintln!("Android core GLES 3 frame {width}x{height} rejected: {error}");
                }
            }
            return None;
        }
        self.core_current();
        let published = unsafe {
            self.sync.finish_core_frame(
                &self.gl,
                self.fbo,
                self.request.depth,
                self.request.stencil,
                |next| {
                    let slot = self.slots[next].as_ref()?;
                    if slot.size.get() != current_size && !self.resize_slot(next, current_size) {
                        return None;
                    }
                    Some(slot.texture)
                },
            )
        };
        let slot = self.slots[published].as_ref()?;
        let serial = self.serial.get() + 1;
        self.serial.set(serial);
        Some(Picture {
            texture: slot.texture,
            size,
            bottom_left: self.request.bottom_left,
            texture_size: slot.size.get(),
            serial,
        })
    }

    fn copy_to(&self, source: glow::Framebuffer, texture: glow::Texture, size: (u32, u32), allocate: bool) -> bool {
        let gl = &self.gl;
        unsafe {
            let bound = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            self.with_color_attachment(source, || {
                let (w, h) = (size.0 as i32, size.1 as i32);
                if allocate {
                    gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8, 0, 0, w, h, 0);
                } else {
                    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
                }
            });
            gl.bind_texture(glow::TEXTURE_2D, std::num::NonZeroU32::new(bound as u32).map(glow::NativeTexture));
            if allocate || cfg!(debug_assertions) {
                match gl.get_error() {
                    glow::NO_ERROR => true,
                    glow::CONTEXT_LOST => stop_lost_player(),
                    _ => false,
                }
            } else {
                true
            }
        }
    }

    /// Mipmaps use a separate texture so generating them cannot change the
    /// core's framebuffer storage or sample padding outside the visible area.
    pub fn picture_for_mipmaps(&self, picture: Picture) -> Option<Picture> {
        if self.broken.get() && self.read_fbo(picture) == self.fbo {
            return None;
        }
        let gl = &self.gl;
        let mut crop = match self.cropped.get() {
            Some(crop) if crop.serial == picture.serial => {
                self.sync.note_crop_sampled();
                return Some(Picture { texture: crop.texture, texture_size: crop.size, ..picture });
            }
            Some(crop) => crop,
            None => {
                self.core_current();
                let texture = unsafe { gl.create_texture().ok()? };
                Crop { texture, size: (0, 0), serial: 0 }
            }
        };
        self.core_current();
        unsafe { self.sync.before_crop_write(gl) };
        if !self.copy_to(self.read_fbo(picture), crop.texture, picture.size, picture.size != crop.size) {
            self.cropped.set(Some(crop));
            return None;
        }
        crop.size = picture.size;
        crop.serial = picture.serial;
        self.cropped.set(Some(crop));
        unsafe { self.sync.after_crop_write(gl) };
        self.shared().then_some(Picture { texture: crop.texture, texture_size: crop.size, ..picture })
    }

    /// Called with the Activity context current, after the game texture was sampled.
    pub fn after_sampling(&self) {
        unsafe { self.sync.on_after_sampling(&self.gl) };
    }

    fn read_fbo(&self, picture: Picture) -> glow::Framebuffer {
        let active = self.sync.render_slot();
        if self.slots[active].as_ref().is_some_and(|slot| slot.texture == picture.texture) {
            return self.fbo;
        }
        for slot in self.slots.iter().flatten() {
            if slot.texture == picture.texture {
                return slot.fbo.unwrap_or(self.fbo);
            }
        }
        self.fbo
    }

    fn with_color_attachment(&self, fbo: glow::Framebuffer, operation: impl FnOnce()) {
        unsafe {
            let gl = &self.gl;
            let old = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            let read_buffer = gl.get_parameter_i32(glow::READ_BUFFER);
            if read_buffer != glow::COLOR_ATTACHMENT0 as i32 {
                READ_BUFFER_OVERRIDES.fetch_add(1, Ordering::Relaxed);
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
            operation();
            gl.read_buffer(read_buffer as u32);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, std::num::NonZeroU32::new(old as u32).map(glow::NativeFramebuffer));
        }
    }

    pub fn captures(&self) -> u64 { self.captures.get() }

    /// Read the latest picture on demand for a CPU preview or a screenshot.
    pub fn capture(&self, picture: Picture) -> crate::libretro::Frame {
        let (width, height) = picture.size;
        self.core_current();
        let mut data = vec![0; width as usize * height as usize * 4];
        self.captures.set(self.captures.get() + 1);
        self.with_color_attachment(self.read_fbo(picture), || unsafe {
            let old_pack = self.gl.get_parameter_i32(glow::PIXEL_PACK_BUFFER_BINDING);
            let packing =
                [glow::PACK_ALIGNMENT, glow::PACK_ROW_LENGTH, glow::PACK_SKIP_ROWS, glow::PACK_SKIP_PIXELS].map(|p| (p, self.gl.get_parameter_i32(p)));
            self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            for (parameter, _) in packing {
                self.gl.pixel_store_i32(parameter, if parameter == glow::PACK_ALIGNMENT { 1 } else { 0 });
            }
            self.gl.read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut data),
            );
            for (parameter, value) in packing {
                self.gl.pixel_store_i32(parameter, value);
            }
            self.gl
                .bind_buffer(glow::PIXEL_PACK_BUFFER, std::num::NonZeroU32::new(old_pack as u32).map(glow::NativeBuffer));
        });
        for pixel in data.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        if picture.bottom_left {
            let stride = width as usize * 4;
            for y in 0..height as usize / 2 {
                let (a, b) = data.split_at_mut((height as usize - 1 - y) * stride);
                a[y * stride..(y + 1) * stride].swap_with_slice(&mut b[..stride]);
            }
        }
        crate::libretro::Frame {
            width,
            height,
            pitch: width as usize * 4,
            format: crate::libretro::PIXEL_XRGB8888,
            data,
        }
    }
    pub fn destroy_callback(&mut self) {
        if self.initialized && self.activate_for_cleanup() {
            // SAFETY: `activate_for_cleanup` made the core's GL context current on this thread.
            unsafe { finish_and_destroy(&self.gl, self.request.destroy) };
            self.initialized = false;
        }
    }
}

/// Drains pending GPU work (`glFinish`) before the core's `context_destroy` frees its GL objects,
/// and again once `context_destroy` returns.
///
/// # Safety
/// The core's GL context is current on this thread.
unsafe fn finish_and_destroy(gl: &glow::Context, destroy: Option<Callback>) {
    gl.finish();
    if let Some(destroy) = destroy {
        destroy();
        gl.finish();
    }
}

impl Drop for GlesContext {
    fn drop(&mut self) {
        if !self.activate_for_cleanup() {
            unsafe { eglDestroyContext(self.display, self.core); }
            FBO.store(0, Ordering::Relaxed);
            return;
        }
        let had_callback = self.initialized;
        self.destroy_callback();
        unsafe {
            if !had_callback || self.initialized {
                self.gl.finish();
            }
            self.sync.drain_for_resize(&self.gl);
            self.gl.delete_framebuffer(self.fbo);
            for slot in self.slots.iter().flatten() {
                if let Some(read_fbo) = slot.fbo {
                    self.gl.delete_framebuffer(read_fbo);
                }
                self.gl.delete_texture(slot.texture);
            }
            if let Some(crop) = self.cropped.take() {
                self.gl.delete_texture(crop.texture);
            }
            self.sync.delete_all_fences(&self.gl);
            if let Some(d) = self.depth {
                self.gl.delete_renderbuffer(d);
            }
            if self.detached_cleanup.get() {
                eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            } else {
                self.frontend_current();
            }
            eglDestroyContext(self.display, self.core);
        }
        FBO.store(0, Ordering::Relaxed);
    }
}


#[cfg(test)]
mod shared_tests {
    use super::*;

    #[test]
    fn missing_shared_entry_points_and_null_fences_select_cpu_capture() {
        let non_null = std::ptr::NonNull::<u8>::dangling().as_ptr();
        assert!(shared_entry_points(|_| non_null.cast()));
        assert!(!shared_entry_points(|name| {
            if unsafe { std::ffi::CStr::from_ptr(name) } == c"glClientWaitSync" {
                ptr::null()
            } else {
                non_null.cast()
            }
        }));
        assert!(created_fence(Ok(glow::NativeFence(ptr::null_mut()))).is_none());
        assert!(created_fence(Ok(glow::NativeFence(non_null.cast()))).is_some());
    }

    #[test]
    fn android_teardown_finishes_gpu_before_and_after_context_destroy() {
        static EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
        unsafe extern "C" fn mock_gl_finish() {
            EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push("glFinish");
        }
        unsafe extern "C" fn mock_context_destroy() {
            EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push("context_destroy");
        }
        let take = || std::mem::take(&mut *EVENTS.lock().unwrap_or_else(|e| e.into_inner()));
        unsafe extern "C" fn mock_gl_get_string(name: u32) -> *const u8 {
            match name {
                glow::VERSION => c"OpenGL ES 3.0".as_ptr().cast(),
                _ => c"".as_ptr().cast(),
            }
        }
        unsafe extern "C" fn mock_gl_get_integerv(_name: u32, data: *mut i32) {
            if !data.is_null() {
                *data = 0;
            }
        }
        let gl = unsafe {
            glow::Context::from_loader_function(|name| match name {
                "glFinish" => mock_gl_finish as *const c_void,
                "glGetString" => mock_gl_get_string as *const c_void,
                "glGetIntegerv" => mock_gl_get_integerv as *const c_void,
                _ => ptr::null(),
            })
        };
        take();
        unsafe { finish_and_destroy(&gl, Some(mock_context_destroy)) };
        assert_eq!(take(), ["glFinish", "context_destroy", "glFinish"]);
        unsafe { finish_and_destroy(&gl, None) };
        assert_eq!(take(), ["glFinish"]);
    }

    #[test]
    fn after_the_egl_context_is_replaced_its_gl_and_egl_objects_are_left_alone() {
        let _turn = test_turn();
        let made_in = egl_generation();
        assert_eq!(FrontendCleanup::decide(made_in, egl_generation(), true), FrontendCleanup { gl: true, egl: true });
        assert_eq!(
            FrontendCleanup::decide(made_in, egl_generation(), false),
            FrontendCleanup { gl: false, egl: true },
            "no context current: no GL calls, the display's images still go"
        );
        egl_context_replaced();
        let now = egl_generation();
        assert_ne!(now, made_in, "a replaced context starts a new generation");
        assert_eq!(
            FrontendCleanup::decide(made_in, now, true),
            FrontendCleanup { gl: false, egl: false },
            "the replacement context is current, but the names belong to the old one"
        );
        assert_eq!(FrontendCleanup::decide(now, now, true), FrontendCleanup { gl: true, egl: true }, "objects of the new context");
    }

    #[test]
    fn gles3_steady_state_uses_gpu_wait_sync_zero_copy_ping_pong_and_invalidates_depth_stencil() {
        use std::sync::atomic::AtomicUsize;

        #[derive(Debug, PartialEq, Eq)]
        enum Call {
            Invalidate(u32, Vec<u32>),
            FenceSync(usize),
            Flush,
            WaitSync { fence: usize, flags: u32, timeout: u64 },
            ClientWaitSync(usize),
            DeleteSync(usize),
            FramebufferTex2D { target: u32, attachment: u32, texture: u32 },
            BindFramebuffer { target: u32, fbo: u32 },
            CopyTexSubImage2D,
            CopyTexImage2D,
            GetError,
            Finish,
        }

        static LOG: Mutex<Vec<Call>> = Mutex::new(Vec::new());
        static NEXT_FENCE: AtomicUsize = AtomicUsize::new(1);
        static BOUND_DRAW_FBO: AtomicU32 = AtomicU32::new(77);
        static CLIENT_WAIT_RESULT: AtomicU32 = AtomicU32::new(glow::CONDITION_SATISFIED);

        unsafe extern "C" fn mock_get_string(name: u32) -> *const u8 {
            match name {
                glow::VERSION => c"OpenGL ES 3.0".as_ptr().cast(),
                _ => c"".as_ptr().cast(),
            }
        }
        unsafe extern "C" fn mock_get_integerv(name: u32, data: *mut i32) {
            if data.is_null() {
                return;
            }
            *data = match name {
                glow::DRAW_FRAMEBUFFER_BINDING => BOUND_DRAW_FBO.load(Ordering::Relaxed) as i32,
                _ => 0,
            };
        }
        unsafe extern "C" fn mock_bind_framebuffer(target: u32, fbo: u32) {
            if target == glow::DRAW_FRAMEBUFFER || target == glow::FRAMEBUFFER {
                BOUND_DRAW_FBO.store(fbo, Ordering::Relaxed);
            }
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::BindFramebuffer { target, fbo });
        }
        unsafe extern "C" fn mock_invalidate_framebuffer(target: u32, count: i32, attachments: *const u32) {
            let slice = if count > 0 && !attachments.is_null() {
                std::slice::from_raw_parts(attachments, count as usize).to_vec()
            } else {
                Vec::new()
            };
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::Invalidate(target, slice));
        }
        unsafe extern "C" fn mock_fence_sync(_condition: u32, _flags: u32) -> *mut c_void {
            let id = NEXT_FENCE.fetch_add(1, Ordering::Relaxed);
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::FenceSync(id));
            id as *mut c_void
        }
        unsafe extern "C" fn mock_flush() {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::Flush);
        }
        unsafe extern "C" fn mock_wait_sync(sync: *mut c_void, flags: u32, timeout: u64) {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::WaitSync {
                fence: sync as usize,
                flags,
                timeout,
            });
        }
        unsafe extern "C" fn mock_client_wait_sync(sync: *mut c_void, _flags: u32, _timeout: u64) -> u32 {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::ClientWaitSync(sync as usize));
            CLIENT_WAIT_RESULT.load(Ordering::Relaxed)
        }
        unsafe extern "C" fn mock_delete_sync(sync: *mut c_void) {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::DeleteSync(sync as usize));
        }
        unsafe extern "C" fn mock_framebuffer_tex2d(
            target: u32,
            attachment: u32,
            _textarget: u32,
            texture: u32,
            _level: i32,
        ) {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::FramebufferTex2D {
                target,
                attachment,
                texture,
            });
        }
        unsafe extern "C" fn mock_copy_tex_sub(_: u32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::CopyTexSubImage2D);
        }
        unsafe extern "C" fn mock_copy_tex(_: u32, _: i32, _: u32, _: i32, _: i32, _: i32, _: i32, _: i32) {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::CopyTexImage2D);
        }
        unsafe extern "C" fn mock_get_error() -> u32 {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::GetError);
            glow::NO_ERROR
        }
        unsafe extern "C" fn mock_finish() {
            LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::Finish);
        }

        let gl = unsafe {
            glow::Context::from_loader_function(|name| match name {
                "glGetString" => mock_get_string as *const c_void,
                "glGetIntegerv" => mock_get_integerv as *const c_void,
                "glBindFramebuffer" => mock_bind_framebuffer as *const c_void,
                "glInvalidateFramebuffer" => mock_invalidate_framebuffer as *const c_void,
                "glFenceSync" => mock_fence_sync as *const c_void,
                "glFlush" => mock_flush as *const c_void,
                "glWaitSync" => mock_wait_sync as *const c_void,
                "glClientWaitSync" => mock_client_wait_sync as *const c_void,
                "glDeleteSync" => mock_delete_sync as *const c_void,
                "glFramebufferTexture2D" => mock_framebuffer_tex2d as *const c_void,
                "glCopyTexSubImage2D" => mock_copy_tex_sub as *const c_void,
                "glCopyTexImage2D" => mock_copy_tex as *const c_void,
                "glGetError" => mock_get_error as *const c_void,
                "glFinish" => mock_finish as *const c_void,
                _ => ptr::null(),
            })
        };

        let fbo = glow::NativeFramebuffer(std::num::NonZeroU32::new(11).unwrap());
        let textures = [
            glow::NativeTexture(std::num::NonZeroU32::new(101).unwrap()),
            glow::NativeTexture(std::num::NonZeroU32::new(102).unwrap()),
        ];

        // --- Part 1: GLES 3.0 steady-state with glWaitSync + glInvalidateFramebuffer ---
        LOG.lock().unwrap_or_else(|e| e.into_inner()).clear();
        NEXT_FENCE.store(1, Ordering::Relaxed);
        BOUND_DRAW_FBO.store(77, Ordering::Relaxed);
        CLIENT_WAIT_RESULT.store(glow::CONDITION_SATISFIED, Ordering::Relaxed);

        let sync = GlesSync::new(true, true, true);
        let mut published_slots = Vec::new();
        for frame in 0..5 {
            let stencil = frame < 3;
            unsafe {
                sync.on_core_current(&gl);
                let published = sync.finish_core_frame(&gl, fbo, true, stencil, |next| Some(textures[next]));
                published_slots.push(published);
                // Core's custom DRAW_FRAMEBUFFER binding (77) must be restored after every frame.
                assert_eq!(BOUND_DRAW_FBO.load(Ordering::Relaxed), 77);
                sync.on_frontend_current(&gl);
                sync.on_after_sampling(&gl);
            }
        }
        // Simulate a duplicate redraw (frontend resamples the published slot without a new core frame).
        unsafe {
            sync.on_frontend_current(&gl);
            sync.on_after_sampling(&gl);
        }
        // Simulate a CRT/SoftGlow mipmap crop cycle and teardown.
        unsafe {
            sync.before_crop_write(&gl);
            sync.after_crop_write(&gl);
            sync.on_frontend_current(&gl);
            sync.on_after_sampling(&gl);
            // Switch back from crop to normal slot on a duplicate frame without leaking crop flag.
            sync.on_after_sampling(&gl);
            sync.delete_all_fences(&gl);
        }

        assert!(sync.shared());
        assert_eq!(published_slots, vec![0, 1, 0, 1, 0], "slots alternate with zero copy");

        let log = std::mem::take(&mut *LOG.lock().unwrap_or_else(|e| e.into_inner()));
        let client_waits = log.iter().filter(|c| matches!(c, Call::ClientWaitSync(_))).count();
        let copies = log.iter().filter(|c| matches!(c, Call::CopyTexSubImage2D | Call::CopyTexImage2D)).count();
        let get_errors = log.iter().filter(|c| matches!(c, Call::GetError)).count();
        let wait_syncs: Vec<_> = log.iter().filter(|c| matches!(c, Call::WaitSync { .. })).collect();
        let invalidates: Vec<_> = log.iter().filter_map(|c| match c {
            Call::Invalidate(target, atts) => Some((*target, atts.clone())),
            _ => None,
        }).collect();
        let fences_created = log.iter().filter(|c| matches!(c, Call::FenceSync(_))).count();
        let fences_deleted = log.iter().filter(|c| matches!(c, Call::DeleteSync(_))).count();
        let swaps: Vec<u32> = log.iter().filter_map(|c| match c {
            Call::FramebufferTex2D { target: glow::DRAW_FRAMEBUFFER, attachment: glow::COLOR_ATTACHMENT0, texture } => Some(*texture),
            _ => None,
        }).collect();

        assert_eq!(client_waits, 0, "steady-state GLES 3 must execute zero CPU-blocking glClientWaitSync calls");
        assert_eq!(copies, 0, "ping-pong publish must execute zero glCopyTexSubImage2D calls");
        assert_eq!(get_errors, 0, "steady-state frames must execute zero glGetError stalls");
        assert!(wait_syncs.len() >= 9, "expected GPU-side glWaitSync calls on both core and frontend, got {}", wait_syncs.len());
        assert!(
            wait_syncs.iter().all(|c| matches!(c, Call::WaitSync { flags: 0, timeout, .. } if *timeout == glow::TIMEOUT_IGNORED)),
            "every glWaitSync must pass flags=0 and TIMEOUT_IGNORED"
        );
        assert_eq!(fences_created, fences_deleted, "every created fence must be deleted without leaks");
        assert_eq!(swaps, vec![102, 101, 102, 101, 102], "FBO color attachment ping-pongs cleanly between slots");
        assert_eq!(
            invalidates,
            vec![
                (glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
                (glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
                (glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
                (glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT]),
                (glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT]),
            ],
            "each 3D render pass must invalidate depth (and stencil when present)"
        );
        // Verify first invalidate precedes first fence and first FBO attachment swap.
        let first_inv = log.iter().position(|c| matches!(c, Call::Invalidate(..))).unwrap();
        let first_fence = log.iter().position(|c| matches!(c, Call::FenceSync(_))).unwrap();
        let first_swap = log.iter().position(|c| matches!(c, Call::FramebufferTex2D { .. })).unwrap();
        assert!(first_inv < first_fence && first_fence < first_swap, "must invalidate before fencing and swapping");

        // --- Part 2: Fallback when glWaitSync & glInvalidateFramebuffer are absent ---
        NEXT_FENCE.store(1, Ordering::Relaxed);
        let fallback = GlesSync::new(true, false, false);
        unsafe {
            fallback.finish_core_frame(&gl, fbo, true, true, |next| Some(textures[next]));
            fallback.on_frontend_current(&gl);
            fallback.on_after_sampling(&gl);
            // Second frame triggers fallback client wait on slot_sampled[0] after swap.
            fallback.finish_core_frame(&gl, fbo, true, true, |next| Some(textures[next]));
            fallback.on_frontend_current(&gl);
            fallback.delete_all_fences(&gl);
        }
        let fb_log = std::mem::take(&mut *LOG.lock().unwrap_or_else(|e| e.into_inner()));
        assert!(fallback.shared());
        assert_eq!(fb_log.iter().filter(|c| matches!(c, Call::WaitSync { .. })).count(), 0);
        assert_eq!(fb_log.iter().filter(|c| matches!(c, Call::Invalidate(..))).count(), 0);
        assert_eq!(fb_log.iter().filter(|c| matches!(c, Call::ClientWaitSync(_))).count(), 3);
        assert_eq!(
            fb_log.iter().filter(|c| matches!(c, Call::FenceSync(_))).count(),
            fb_log.iter().filter(|c| matches!(c, Call::DeleteSync(_))).count(),
        );
    }

    #[test]
    fn probe_detects_wait_sync_and_invalidate_framebuffer_entry_points() {
        let non_null = std::ptr::NonNull::<u8>::dangling().as_ptr();
        assert!(has_wait_sync(|_| non_null.cast()));
        assert!(!has_wait_sync(|_| ptr::null()));
        assert!(has_invalidate_framebuffer(|_| non_null.cast()));
        assert!(!has_invalidate_framebuffer(|_| ptr::null()));
    }
}
