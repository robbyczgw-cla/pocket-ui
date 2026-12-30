//! Hardware-rendered cores (N64, PSP, Dreamcast …): libretro's `SET_HW_RENDER` for OpenGL and OpenGL ES.
//!
//! The core gets its own GL context, shared with pocket-core's, and renders into a framebuffer
//! object we own (colour texture plus depth/stencil as it asks). After each frame the picture is
//! copied out of that texture into the `Renderer`'s, so scaling, sharpness and effects apply as for
//! software cores, and a duped frame simply shows the last copy again.
//!
//! Two contexts instead of one: the core may leave any GL state behind (bound VAO, scissor, pixel
//! store …) and may expect its own to survive between frames (`SET_HW_SHARED_CONTEXT`); with its
//! own context neither side can disturb the other. The core's context is current whenever the core
//! runs (retro_run, serialize, unload); ours only while we copy, draw and swap.
//!
//! Hooks: `environment` and `video_refresh` from `libretro.rs`, `HwContext` from pocket-core.

use std::ffi::{c_char, c_uint, c_void};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use glow::HasContext;
use glutin::config::Config;
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version};
use glutin::display::{Display, GlDisplay};
use glutin::surface::{Surface, WindowSurface};
use raw_window_handle::RawWindowHandle;

const ENV_SET_HW_RENDER: c_uint = 14;
const ENV_EXPERIMENTAL: c_uint = 0x10000;
/// RetroArch-private block (libretro.h: RETRO_ENVIRONMENT_RETROARCH_START_BLOCK).
const ENV_GET_CLEAR_ALL_THREAD_WAITS_CB: c_uint = 3 | 0x800000;
const ENV_GET_HW_RENDER_INTERFACE: c_uint = 41 | ENV_EXPERIMENTAL;
const ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE: c_uint = 43 | ENV_EXPERIMENTAL;
const ENV_SET_HW_SHARED_CONTEXT: c_uint = 44 | ENV_EXPERIMENTAL;
const ENV_GET_PREFERRED_HW_RENDER: c_uint = 56;

// enum retro_hw_context_type
const CONTEXT_OPENGL: c_uint = 1;
const CONTEXT_OPENGLES2: c_uint = 2;
const CONTEXT_OPENGL_CORE: c_uint = 3;
const CONTEXT_OPENGLES3: c_uint = 4;
const CONTEXT_OPENGLES_VERSION: c_uint = 5;

/// `video_refresh`'s data pointer when the frame is in the hardware framebuffer.
const FRAME_BUFFER_VALID: usize = usize::MAX;

type ResetFn = unsafe extern "C" fn();

/// `struct retro_hw_render_callback`.
#[repr(C)]
struct HwRenderCallback {
    context_type: c_uint,
    context_reset: Option<ResetFn>,
    get_current_framebuffer: Option<unsafe extern "C" fn() -> usize>,
    get_proc_address: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
    depth: bool,
    stencil: bool,
    bottom_left_origin: bool,
    version_major: c_uint,
    version_minor: c_uint,
    cache_context: bool,
    context_destroy: Option<ResetFn>,
    debug_context: bool,
}

/// The kind of GL context a core renders with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Gles(u8, u8),
    /// Desktop OpenGL, core profile (or compatibility profile when `compat`).
    Gl { major: u8, minor: u8, compat: bool },
}

impl Api {
    /// glutin attributes for a context of this kind (`share`: the context to share objects with).
    fn attributes(self, share: Option<&PossiblyCurrentContext>, window: Option<RawWindowHandle>) -> glutin::context::ContextAttributes {
        let mut b = ContextAttributesBuilder::new();
        if let Some(share) = share {
            b = b.with_sharing(share);
        }
        match self {
            Api::Gles(major, minor) => b.with_context_api(ContextApi::Gles(Some(Version::new(major, minor)))),
            Api::Gl { major, minor, compat } => b
                .with_context_api(ContextApi::OpenGl(Some(Version::new(major, minor))))
                .with_profile(if compat { GlProfile::Compatibility } else { GlProfile::Core }),
        }
        .build(window)
    }
}

/// Attributes for pocket-core's own context: GLES 3.0, or desktop OpenGL 3.3 core when the core
/// renders with desktop OpenGL (contexts share objects only within one API).
pub fn main_context_attributes(window: Option<RawWindowHandle>) -> glutin::context::ContextAttributes {
    let api = match requested().map(|r| r.api) {
        Some(Api::Gl { major, minor, .. }) => {
            let (major, minor) = if (major, minor) < (3, 3) { (3, 3) } else { (major, minor) };
            Api::Gl { major, minor, compat: false }
        }
        _ => Api::Gles(3, 0),
    };
    api.attributes(None, window)
}

/// What the core asked for in `SET_HW_RENDER`.
#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub api: Api,
    pub depth: bool,
    pub stencil: bool,
    pub bottom_left_origin: bool,
    context_reset: Option<ResetFn>,
    context_destroy: Option<ResetFn>,
}

/// A `Cell` that any thread may use: threaded cores call back from their own threads.
struct SyncCell<T>(Mutex<T>);

impl<T: Copy + Default> SyncCell<T> {
    const fn new(v: T) -> Self {
        SyncCell(Mutex::new(v))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn set(&self, v: T) {
        *self.lock() = v;
    }
    fn get(&self) -> T {
        *self.lock()
    }
    fn take(&self) -> T {
        std::mem::take(&mut *self.lock())
    }
}

static REQUEST: SyncCell<Option<Request>> = SyncCell::new(None);
static SHARED_CONTEXT: SyncCell<bool> = SyncCell::new(false);
/// Size of the frame the core rendered during the last `retro_run`, if it presented one.
static FRAME: SyncCell<Option<(u32, u32)>> = SyncCell::new(None);
/// Held by tests that touch the globals above (`Core::load` resets them).
#[cfg(test)]
pub(crate) static TEST_GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Name of the framebuffer object the core renders into (get_current_framebuffer).
static FBO: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn get_current_framebuffer() -> usize {
    FBO.load(Ordering::Relaxed) as usize
}

type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// libEGL's eglGetProcAddress; Mesa resolves core GL functions through it too.
fn egl_get_proc_address() -> Option<GetProcAddress> {
    static GPA: OnceLock<Option<(libloading::Library, GetProcAddress)>> = OnceLock::new();
    GPA.get_or_init(|| unsafe {
        let lib = libloading::Library::new("libEGL.so.1").ok()?;
        let f = *lib.get::<GetProcAddress>(b"eglGetProcAddress").ok()?;
        Some((lib, f))
    })
    .as_ref()
    .map(|(_, f)| *f)
}

unsafe extern "C" fn get_proc_address(name: *const c_char) -> *const c_void {
    match egl_get_proc_address() {
        Some(f) if !name.is_null() => f(name),
        _ => std::ptr::null(),
    }
}

/// RetroArch lets threaded cores (Mupen64Plus-Next's threaded renderer) release a frontend thread
/// that waits on them (its threaded audio driver). Nothing of ours waits on the core, so there is
/// nothing to release; but the core calls this unchecked in serialize and unload.
unsafe extern "C" fn clear_thread_waits(_clear: c_uint, _data: *mut c_void) -> bool {
    true
}

fn gles_only() -> bool {
    cfg!(feature = "brick") && std::env::var_os("POCKET_CORE_SOFTWARE").is_some()
}

/// Answers the hardware-rendering environment commands; `None` for every other command.
///
/// # Safety
/// `data` must be what libretro.h specifies for `cmd`.
pub unsafe fn environment(cmd: c_uint, data: *mut c_void) -> Option<bool> {
    // These read or write `data`: refused without it (a broken core must not crash pocket-core).
    if data.is_null() && matches!(cmd, ENV_SET_HW_RENDER | ENV_GET_PREFERRED_HW_RENDER | ENV_GET_CLEAR_ALL_THREAD_WAITS_CB) {
        return Some(false);
    }
    Some(match cmd {
        ENV_SET_HW_RENDER => {
            let cb = &mut *(data as *mut HwRenderCallback);
            let (major, minor) = (cb.version_major.min(4) as u8, cb.version_minor.min(6) as u8);
            let api = match cb.context_type {
                CONTEXT_OPENGLES2 => Api::Gles(2, 0),
                CONTEXT_OPENGLES3 => Api::Gles(3, 0),
                CONTEXT_OPENGLES_VERSION if major <= 3 => Api::Gles(major, minor),
                CONTEXT_OPENGL_CORE if !gles_only() => Api::Gl { major: major.max(3), minor, compat: false },
                // Plain "OpenGL": any version, compatibility profile.
                CONTEXT_OPENGL if !gles_only() => Api::Gl { major: major.max(3), minor: if major < 3 { 0 } else { minor }, compat: true },
                // Vulkan and desktop OpenGL on GLES-only devices are refused so cores fall back to GLES.
                other => {
                    eprintln!("[hw] refused context type {other} ({}.{})", cb.version_major, cb.version_minor);
                    return Some(false);
                }
            };
            cb.get_current_framebuffer = Some(get_current_framebuffer);
            cb.get_proc_address = Some(get_proc_address);
            let req = Request {
                api,
                depth: cb.depth,
                stencil: cb.stencil,
                bottom_left_origin: cb.bottom_left_origin,
                context_reset: cb.context_reset,
                context_destroy: cb.context_destroy,
            };
            eprintln!("[hw] {api:?} context, depth {} stencil {} bottom-left origin {}", req.depth, req.stencil, req.bottom_left_origin);
            REQUEST.set(Some(req));
            true
        }
        // No preference: every core then picks its best API and falls back on refusal. Answering
        // "OpenGL core", as RetroArch's glcore driver here does, sends ROCKNIX's GLES build of
        // PPSSPP to its software renderer. POCKET_CORE_PREFERRED_HW=<context type> overrides
        // this for experiments.
        ENV_GET_PREFERRED_HW_RENDER => match std::env::var("POCKET_CORE_PREFERRED_HW").ok().and_then(|v| v.parse::<c_uint>().ok()) {
            Some(t) if t > 0 => {
                *(data as *mut c_uint) = t;
                true
            }
            _ => false,
        },
        // The core always gets a context of its own, which is what this asks for.
        ENV_SET_HW_SHARED_CONTEXT => {
            SHARED_CONTEXT.set(true);
            true
        }
        ENV_GET_CLEAR_ALL_THREAD_WAITS_CB => {
            *(data as *mut Option<unsafe extern "C" fn(c_uint, *mut c_void) -> bool>) = Some(clear_thread_waits);
            true
        }
        // Only Vulkan and Direct3D have render interfaces.
        ENV_GET_HW_RENDER_INTERFACE | ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE => false,
        _ => return None,
    })
}

/// Handles `video_refresh` for hardware frames; returns true when it did (the frame is in our FBO).
pub fn video_refresh(data: *const c_void, width: c_uint, height: c_uint) -> bool {
    if data as usize != FRAME_BUFFER_VALID {
        return false;
    }
    FRAME.set(Some((width, height)));
    true
}

/// The core asked for hardware rendering while loading its game.
pub fn requested() -> Option<Request> {
    REQUEST.get()
}

/// Vulkan is Android's (`platform/android_vulkan.rs`); here a core that asks for it is refused and goes on with OpenGL.
pub fn vulkan_requested() -> bool {
    false
}

/// Forgets a previous core's request (one process runs one core, but tests load several).
pub fn reset() {
    REQUEST.set(None);
    SHARED_CONTEXT.set(false);
    FRAME.set(None);
}

/// The size of the frame rendered by the last `retro_run`, taken once.
pub fn take_frame() -> Option<(u32, u32)> {
    FRAME.take()
}

/// The core's GL context and the framebuffer it draws into.
pub struct HwContext {
    context: PossiblyCurrentContext,
    gl: glow::Context,
    fbo: glow::Framebuffer,
    color: glow::Texture,
    depth: Option<glow::Renderbuffer>,
    invalidator: crate::gl_util::FramebufferInvalidator,
    size: (u32, u32),
    pub request: Request,
    destroyed: bool,
    context_lost: bool,
}

impl HwContext {
    /// Creates the core's context next to `share` (ours), makes it current on `surface`, builds the
    /// framebuffer at the core's maximum frame size and calls the core's `context_reset`, for which `first` is the right.
    /// Leaves the core's context current.
    pub fn new(
        display: &Display,
        config: &Config,
        share: &PossiblyCurrentContext,
        surface: &Surface<WindowSurface>,
        window: Option<RawWindowHandle>,
        max: (u32, u32),
        first: crate::resume_gate::FirstContext,
    ) -> Result<Self, String> {
        let request = requested().ok_or("no hardware render request")?;
        let attrs = request.api.attributes(Some(share), window);
        let context = unsafe { display.create_context(config, &attrs) }.map_err(|e| format!("core GL context: {e}"))?;
        let context = context.make_current(surface).map_err(|e| format!("core GL context current: {e}"))?;
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let invalidator = crate::gl_util::FramebufferInvalidator::probe(&gl, |s| {
            let p = display.get_proc_address(s);
            if p.is_null() { crate::gl_util::resolve_egl_proc(s) } else { p }
        });
        let (fbo, color) = unsafe { (gl.create_framebuffer()?, gl.create_texture()?) };
        let mut hw = HwContext { context, gl, fbo, color, depth: None, invalidator, size: (0, 0), request, destroyed: false, context_lost: false };
        hw.resize(max.0, max.1)?;
        unsafe {
            eprintln!(
                "[hw] {} / {}, framebuffer {}x{}{}",
                hw.gl.get_parameter_string(glow::RENDERER),
                hw.gl.get_parameter_string(glow::VERSION),
                hw.size.0,
                hw.size.1,
                if SHARED_CONTEXT.get() { ", shared context" } else { "" }
            );
            hw.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(hw.fbo));
        }
        let watched = first.watched();
        let reset = || {
            if let Some(reset) = request.context_reset {
                // SAFETY: the core's context is current.
                unsafe { reset() };
            }
        };
        if let Err(e) = first.start(reset) {
            if watched {
                // A thread of the core may be at work with it: it stays as it is until the process ends.
                std::mem::forget(hw);
            }
            return Err(e.to_string());
        }
        Ok(hw)
    }

    /// (Re)allocates the framebuffer's storage for frames up to `w`×`h`. The core's context must be
    /// current. The FBO keeps its name, so the core needs no new `context_reset`.
    pub fn resize(&mut self, w: u32, h: u32) -> Result<(), String> {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == self.size {
            return Ok(());
        }
        let gl = &self.gl;
        unsafe {
            // Unsized RGBA is valid in GLES 2 and 3 alike (RGBA8 in 3); desktop GL wants RGBA8.
            let internal = if matches!(self.request.api, Api::Gles(2, _)) { glow::RGBA } else { glow::RGBA8 };
            gl.bind_texture(glow::TEXTURE_2D, Some(self.color));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
            for (p, v) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(self.color), 0);
            if self.request.depth || self.request.stencil {
                let rb = match self.depth {
                    Some(rb) => rb,
                    None => gl.create_renderbuffer()?,
                };
                self.depth = Some(rb);
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
                let format = if self.request.stencil { glow::DEPTH24_STENCIL8 } else { glow::DEPTH_COMPONENT24 };
                gl.renderbuffer_storage(glow::RENDERBUFFER, format, w as i32, h as i32);
                gl.bind_renderbuffer(glow::RENDERBUFFER, None);
                // Separate attachments: DEPTH_STENCIL_ATTACHMENT doesn't exist in GLES 2.
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(rb));
                if self.request.stencil {
                    gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(rb));
                }
            }
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("core framebuffer incomplete: {status:#x}"));
            }
        }
        FBO.store(self.fbo.0.get(), Ordering::Relaxed);
        self.size = (w, h);
        Ok(())
    }

    /// The colour texture the core renders into (shared with our context).
    pub fn texture(&self) -> glow::Texture {
        self.color
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Discards the core FBO's depth and/or stencil attachments after a frame finishes rendering
    /// so TBDR GPUs (Mali-G31, Mali-G52, PowerVR, Adreno) skip storing unneeded tile buffers to RAM.
    /// Must be called while the core's GL context is current.
    pub fn invalidate_attachments(&self) {
        if self.context_lost {
            return;
        }
        // SAFETY: called while the core's GL context is current before switching to the frontend context.
        unsafe {
            self.invalidator.invalidate_fbo_depth_stencil(&self.gl, self.fbo, self.request.depth, self.request.stencil);
        }
    }

    /// Makes the core's context current again, after we drew.
    pub fn make_current(&self, surface: &Surface<WindowSurface>) {
        if let Err(e) = self.context.make_current(surface) {
            eprintln!("[hw] core context: {e}");
        }
    }

    /// Calls the core's `context_destroy` (once) with its context current, as RetroArch does
    /// before `retro_unload_game`. Pending GPU work is drained with `glFinish` before the core
    /// frees its GL objects (and once more after), so drivers such as Panfrost cannot unmap a
    /// shader BO while a final frame job still executes it. Returns `false` if activating the
    /// core's context failed (caller should avoid unloading the core against a lost or wrong GL
    /// context). The context itself lives until pocket-core exits.
    pub fn destroy(&mut self, surface: &Surface<WindowSurface>) -> bool {
        let ok = teardown_context(
            &mut self.destroyed,
            || self.context.make_current(surface).map_err(|e| e.to_string()),
            &self.gl,
            self.request.context_destroy,
        );
        if !ok {
            self.context_lost = true;
        }
        !self.context_lost
    }

    /// Drains pending GPU work on the core's context (e.g. after `retro_unload_game` /
    /// `retro_deinit` and immediately before EGL teardown), unless the context was already lost.
    pub fn finish(&self, surface: &Surface<WindowSurface>) -> bool {
        if self.context_lost {
            return false;
        }
        finish_context(
            || self.context.make_current(surface).map_err(|e| e.to_string()),
            &self.gl,
        )
    }
}

/// Teardown sequence for a core's GL context: runs once, activates the context, calls `glFinish`
/// before `context_destroy` frees the core's GL objects (shaders, buffers, textures), and calls
/// `glFinish` again once `context_destroy` returns. On Panfrost (`drm_gem_release` runs before
/// `panfrost_job_close`), waiting for in-flight jobs first prevents unmapping an executable shader
/// BO while a last frame job still runs (`EXECUTE` page fault + 500 ms `panfrost_reset`).
/// `glFinish` is core in desktop OpenGL and OpenGL ES 2.0/3.x alike. Returns `false` when
/// `make_current` failed.
fn teardown_context(
    destroyed: &mut bool,
    make_current: impl FnOnce() -> Result<(), String>,
    gl: &glow::Context,
    context_destroy: Option<ResetFn>,
) -> bool {
    if std::mem::replace(destroyed, true) {
        return true;
    }
    if let Err(e) = make_current() {
        eprintln!("[hw] core context: {e}");
        return false;
    }
    // SAFETY: `make_current` succeeded, so the core's GL context is current on this thread.
    unsafe {
        gl.finish();
        if let Some(destroy) = context_destroy {
            destroy();
            gl.finish();
        }
    }
    true
}

fn finish_context(make_current: impl FnOnce() -> Result<(), String>, gl: &glow::Context) -> bool {
    if let Err(e) = make_current() {
        eprintln!("[hw] core context: {e}");
        return false;
    }
    // SAFETY: `make_current` succeeded, so the core's GL context is current on this thread.
    unsafe { gl.finish() };
    true
}

/// Reads the core options RetroArch would use for this core, so pocket-core runs it with the same
/// settings (resolution factor, renderer, ...) the system's RetroArch setup chose: the per-core file
/// `config/<Core>/<Core>.opt`, else the global `retroarch-core-options.cfg`, which is what RetroArch
/// falls back to as well. `core_so` is the core's path; its `.info` names it.
///
/// Keys listed in `core_options::retroarch_ignored` (PPSSPP frameskip and frame-duplication hacks that
/// speed up 30 fps games in libretro) are omitted here.
pub fn retroarch_options(core_so: &std::path::Path) -> Vec<(String, String)> {
    retroarch_options_in(core_so, std::path::Path::new("/storage/.config/retroarch"))
}

pub fn retroarch_options_in(core_so: &std::path::Path, root: &std::path::Path) -> Vec<(String, String)> {
    let info = core_so.with_extension("info");
    let Some(name) = std::fs::read_to_string(&info).ok().and_then(|s| {
        s.lines().find_map(|l| l.strip_prefix("corename").map(|v| v.trim().trim_start_matches('=').trim().trim_matches('"').to_string()))
    }) else {
        return Vec::new();
    };
    let per_core = root.join(format!("config/{name}/{name}.opt"));
    let text = std::fs::read_to_string(&per_core).or_else(|_| std::fs::read_to_string(root.join("retroarch-core-options.cfg"))).unwrap_or_default();
    let core = if name.eq_ignore_ascii_case("ppsspp") { "ppsspp".to_string() } else { crate::core_options::core_id(core_so) };
    parse_options(&text).into_iter().filter(|(k, _)| !crate::core_options::retroarch_ignored(&core, k)).collect()
}

/// `key = "value"` lines of a RetroArch options file.
fn parse_options(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let v = v.trim();
            let v = v.strip_prefix('"')?.strip_suffix('"')?;
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

/// Cores that may render with OpenGL: they get RetroArch's options (see `retroarch_options`).
pub fn is_3d_core(core_so: &std::path::Path) -> bool {
    let name = core_so.file_name().and_then(|n| n.to_str()).unwrap_or("");
    ["mupen64plus", "parallel_n64", "ppsspp", "flycast", "nodosumi", "yabasanshiro", "yabause", "beetle_saturn", "kronos", "melonds", "desmume"]
        .iter()
        .any(|c| name.starts_with(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// dArkOS: start.sh's private core folder (made when the port brings DSperate or armGBA) must keep what pocket-core reads
    /// beside a core. It linked only the `.so` files (0.6.0): without `flycast_libretro.info` next to the link
    /// `retroarch_options` found no core name, the Dreamcast ran on flycast's bare defaults instead of dArkOS's RetroArch
    /// options, and dArkOS's flycast ended pocket-core with SIGSEGV on every save state, Save & quit's included (container
    /// test, 21.11.2026). Each of the port's own cores makes the folder on its own, and wins over a system core of its name.
    #[test]
    fn darkos_core_folder_keeps_the_systems_retroarch_options() {
        let sh = include_str!("../deploy/darkos/start.sh");
        let at = sh.find("if [ -f \"$ROOT/bin/cores/dsperate_libretro.so\" ]").expect("start.sh makes its core folder");
        let block = &sh[at..at + sh[at..].find("\nfi\n").expect("the block's fi") + 4];
        for own_core in ["dsperate", "armgba"] {
            let d = crate::testutil::TestDir::new("darkos-core-folder");
            let (root, cores, run, ra) = (d.join("app"), d.join("ark-cores"), d.join("run"), d.join("retroarch"));
            for dir in [root.join("bin/cores"), cores.clone(), run.clone(), ra.clone()] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let port_core = root.join(format!("bin/cores/{own_core}_libretro.so"));
            std::fs::write(&port_core, b"").unwrap();
            // A system core of the same name: the port's own must be the one in the folder.
            std::fs::write(cores.join(format!("{own_core}_libretro.so")), b"system").unwrap();
            std::fs::write(cores.join("flycast_libretro.so"), b"").unwrap();
            std::fs::write(cores.join("flycast_libretro.info"), b"corename = \"Flycast\"\n").unwrap();
            std::fs::write(ra.join("retroarch-core-options.cfg"), b"reicast_per_content_vmus = \"VMU A1\"\nreicast_enable_purupuru = \"disabled\"\n").unwrap();
            let out = std::process::Command::new("sh").arg("-c").arg(format!("{block}printf '%s' \"$CORES\""))
                .env("ROOT", &root).env("CORES", &cores).env("RUN", &run).output().expect("sh");
            assert!(out.status.success(), "{own_core}: {}", String::from_utf8_lossy(&out.stderr));
            let folder = std::path::PathBuf::from(String::from_utf8(out.stdout).unwrap());
            assert_eq!(folder, run.join("cores"), "with {own_core} the port uses its own core folder");
            assert_eq!(std::fs::read_link(folder.join(format!("{own_core}_libretro.so"))).unwrap(), port_core, "the port's {own_core} wins");
            let own = retroarch_options_in(&cores.join("flycast_libretro.so"), &ra);
            assert_eq!(own.len(), 2, "{own:?}");
            assert_eq!(retroarch_options_in(&folder.join("flycast_libretro.so"), &ra), own, "{own_core}: the same options through the port's folder");
        }
    }

    #[test]
    fn file_source_rule_retroarch_option_files() {
        let d = crate::testutil::TestDir::new("retroarch-file-rule");
        let core = d.join("core.so");
        let info = core.with_extension("info");
        let global = d.join("retroarch-core-options.cfg");
        let own = d.join("config/Rule/Rule.opt");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        for target in [&info, &global, &own] {
            let seed = if target == &info { b"corename = \"Rule\"\n".as_slice() } else { b"rule = \"yes\"\n".as_slice() };
            for (label, bytes) in crate::file_faults::faults(seed) {
                std::fs::write(&info, b"corename = \"Rule\"\n").unwrap();
                std::fs::write(&global, b"rule = \"yes\"\n").unwrap();
                std::fs::write(&own, b"rule = \"yes\"\n").unwrap();
                let _ = std::fs::remove_file(target);
                if let Some(bytes) = bytes { std::fs::write(target, bytes).unwrap(); }
                // A global options file is reached when no per-core file is there.
                if target == &global { std::fs::remove_file(&own).unwrap(); }
                let rows = retroarch_options_in(&core, &d);
                if label == "valid" { assert_eq!(rows, [("rule".to_string(), "yes".to_string())]); }
                assert!(rows.iter().all(|(name, _)| !name.trim().is_empty()), "{label}: unnamed option");
            }
        }
    }

    #[test]
    fn parses_retroarch_option_lines() {
        let o = parse_options("mupen64plus-43screensize = \"640x480\"\nbogus line\nflycast_internal_resolution = \"640x480\"\nempty = \"\"\n");
        assert_eq!(o, vec![("mupen64plus-43screensize".into(), "640x480".into()), ("flycast_internal_resolution".into(), "640x480".into()), ("empty".into(), "".into())]);
    }

    /// ROCKNIX's RK3566 `retroarch-core-options.cfg` sets `ppsspp_frameskip = "1"`, `ppsspp_auto_frameskip = "enabled"`,
    /// `ppsspp_frameskip_type = "Number of frames"` and `ppsspp_frame_duplication = "disabled"`. In PPSSPP's libretro core
    /// those hacks disable frame duplication while `libretro.cpp` never calls `g_frameTiming.PostSubmit()`, making 30 fps
    /// games run at 200% to 400% speed at 60 Hz. pocket-core must not inherit those keys from RetroArch, while keeping
    /// deliberate pocket-ui defaults (such as `BRICK_PPSSPP`), other RetroArch options, and explicit user choices.
    #[test]
    fn ppsspp_does_not_inherit_rk3566_retroarch_frameskip_or_frame_duplication_hacks() {
        use crate::core_options::{self, OptionDef, OptionSet};

        let def = |key: &str, values: &[&str], default: &str| OptionDef {
            key: key.into(),
            label: key.into(),
            values: values.iter().map(|v| (v.to_string(), v.to_string())).collect(),
            default: default.into(),
            visible: true,
            ..Default::default()
        };
        let ppsspp_defs = || {
            vec![
                def("ppsspp_frameskip", &["disabled", "1", "2", "3", "4", "5", "6", "7", "8"], "disabled"),
                def("ppsspp_frameskiptype", &["Number of frames", "Percent of FPS"], "Number of frames"),
                def("ppsspp_auto_frameskip", &["disabled", "enabled"], "disabled"),
                def("ppsspp_frame_duplication", &["enabled", "disabled"], "enabled"),
                def("ppsspp_internal_resolution", &["480x272", "960x544", "1440x816"], "480x272"),
                def("ppsspp_cpu_core", &["JIT", "IR JIT", "Interpreter"], "JIT"),
                def("ppsspp_fast_memory", &["enabled", "disabled"], "enabled"),
                def("ppsspp_spline_quality", &["High", "Medium", "Low"], "High"),
                def("ppsspp_skip_gpu_readbacks", &["disabled", "enabled"], "disabled"),
                def("ppsspp_backend", &["auto", "opengl", "vulkan"], "auto"),
            ]
        };

        let d = crate::testutil::TestDir::new("rk3566-ppsspp-ra");
        let (cores, ra) = (d.join("cores"), d.join("retroarch"));
        std::fs::create_dir_all(&cores).unwrap();
        std::fs::create_dir_all(&ra).unwrap();
        let ppsspp = cores.join("ppsspp_libretro.so");
        std::fs::write(&ppsspp, b"").unwrap();
        std::fs::write(cores.join("ppsspp_libretro.info"), b"corename = \"PPSSPP\"\n").unwrap();
        std::fs::write(
            ra.join("retroarch-core-options.cfg"),
            concat!(
                "ppsspp_backend = \"vulkan\"\n",
                "ppsspp_auto_frameskip = \"enabled\"\n",
                "ppsspp_frameskip = \"1\"\n",
                "ppsspp_frameskip_type = \"Number of frames\"\n",
                "ppsspp_internal_resolution = \"480x272\"\n",
                "ppsspp_fast_memory = \"enabled\"\n",
                "ppsspp_gpu_hardware_transform = \"enabled\"\n",
                "ppsspp_software_skinning = \"enabled\"\n",
                "ppsspp_lazy_texture_caching = \"enabled\"\n",
                "ppsspp_skip_gpu_readbacks = \"enabled\"\n",
                "ppsspp_texture_filtering = \"Auto\"\n",
                "ppsspp_texture_anisotropic_filtering = \"Off\"\n",
                "ppsspp_spline_quality = \"Low\"\n",
                "ppsspp_frame_duplication = \"disabled\"\n",
                "ppsspp_io_threading = \"enabled\"\n",
                "ppsspp_io_timing_method = \"Fast\"\n",
                "ppsspp_unsafe_func_replacements = \"enabled\"\n",
                "ppsspp_sound_speedhack = \"disabled\"\n",
            ),
        )
        .unwrap();

        let core_id = core_options::core_id(&ppsspp);
        let curated = core_options::curation(&core_id);
        let ra_opts = core_options::filter_retroarch(&core_id, retroarch_options_in(&ppsspp, &ra));
        assert!(ra_opts.iter().all(|(k, _)| k != "ppsspp_backend"), "RetroArch's ppsspp_backend=vulkan stays out of the import");
        let mut o = OptionSet::new(curated, &ra_opts);
        o.declare(vec![], ppsspp_defs());

        assert_eq!(o.get("ppsspp_frameskip"), Some("disabled"), "RK3566 frameskip hack must not leak in");
        assert_eq!(o.get("ppsspp_auto_frameskip"), Some("disabled"), "RK3566 auto_frameskip hack must not leak in");
        assert_eq!(o.get("ppsspp_frameskiptype"), Some("Number of frames"));
        assert_eq!(o.get("ppsspp_frame_duplication"), Some("enabled"), "RK3566 frame_duplication=disabled must not leak in");
        assert_eq!(o.get("ppsspp_spline_quality"), Some("Low"), "other RetroArch options stay inherited");
        assert_eq!(o.get("ppsspp_skip_gpu_readbacks"), Some("enabled"));
        // RG556 with an RK3566 card, 28.11.2026: RetroArch's "vulkan" made PPSSPP ask only for Vulkan, pocket-core refused it
        // and the PSP drew in software at 18 fps. It gets OpenGL (ES), the context pocket-core gives (`core_options::PPSSPP_GL`).
        assert_eq!(o.get("ppsspp_backend"), Some("opengl"), "RK3566's ppsspp_backend=vulkan must not leak in");
        assert!(o.snapshot().1.iter().all(|s| s.key != "ppsspp_backend"), "no Backend row: every other value ends in software");

        // Per-core PPSSPP.opt with the current key spelling (`ppsspp_frameskiptype`) is filtered the same way.
        let per_core = ra.join("config/PPSSPP/PPSSPP.opt");
        std::fs::create_dir_all(per_core.parent().unwrap()).unwrap();
        std::fs::write(
            &per_core,
            concat!(
                "ppsspp_frameskip = \"2\"\n",
                "ppsspp_frameskiptype = \"Percent of FPS\"\n",
                "ppsspp_auto_frameskip = \"enabled\"\n",
                "ppsspp_frame_duplication = \"disabled\"\n",
                "ppsspp_spline_quality = \"Medium\"\n",
            ),
        )
        .unwrap();
        let per_core_opts = core_options::filter_retroarch(&core_id, retroarch_options_in(&ppsspp, &ra));
        let mut o2 = OptionSet::new(curated, &per_core_opts);
        o2.declare(vec![], ppsspp_defs());
        assert_eq!(o2.get("ppsspp_frameskip"), Some("disabled"));
        assert_eq!(o2.get("ppsspp_frameskiptype"), Some("Number of frames"));
        assert_eq!(o2.get("ppsspp_auto_frameskip"), Some("disabled"));
        assert_eq!(o2.get("ppsspp_frame_duplication"), Some("enabled"));
        assert_eq!(o2.get("ppsspp_spline_quality"), Some("Medium"));

        // Explicit user-saved values still override defaults.
        let mut with_user = per_core_opts;
        with_user.push(("ppsspp_frameskip".into(), "3".into()));
        with_user.push(("ppsspp_frame_duplication".into(), "disabled".into()));
        let mut o3 = OptionSet::new(curated, &with_user);
        o3.declare(vec![], ppsspp_defs());
        assert_eq!(o3.get("ppsspp_frameskip"), Some("3"));
        assert_eq!(o3.get("ppsspp_frame_duplication"), Some("disabled"));

        // Other 3D cores keep all of their RetroArch options untouched.
        let yaba = cores.join("yabasanshiro_libretro.so");
        std::fs::write(&yaba, b"").unwrap();
        std::fs::write(cores.join("yabasanshiro_libretro.info"), b"corename = \"YabaSanshiro\"\n").unwrap();
        let yaba_opt = ra.join("config/YabaSanshiro/YabaSanshiro.opt");
        std::fs::create_dir_all(yaba_opt.parent().unwrap()).unwrap();
        std::fs::write(&yaba_opt, "yabasanshiro_frameskip = \"disabled\"\n").unwrap();
        assert_eq!(retroarch_options_in(&yaba, &ra), vec![("yabasanshiro_frameskip".into(), "disabled".into())]);
    }

    #[test]
    // One test for everything that touches the global state, so parallel tests can't interleave.
    fn set_hw_render_and_frames() {
        let _l = TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(!video_refresh(std::ptr::null(), 320, 240), "NULL is a dupe, not a hardware frame");
        assert!(video_refresh(usize::MAX as *const c_void, 640, 480));
        assert_eq!(take_frame(), Some((640, 480)));
        assert_eq!(take_frame(), None, "a frame is taken once");

        reset();
        let mut cb: HwRenderCallback = unsafe { std::mem::zeroed() };
        cb.context_type = 6; // Vulkan
        assert_eq!(unsafe { environment(ENV_SET_HW_RENDER, &mut cb as *mut _ as *mut c_void) }, Some(false));
        assert!(requested().is_none());
        cb.context_type = CONTEXT_OPENGLES3;
        cb.depth = true;
        assert_eq!(unsafe { environment(ENV_SET_HW_RENDER, &mut cb as *mut _ as *mut c_void) }, Some(true));
        assert!(cb.get_current_framebuffer.is_some() && cb.get_proc_address.is_some());
        let r = requested().unwrap();
        assert_eq!((r.api, r.depth, r.stencil), (Api::Gles(3, 0), true, false));
        cb.context_type = CONTEXT_OPENGL_CORE;
        cb.version_major = 3;
        cb.version_minor = 3;
        assert_eq!(unsafe { environment(ENV_SET_HW_RENDER, &mut cb as *mut _ as *mut c_void) }, Some(true));
        assert_eq!(requested().unwrap().api, Api::Gl { major: 3, minor: 3, compat: false });
        let mut preferred: c_uint = 0;
        assert_eq!(unsafe { environment(ENV_GET_PREFERRED_HW_RENDER, &mut preferred as *mut _ as *mut c_void) }, Some(false), "no preference");
        assert_eq!(unsafe { environment(10, std::ptr::null_mut()) }, None);

        #[cfg(feature = "brick")]
        {
            let prev = std::env::var_os("POCKET_CORE_SOFTWARE");
            std::env::set_var("POCKET_CORE_SOFTWARE", "1");
            reset();
            let mut gl_core: HwRenderCallback = unsafe { std::mem::zeroed() };
            gl_core.context_type = CONTEXT_OPENGL_CORE;
            gl_core.version_major = 3;
            gl_core.version_minor = 3;
            let r_core = unsafe { environment(ENV_SET_HW_RENDER, &mut gl_core as *mut _ as *mut c_void) };
            let mut gl_compat: HwRenderCallback = unsafe { std::mem::zeroed() };
            gl_compat.context_type = CONTEXT_OPENGL;
            gl_compat.version_major = 3;
            gl_compat.version_minor = 0;
            let r_compat = unsafe { environment(ENV_SET_HW_RENDER, &mut gl_compat as *mut _ as *mut c_void) };
            let req_after_refusal = requested();
            let mut gles3: HwRenderCallback = unsafe { std::mem::zeroed() };
            gles3.context_type = CONTEXT_OPENGLES3;
            let r_gles3 = unsafe { environment(ENV_SET_HW_RENDER, &mut gles3 as *mut _ as *mut c_void) };
            let req_gles3 = requested();
            match prev {
                Some(v) => std::env::set_var("POCKET_CORE_SOFTWARE", v),
                None => std::env::remove_var("POCKET_CORE_SOFTWARE"),
            }
            assert_eq!(r_core, Some(false), "desktop GL core must be refused on GLES-only brick");
            assert_eq!(r_compat, Some(false), "desktop GL compat must be refused on GLES-only brick");
            assert!(req_after_refusal.is_none());
            assert_eq!(r_gles3, Some(true), "GLES 3 must be accepted so multi-API cores fall back");
            assert_eq!(req_gles3.unwrap().api, Api::Gles(3, 0));
        }
    }

    /// Panfrost (RG556 Mali-G57, RK3566, 2026-11-29): exiting Mupen64Plus-Next ran `context_destroy`
    /// without draining pending GPU work first, so `drm_gem_release` unmapped a shader BO before
    /// `panfrost_job_close` (EXECUTE page fault + 500 ms GPU reset stalling sway and pocket-ui).
    /// No test caught it because Mesa's software renderer on host never faults on async teardown
    /// and no test asserted the `glFinish` -> `context_destroy` order.
    #[test]
    fn teardown_finishes_gpu_before_and_after_context_destroy() {
        static EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
        unsafe extern "C" fn mock_gl_finish() {
            EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push("glFinish");
        }
        unsafe extern "C" fn mock_context_destroy() {
            EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push("context_destroy");
        }
        let record = |event: &'static str| EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push(event);
        let take = || std::mem::take(&mut *EVENTS.lock().unwrap_or_else(|e| e.into_inner()));

        unsafe extern "C" fn mock_gl_get_string_gles2(name: u32) -> *const u8 {
            match name {
                glow::VERSION => c"OpenGL ES 2.0".as_ptr().cast(),
                _ => c"".as_ptr().cast(),
            }
        }
        unsafe extern "C" fn mock_gl_get_string_gl33(name: u32) -> *const u8 {
            match name {
                glow::VERSION => c"3.3.0".as_ptr().cast(),
                _ => c"".as_ptr().cast(),
            }
        }
        unsafe extern "C" fn mock_gl_get_integerv(_name: u32, data: *mut i32) {
            if !data.is_null() {
                *data = 0;
            }
        }
        let make_mock_gl = |get_string: unsafe extern "C" fn(u32) -> *const u8| unsafe {
            // Only `glFinish` (plus glow's init queries) is provided so this also proves teardown
            // works on GLES 2.0 / GLES 3.x / desktop GL alike without GLES 3-only sync objects.
            glow::Context::from_loader_function(|name| match name {
                "glFinish" => mock_gl_finish as *const c_void,
                "glGetString" => get_string as *const c_void,
                "glGetIntegerv" => mock_gl_get_integerv as *const c_void,
                _ => std::ptr::null(),
            })
        };

        let _l = TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        take();

        for (label, gl) in [("GLES 2.0", make_mock_gl(mock_gl_get_string_gles2)), ("Desktop GL 3.3", make_mock_gl(mock_gl_get_string_gl33))] {
            // Core with `context_destroy`: activate -> finish -> destroy -> finish, once only.
            let mut destroyed = false;
            assert!(teardown_context(&mut destroyed, || { record("make_current"); Ok(()) }, &gl, Some(mock_context_destroy)), "{label}");
            assert_eq!(take(), ["make_current", "glFinish", "context_destroy", "glFinish"], "{label}");
            assert!(teardown_context(&mut destroyed, || { record("make_current"); Ok(()) }, &gl, Some(mock_context_destroy)), "{label}");
            assert!(take().is_empty(), "{label}: a second teardown call must be a no-op");

            // Post-unload final drain before EGL teardown.
            assert!(finish_context(|| { record("make_current"); Ok(()) }, &gl));
            assert_eq!(take(), ["make_current", "glFinish"], "{label}");
            assert!(!finish_context(|| { record("make_current"); Err("context lost".into()) }, &gl));
            assert_eq!(take(), ["make_current"], "{label}");

            // Core without `context_destroy`: GPU work is still drained before unloading/closing DRM.
            let mut destroyed = false;
            assert!(teardown_context(&mut destroyed, || { record("make_current"); Ok(()) }, &gl, None), "{label}");
            assert_eq!(take(), ["make_current", "glFinish"], "{label}");

            // Failed context activation: do not call GL or `context_destroy` on the wrong/missing context.
            let mut destroyed = false;
            assert!(!teardown_context(&mut destroyed, || { record("make_current"); Err("context lost".into()) }, &gl, Some(mock_context_destroy)), "{label}");
            assert_eq!(take(), ["make_current"], "{label}");

            // Brick/dArkOS entry point (`Request::destroy_context`) shares the same activation + `glFinish` barrier.
            #[cfg(feature = "brick")]
            {
                let req = Request {
                    api: Api::Gles(3, 0),
                    depth: false,
                    stencil: false,
                    bottom_left_origin: true,
                    context_reset: None,
                    context_destroy: Some(mock_context_destroy),
                };
                assert!(unsafe { req.destroy_context(|| { record("make_current"); Ok(()) }, &gl) }, "{label}");
                assert_eq!(take(), ["make_current", "glFinish", "context_destroy", "glFinish"], "{label}");
                assert!(!unsafe { req.destroy_context(|| { record("make_current"); Err("lost".into()) }, &gl) }, "{label}");
                assert_eq!(take(), ["make_current"], "{label}");
            }
        }
    }

    #[test]
    fn nodosumi_is_recognized_as_a_3d_core() {
        assert!(is_3d_core(std::path::Path::new("/cores/nodosumi_libretro.so")));
        assert!(is_3d_core(std::path::Path::new("nodosumi_libretro.so")));
        assert!(is_3d_core(std::path::Path::new("/cores/flycast_libretro.so")));
        assert!(!is_3d_core(std::path::Path::new("/cores/gambatte_libretro.so")));
    }
}

// The Brick (`brick_gles`): pocket-core there draws the picture on the CPU and gives a 3D core a context of its own on the vendor's EGL
// (no glutin display, no window). At the end of the file, so a build without the `brick` feature keeps every line where it was.
#[cfg(feature = "brick")]
impl Request {
    /// The core's `context_reset`, with its context current.
    ///
    /// # Safety
    /// The core's GL context is current on this thread.
    pub unsafe fn reset_context(&self) {
        if let Some(reset) = self.context_reset {
            reset();
        }
    }

    /// Activates the core's context, drains pending GPU work (`glFinish`), calls `context_destroy`,
    /// and drains once more. Returns `false` if `make_current` failed (context lost).
    ///
    /// # Safety
    /// When `make_current` returns `Ok(())`, the core's GL context matching `gl` is current on
    /// this thread.
    pub unsafe fn destroy_context(
        &self,
        make_current: impl FnOnce() -> Result<(), String>,
        gl: &glow::Context,
    ) -> bool {
        let mut once = false;
        teardown_context(&mut once, make_current, gl, self.context_destroy)
    }
}

/// The framebuffer the core draws into (`get_current_framebuffer`), set by `brick_gles`.
#[cfg(feature = "brick")]
pub fn set_framebuffer(name: u32) {
    FBO.store(name, Ordering::Relaxed);
}

/// A GLES 3 core with depth and stencil, drawing bottom-up, without callbacks (the tests of `brick_gles`).
#[cfg(all(test, feature = "brick"))]
pub(crate) fn test_request() -> Request {
    Request { api: Api::Gles(3, 0), depth: true, stencil: true, bottom_left_origin: true, context_reset: None, context_destroy: None }
}
