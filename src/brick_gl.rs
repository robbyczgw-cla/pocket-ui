//! The Brick's GPU through its vendor's EGL (docs/TRIMUI-BRICK.md, "The GPU"). The system's `libEGL` and `libGLESv2` are opened by
//! name on the device and never shipped. `Egl` is the context on a window kind; `Presenter` puts a whole client picture on the
//! screen through a texture: what `pocket-fb --gl` does instead of copying to fb0, and what `brick-egl --panel` measures.
//!
//! PVR's Null WSI draws straight into pages of fb0 and pans between them (read 2026-11-02: `fb0/pan` moves from 0,0 to 0,768 during a
//! run, the visible page holds the GL picture), so a swap is a real flip without a copy. The Smart Pro S's Mali-G57 has no Null WSI:
//! its window is a GBM surface scanned out through DRM/KMS (`gbm`, `brick_gbm`). Only behind the `brick` feature.

use std::ffi::{c_void, CStr, CString};
use std::os::fd::{AsRawFd, BorrowedFd};

use glow::HasContext;
use libloading::Library;
use crate::damage::Rows;

type Handle = *mut c_void;
const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_WINDOW_BIT: i32 = 4;
const EGL_PBUFFER_BIT: i32 = 1;
const EGL_OPENGL_ES2_BIT: i32 = 4;
const EGL_OPENGL_ES3_BIT: i32 = 0x40;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
pub const EGL_CONTEXT_LOST: i32 = 0x300e;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_QUERIES: [(&str, i32); 4] = [("EGL_VENDOR", 0x3053), ("EGL_VERSION", 0x3054), ("EGL_CLIENT_APIS", 0x308D), ("EGL_EXTENSIONS", 0x3055)];

/// `libEGL.so.1`, then the Mali blob, which exports EGL itself (the Smart Pro S firmware has no `libEGL.so.1`). Only what
/// `BRICK_EGL_LIB` names when it is set (the test of a system without the library).
pub fn egl_libraries() -> Vec<String> {
    named_or_mali("BRICK_EGL_LIB", "libEGL.so.1")
}

/// `libGLESv2.so.2`, then the Mali blob; only what `BRICK_GLES_LIB` names when it is set.
pub fn gles_libraries() -> Vec<String> {
    named_or_mali("BRICK_GLES_LIB", "libGLESv2.so.2")
}

fn named_or_mali(var: &str, usual: &str) -> Vec<String> {
    match std::env::var(var) {
        Ok(named) if !named.is_empty() => vec![named],
        _ => crate::brick_gbm::with_mali(var, usual),
    }
}

const EGL_NATIVE_VISUAL_ID: i32 = 0x302E;
const EGL_EXTENSIONS: i32 = 0x3055;
const EGL_PLATFORM_GBM_KHR: u32 = 0x31D7;

/// The native window ARM's Mali fbdev blobs take (`struct fbdev_window { unsigned short width; unsigned short height; }`,
/// `EGL/fbdev_window.h`): the Mali-G31 r20p0 driver of BaseOS on H700 (AArch64) and standard SDL mali fbdev drivers hand over the
/// same 4 bytes. A wider or reordered struct would make the blob read the height from the wrong place.
#[repr(C)]
struct FbdevWindow {
    width: u16,
    height: u16,
}
const _: () = assert!(std::mem::size_of::<FbdevWindow>() == 4 && std::mem::align_of::<FbdevWindow>() == 2);

/// Where the set-up stopped: the step, the exit code `brick-egl` ends with, what the system said.
#[derive(Debug)]
pub struct Failure {
    pub step: String,
    pub code: i32,
    pub detail: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.step, self.detail)
    }
}

fn failure(step: &str, code: i32, detail: impl std::fmt::Display) -> Failure {
    Failure { step: step.into(), code, detail: detail.to_string() }
}

/// One symbol of a library, as the function type the caller says. A symbol that's missing is a failure with its name.
macro_rules! sym {
    ($lib:expr, $name:literal, $ty:ty) => {{
        // SAFETY: the type is EGL's own signature for this name.
        *unsafe { $lib.get::<$ty>(concat!($name, "\0").as_bytes()) }.map_err(|e| failure($name, 11, e))?
    }};
}

/// What EGL draws into besides its own surfaces: the DRM display (`gbm`) or a render-node device (`gbm-pbuffer`).
enum Native {
    None,
    Scanout(std::cell::RefCell<crate::brick_gbm::Kms>),
    Render(crate::brick_gbm::Offscreen),
}

impl Native {
    fn device(&self) -> Option<*mut c_void> {
        match self {
            Native::None => None,
            Native::Scanout(k) => Some(k.borrow().device()),
            Native::Render(o) => Some(o.device()),
        }
    }
}

/// An EGL display, context and surface, current on this thread until dropped.
pub struct Egl {
    pub gl: glow::Context,
    /// False when only GLES 2 was to be had.
    pub es3: bool,
    display: Handle,
    /// Null for a surfaceless context (`gbm-pbuffer` on a driver without pbuffers).
    surface: Handle,
    context: Handle,
    /// A small pbuffer beside a window surface (`add_pbuffer`), null until made: where the context is current between `on_window`s.
    pbuffer: Handle,
    /// Which surface is currently bound to `context` on this thread (None: not known), avoiding redundant `eglMakeCurrent` calls.
    current_surface: std::cell::Cell<Option<Handle>>,
    config: Handle,
    /// EGL's extension string, space-separated.
    extensions: String,
    create_pbuffer: unsafe extern "C" fn(Handle, Handle, *const i32) -> Handle,
    swap: unsafe extern "C" fn(Handle, Handle) -> u32,
    get_error: unsafe extern "C" fn() -> i32,
    make_current: unsafe extern "C" fn(Handle, Handle, Handle, Handle) -> u32,
    destroy_surface: unsafe extern "C" fn(Handle, Handle) -> u32,
    destroy_context: unsafe extern "C" fn(Handle, Handle) -> u32,
    terminate: unsafe extern "C" fn(Handle) -> u32,
    get_proc: unsafe extern "C" fn(*const std::ffi::c_char) -> *const c_void,
    // Last: the function pointers above live in these. `native` goes before the libraries it was loaded beside.
    native: Native,
    _native: Box<FbdevWindow>,
    _egl: Library,
    _gles: Library,
}

/// Picks the best EGL config index from a list of `(red, green, blue, alpha)` channel bit sizes.
///
/// Per EGL 1.4/1.5 sorting rules, `eglChooseConfig` sorts larger requested RGB totals first, so a query
/// specifying `R5 G6 B5` returns `R10 G10 B10 A2` ahead of `R8 G8 B8 A8` on Mali-G31 r20p0. 10-bit
/// surfaces break cores (such as GLideN64 on N64) that assume 8-bit colour channels and 8-bit alpha.
/// Preference order: exact `(8, 8, 8, 8)` > exact `(8, 8, 8, 0)` > any `<= 8`-bit config with
/// `>= 8`-bit RGB > any `<= 8`-bit config (e.g. `5/6/5`) > first available config as last resort.
pub fn pick_config(rgba_bits: &[(i32, i32, i32, i32)]) -> Option<usize> {
    let rank = |(r, g, b, a): &(i32, i32, i32, i32)| -> u8 {
        match (*r, *g, *b, *a) {
            (8, 8, 8, 8) => 0,
            (8, 8, 8, 0) => 1,
            (r, g, b, a) if r == 8 && g == 8 && b == 8 && a <= 8 => 2,
            (r, g, b, a) if r <= 8 && g <= 8 && b <= 8 && a <= 8 => 3,
            _ => 4,
        }
    };
    rgba_bits
        .iter()
        .enumerate()
        .min_by_key(|&(idx, bits)| (rank(bits), idx))
        .map(|(idx, _)| idx)
}

impl Egl {
    /// `window`: `null` (PVR's Null WSI, the screen), `fbdev` (`{ u16 width, u16 height }`, Mali fbdev), `pbuffer` (off
    /// screen, for a computer or 3D core), `gbm` (the screen through DRM/KMS and GBM: the Smart Pro S, `brick_gbm::Kms`) or
    /// `gbm-pbuffer` (off screen on a GBM render device, surfaceless where the driver has no pbuffer). Every step goes to `say`.
    pub fn open(window: &str, (w, h): (i32, i32), say: &mut dyn FnMut(String)) -> Result<Egl, Failure> {
        let (egl, egl_name) = crate::brick_gbm::open_first(&egl_libraries()).map_err(|e| failure("libEGL.so.1", 10, e))?;
        let (gles, gles_name) = crate::brick_gbm::open_first(&gles_libraries()).map_err(|e| failure("libGLESv2.so.2", 10, e))?;
        say(format!("libraries loaded ({egl_name}, {gles_name})"));

        let get_display = sym!(egl, "eglGetDisplay", unsafe extern "C" fn(*mut c_void) -> Handle);
        let initialize = sym!(egl, "eglInitialize", unsafe extern "C" fn(Handle, *mut i32, *mut i32) -> u32);
        let query = sym!(egl, "eglQueryString", unsafe extern "C" fn(Handle, i32) -> *const std::ffi::c_char);
        let bind_api = sym!(egl, "eglBindAPI", unsafe extern "C" fn(u32) -> u32);
        let choose = sym!(egl, "eglChooseConfig", unsafe extern "C" fn(Handle, *const i32, *mut Handle, i32, *mut i32) -> u32);
        let get_attrib = sym!(egl, "eglGetConfigAttrib", unsafe extern "C" fn(Handle, Handle, i32, *mut i32) -> u32);
        let create_context = sym!(egl, "eglCreateContext", unsafe extern "C" fn(Handle, Handle, Handle, *const i32) -> Handle);
        let create_window = sym!(egl, "eglCreateWindowSurface", unsafe extern "C" fn(Handle, Handle, *mut c_void, *const i32) -> Handle);
        let create_pbuffer = sym!(egl, "eglCreatePbufferSurface", unsafe extern "C" fn(Handle, Handle, *const i32) -> Handle);
        let make_current = sym!(egl, "eglMakeCurrent", unsafe extern "C" fn(Handle, Handle, Handle, Handle) -> u32);
        let swap = sym!(egl, "eglSwapBuffers", unsafe extern "C" fn(Handle, Handle) -> u32);
        let swap_interval = sym!(egl, "eglSwapInterval", unsafe extern "C" fn(Handle, i32) -> u32);
        let get_error = sym!(egl, "eglGetError", unsafe extern "C" fn() -> i32);
        let get_proc = sym!(egl, "eglGetProcAddress", unsafe extern "C" fn(*const std::ffi::c_char) -> *const c_void);
        let destroy_surface = sym!(egl, "eglDestroySurface", unsafe extern "C" fn(Handle, Handle) -> u32);
        let destroy_context = sym!(egl, "eglDestroyContext", unsafe extern "C" fn(Handle, Handle) -> u32);
        let terminate = sym!(egl, "eglTerminate", unsafe extern "C" fn(Handle) -> u32);

        let error = || format!("EGL error 0x{:x}", unsafe { get_error() });
        let null: Handle = std::ptr::null_mut();
        let gbm = window == "gbm" || window == "gbm-pbuffer";
        let native = match window {
            "gbm" => Native::Scanout(std::cell::RefCell::new(crate::brick_gbm::Kms::open((w, h), &mut *say).map_err(|e| failure("DRM/GBM display", 40, e))?)),
            "gbm-pbuffer" => Native::Render(crate::brick_gbm::Offscreen::open(&mut *say).map_err(|e| failure("GBM render device", 41, e))?),
            _ => Native::None,
        };
        let mut fbdev = Box::new(FbdevWindow { width: w as u16, height: h as u16 });
        // SAFETY: every call below is plain EGL in its documented order; each result is checked before it's used, and the
        // native window lives as long as the surface (`_native`, `native`).
        unsafe {
            let display = match native.device() {
                // `eglGetPlatformDisplayEXT` is an extension: only `eglGetProcAddress` has it (the blob does not export the name).
                Some(device) => {
                    let platform = get_proc(c"eglGetPlatformDisplayEXT".as_ptr());
                    let by_platform = if platform.is_null() {
                        null
                    } else {
                        let f: unsafe extern "C" fn(u32, *mut c_void, *const i32) -> Handle = std::mem::transmute(platform);
                        f(EGL_PLATFORM_GBM_KHR, device, std::ptr::null())
                    };
                    if by_platform.is_null() {
                        say("no eglGetPlatformDisplayEXT display; eglGetDisplay(gbm device)".into());
                        get_display(device)
                    } else {
                        by_platform
                    }
                }
                None => get_display(null),
            };
            if display.is_null() {
                return Err(failure("eglGetDisplay", 12, error()));
            }
            let (mut major, mut minor) = (0, 0);
            if initialize(display, &mut major, &mut minor) == 0 {
                return Err(failure("eglInitialize", 13, error()));
            }
            say(format!("EGL {major}.{minor}"));
            for (name, q) in EGL_QUERIES {
                let s = query(display, q);
                if !s.is_null() {
                    say(format!("{name}: {}", CStr::from_ptr(s).to_string_lossy()));
                }
            }
            let extensions = query(display, EGL_EXTENSIONS);
            let extensions = if extensions.is_null() { String::new() } else { CStr::from_ptr(extensions).to_string_lossy().into_owned() };
            bind_api(EGL_OPENGL_ES_API);
            let mut es3 = true;
            let mut surfaceless = false;
            let config = match &native {
                Native::Scanout(kms) => {
                    let formats = kms.borrow().formats();
                    let picked = [EGL_OPENGL_ES3_BIT, EGL_OPENGL_ES2_BIT].into_iter().find_map(|renderable| {
                        formats.iter().find_map(|format| {
                            let alpha = if *format == crate::brick_gbm::GBM_FORMAT_ARGB8888 { 8 } else { 0 };
                            let attrs = [EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RENDERABLE_TYPE, renderable, EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, alpha, EGL_NONE];
                            let mut configs = [null; 64];
                            let mut count = 0;
                            if choose(display, attrs.as_ptr(), configs.as_mut_ptr(), configs.len() as i32, &mut count) == 0 || count <= 0 {
                                return None;
                            }
                            let configs = &configs[..count as usize];
                            let visuals: Vec<Option<u32>> = configs
                                .iter()
                                .map(|c| {
                                    let mut v = 0;
                                    (get_attrib(display, *c, EGL_NATIVE_VISUAL_ID, &mut v) != 0).then_some(v as u32)
                                })
                                .collect();
                            let i = crate::brick_gbm::pick_config(&visuals, *format)?;
                            if let Err(e) = kms.borrow_mut().make_surface(*format) {
                                say(e);
                                return None;
                            }
                            Some((configs[i], *format, renderable))
                        })
                    });
                    let Some((config, format, renderable)) = picked else {
                        terminate(display);
                        return Err(failure("eglChooseConfig", 14, format!("no config with the native visual of {}", formats.iter().map(|f| crate::brick_gbm::fourcc_name(*f)).collect::<Vec<_>>().join("/"))));
                    };
                    es3 = renderable == EGL_OPENGL_ES3_BIT;
                    say(format!("GBM format {}", crate::brick_gbm::fourcc_name(format)));
                    config
                }
                _ => {
                    let kind = if matches!(window, "pbuffer" | "gbm-pbuffer") { EGL_PBUFFER_BIT } else { EGL_WINDOW_BIT };
                    let pick_for = |surface_kind: i32, renderable: i32| -> Option<Handle> {
                        let mut configs = [null; 64];
                        // Ask for R8 G8 B8 A8 first, falling back to R5 G6 B5, and choose from all matching configs
                        // via `pick_config` so EGL's largest-RGB sort never hands us R10 G10 B10 A2 over R8 G8 B8 A8.
                        let queries = [
                            [EGL_SURFACE_TYPE, surface_kind, EGL_RENDERABLE_TYPE, renderable, EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE],
                            [EGL_SURFACE_TYPE, surface_kind, EGL_RENDERABLE_TYPE, renderable, EGL_RED_SIZE, 5, EGL_GREEN_SIZE, 6, EGL_BLUE_SIZE, 5, EGL_NONE, EGL_NONE, EGL_NONE],
                        ];
                        for attrs in queries {
                            let mut count = 0;
                            if choose(display, attrs.as_ptr(), configs.as_mut_ptr(), configs.len() as i32, &mut count) != 0 && count > 0 {
                                let n = (count as usize).min(configs.len());
                                let bits: Vec<(i32, i32, i32, i32)> = configs[..n]
                                    .iter()
                                    .map(|&cfg| {
                                        let attr = |a: i32| {
                                            let mut v = 0;
                                            get_attrib(display, cfg, a, &mut v);
                                            v
                                        };
                                        (attr(EGL_RED_SIZE), attr(EGL_GREEN_SIZE), attr(EGL_BLUE_SIZE), attr(EGL_ALPHA_SIZE))
                                    })
                                    .collect();
                                if let Some(best) = pick_config(&bits) {
                                    return Some(configs[best]);
                                }
                            }
                        }
                        None
                    };
                    let mut found = pick_for(kind, EGL_OPENGL_ES3_BIT);
                    if found.is_none() {
                        say(format!("no GLES 3 config ({}), trying GLES 2", error()));
                        es3 = false;
                        found = pick_for(kind, EGL_OPENGL_ES2_BIT);
                    }
                    // A render device without pbuffers: any config, and the context current on no surface (its own framebuffers).
                    if found.is_none() && window == "gbm-pbuffer" && crate::brick_gbm::has_extension(query(display, EGL_EXTENSIONS), "EGL_KHR_surfaceless_context") {
                        say("no pbuffer config; surfaceless".into());
                        surfaceless = true;
                        es3 = true;
                        found = pick_for(0, EGL_OPENGL_ES3_BIT);
                        if found.is_none() {
                            es3 = false;
                            found = pick_for(0, EGL_OPENGL_ES2_BIT);
                        }
                    }
                    match found {
                        Some(c) => c,
                        None => {
                            terminate(display);
                            return Err(failure("eglChooseConfig", 14, error()));
                        }
                    }
                }
            };
            let size = |attr: i32| {
                let mut v = 0;
                get_attrib(display, config, attr, &mut v);
                v
            };
            say(format!("config R{} G{} B{} A{}", size(EGL_RED_SIZE), size(EGL_GREEN_SIZE), size(EGL_BLUE_SIZE), size(EGL_ALPHA_SIZE)));
            let mut context = create_context(display, config, null, [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE].as_ptr());
            if context.is_null() {
                say(format!("no GLES 3 context ({})", error()));
                es3 = false;
                context = create_context(display, config, null, [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE].as_ptr());
                if context.is_null() {
                    terminate(display);
                    return Err(failure("eglCreateContext", 15, error()));
                }
            }
            let surface = match (window, &native) {
                (_, Native::Scanout(kms)) => {
                    let native_window = kms.borrow().surface_handle();
                    create_window(display, config, native_window, [EGL_NONE].as_ptr())
                }
                ("gbm-pbuffer", _) if surfaceless => null,
                ("gbm-pbuffer", _) => {
                    let p = create_pbuffer(display, config, [EGL_WIDTH, w, EGL_HEIGHT, h, EGL_NONE].as_ptr());
                    if p.is_null() && crate::brick_gbm::has_extension(query(display, EGL_EXTENSIONS), "EGL_KHR_surfaceless_context") {
                        say(format!("no pbuffer ({}); surfaceless", error()));
                        surfaceless = true;
                    }
                    p
                }
                ("pbuffer", _) => create_pbuffer(display, config, [EGL_WIDTH, w, EGL_HEIGHT, h, EGL_NONE].as_ptr()),
                ("fbdev", _) => create_window(display, config, (&mut *fbdev as *mut FbdevWindow).cast(), [EGL_NONE].as_ptr()),
                _ => create_window(display, config, null, [EGL_NONE].as_ptr()),
            };
            if surface.is_null() && !surfaceless {
                let detail = error();
                destroy_context(display, context);
                terminate(display);
                return Err(failure("create surface", 16, detail));
            }
            if make_current(display, surface, surface, context) == 0 {
                let detail = error();
                if !surface.is_null() {
                    destroy_surface(display, surface);
                }
                destroy_context(display, context);
                terminate(display);
                return Err(failure("eglMakeCurrent", 17, detail));
            }
            say(format!("context current on a {window} {}", if surfaceless { "context without a surface" } else { "window" }));
            if !gbm {
                swap_interval(display, 1);
            }
            let gl = glow::Context::from_loader_function(|name| {
                let c = CString::new(name).unwrap();
                let p = get_proc(c.as_ptr());
                if !p.is_null() {
                    return p;
                }
                gles.get::<*const c_void>(c.as_bytes_with_nul()).map_or(std::ptr::null(), |s| *s)
            });
            for (name, v) in [("GL_VERSION", glow::VERSION), ("GL_RENDERER", glow::RENDERER), ("GL_VENDOR", glow::VENDOR), ("GL_SHADING_LANGUAGE_VERSION", glow::SHADING_LANGUAGE_VERSION)] {
                say(format!("{name}: {}", gl.get_parameter_string(v)));
            }
            Ok(Egl { gl, es3, display, surface, context, pbuffer: null, current_surface: std::cell::Cell::new(Some(surface)), config, extensions, create_pbuffer, swap, get_error, make_current, destroy_surface, destroy_context, terminate, get_proc, native, _native: fbdev, _egl: egl, _gles: gles })
        }
    }

    /// Off screen on a GBM render device (`gbm-pbuffer`): what `alloc_dmabuf` needs.
    pub fn on_render_device(&self) -> bool {
        matches!(self.native, Native::Render(_))
    }

    /// Memory for a picture the GPU draws and another process shows (`brick_gbm::DmaBo`): only with `gbm-pbuffer`.
    pub fn alloc_dmabuf(&self, size: (u32, u32)) -> Result<crate::brick_gbm::DmaBo, String> {
        match &self.native {
            Native::Render(o) => o.alloc(size),
            _ => Err("no GBM render device on this window".into()),
        }
    }

    /// The mode chosen when opening the DRM display. No new connector query is needed.
    pub fn scanout_mode(&self) -> Option<crate::brick_gbm::ModeInfo> {
        match &self.native {
            Native::Scanout(k) => Some(k.borrow().route.mode),
            _ => None,
        }
    }

    /// The size of the screen's mode when this context scans out through DRM (`gbm`), else None: the size the caller gave.
    pub fn scanout_size(&self) -> Option<(i32, i32)> {
        self.scanout_mode().map(|mode| mode.size())
    }

    /// Cancel a wait for a missing page-flip event during shutdown.
    pub fn set_flip_stop(&self, stop: &'static std::sync::atomic::AtomicBool) {
        if let Native::Scanout(k) = &self.native {
            k.borrow_mut().flip_stop = Some(stop);
        }
    }

    /// Another program takes the display (a native port): with `gbm` our DRM master role goes and frames stop reaching the screen
    /// until `reclaim_display`. Nothing to do on the other windows.
    pub fn release_display(&self) {
        if let Native::Scanout(k) = &self.native {
            k.borrow_mut().release_display();
        }
    }

    /// The display is ours again; with `gbm` the next frame sets the mode.
    pub fn reclaim_display(&self) {
        if let Native::Scanout(k) = &self.native {
            k.borrow_mut().reclaim_display();
        }
    }

    /// Another `glow::Context` on the same EGL context, for a renderer that wants to own one (`brick_picture`). They share every GL
    /// object and state; the caller keeps its own bindings straight.
    pub fn another_gl(&self) -> glow::Context {
        // SAFETY: the loader is `eglGetProcAddress` and the GLES library, both alive in `self`, which outlives the context.
        unsafe {
            glow::Context::from_loader_function(|name| {
                let c = CString::new(name).unwrap();
                let p = (self.get_proc)(c.as_ptr());
                if !p.is_null() {
                    return p;
                }
                self._gles.get::<*const c_void>(c.as_bytes_with_nul()).map_or(std::ptr::null(), |s| *s)
            })
        }
    }

    /// A 16x16 pbuffer beside the window surface; the context is current on it from now on, on the window only between
    /// `on_window(true)` and `on_window(false)`. The Brick's 3D core runs on it as on the read-back's pbuffer: what a core draws or reads
    /// on framebuffer 0 behind its frontend's back is then that small empty surface, not the screen's last picture (`brick_gles`).
    pub fn add_pbuffer(&mut self) -> Result<(), String> {
        if self.pbuffer.is_null() {
            // SAFETY: display and config are alive; the attribute list ends with EGL_NONE.
            let p = unsafe { (self.create_pbuffer)(self.display, self.config, [EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE].as_ptr()) };
            if p.is_null() {
                return Err(format!("pbuffer: EGL error 0x{:x}", unsafe { (self.get_error)() }));
            }
            self.pbuffer = p;
        }
        self.on_window(false)
    }

    /// The context current on the window surface (true) or on the pbuffer (`add_pbuffer`, false), returning the EGL error code on failure.
    pub fn on_window_with_code(&self, window: bool) -> Result<(), (i32, String)> {
        let surface = if window || self.pbuffer.is_null() { self.surface } else { self.pbuffer };
        if self.current_surface.get() == Some(surface) {
            return Ok(());
        }
        // SAFETY: display, surfaces and context are alive for as long as `self`.
        if unsafe { (self.make_current)(self.display, surface, surface, self.context) } == 0 {
            self.current_surface.set(None);
            let code = unsafe { (self.get_error)() };
            return Err((code, format!("eglMakeCurrent: EGL error 0x{code:x}")));
        }
        self.current_surface.set(Some(surface));
        Ok(())
    }

    /// Re-validates the context binding unconditionally (used during teardown to detect silent context loss).
    pub fn ensure_offscreen_current(&self) -> Result<(), String> {
        self.current_surface.set(None);
        self.on_window(false)
    }

    /// The context current on the window surface (true) or on the pbuffer (`add_pbuffer`, false).
    pub fn on_window(&self, window: bool) -> Result<(), String> {
        self.on_window_with_code(window).map_err(|(_, e)| e)
    }

    /// The frame to the screen: EGL's swap, and with `gbm` the page flip (`brick_gbm::Kms::present`). A context without a surface
    /// has nothing to swap.
    pub fn swap_with_code(&self) -> Result<(), (i32, String)> {
        if self.surface.is_null() {
            return Ok(());
        }
        // SAFETY: display and surface are alive and current for as long as `self`.
        if unsafe { (self.swap)(self.display, self.surface) } == 0 {
            let code = unsafe { (self.get_error)() };
            return Err((code, format!("eglSwapBuffers: EGL error 0x{code:x}")));
        }
        if let Native::Scanout(k) = &self.native {
            k.borrow_mut().present().map_err(|e| (EGL_BAD_NATIVE_WINDOW, e))?;
        }
        Ok(())
    }

    pub fn swap(&self) -> Result<(), String> {
        self.swap_with_code().map_err(|(_, e)| e)
    }

    /// After a swap that worked: where the picture is. With a display of our own its CRTC and framebuffer, None when it
    /// reached none (another program has the display); elsewhere the window's owner shows it.
    pub fn on_screen(&self) -> Option<String> {
        match &self.native {
            Native::Scanout(k) => k.borrow().on_screen().map(|(crtc, fb)| format!("CRTC {crtc}, buffer {fb}")),
            _ => Some("the window's own page".into()),
        }
    }
}

const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: i32 = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: i32 = 0x3444;

/// A picture in memory the GPU can reach, as EGL takes it: one plane of 32-bit pixels.
pub struct DmabufDesc<'a> {
    pub fd: BorrowedFd<'a>,
    pub fourcc: u32,
    pub size: (u32, u32),
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
}

/// EGL's and GLES's calls that make a texture of a `DmabufDesc`, good for as long as the `Egl` they were loaded from.
pub struct DmabufApi {
    create_image: unsafe extern "C" fn(Handle, Handle, u32, *mut c_void, *const i32) -> Handle,
    destroy_image: unsafe extern "C" fn(Handle, Handle) -> u32,
    image_target_texture: unsafe extern "C" fn(u32, Handle),
    /// Whether EGL takes a modifier; without that it reads the driver's own idea of the layout.
    modifiers: bool,
}

impl DmabufApi {
    /// The error names the extension or the function this system lacks.
    pub fn load(egl: &Egl) -> Result<DmabufApi, String> {
        let has = |name: &str| egl.extensions.split_ascii_whitespace().any(|e| e == name);
        for name in ["EGL_KHR_image_base", "EGL_EXT_image_dma_buf_import"] {
            if !has(name) {
                return Err(format!("no {name}"));
            }
        }
        if !egl.gl.supported_extensions().contains("GL_OES_EGL_image") {
            return Err("no GL_OES_EGL_image".into());
        }
        let get = |name: &CStr| {
            // SAFETY: the libraries are loaded and `name` is NUL-terminated.
            let p = unsafe { (egl.get_proc)(name.as_ptr()) };
            if p.is_null() { Err(format!("no {}", name.to_string_lossy())) } else { Ok(p) }
        };
        let (create, destroy, target) = (get(c"eglCreateImageKHR")?, get(c"eglDestroyImageKHR")?, get(c"glEGLImageTargetTexture2DOES")?);
        // SAFETY: the types are the extensions' own signatures for these names, which the system says it has.
        Ok(unsafe {
            DmabufApi {
                create_image: std::mem::transmute::<*const c_void, unsafe extern "C" fn(Handle, Handle, u32, *mut c_void, *const i32) -> Handle>(create),
                destroy_image: std::mem::transmute::<*const c_void, unsafe extern "C" fn(Handle, Handle) -> u32>(destroy),
                image_target_texture: std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32, Handle)>(target),
                modifiers: has("EGL_EXT_image_dma_buf_import_modifiers"),
            }
        })
    }

    /// The memory as a texture (NEAREST, edges clamped), which keeps it alive by itself: the descriptor stays the caller's, and the
    /// caller deletes the texture. What was bound to `TEXTURE_2D` is bound again afterwards.
    ///
    /// # Safety
    /// `egl` is the one this was loaded from, its context current on this thread.
    pub unsafe fn texture(&self, egl: &Egl, d: &DmabufDesc) -> Result<glow::Texture, String> {
        let gl = &egl.gl;
        let number = |v: u32| i32::try_from(v).map_err(|_| format!("a picture of {}x{}, {} bytes per row at {}", d.size.0, d.size.1, d.stride, d.offset));
        let mut attrs = vec![
            EGL_WIDTH, number(d.size.0)?, EGL_HEIGHT, number(d.size.1)?, EGL_LINUX_DRM_FOURCC_EXT, d.fourcc as i32,
            EGL_DMA_BUF_PLANE0_FD_EXT, d.fd.as_raw_fd(), EGL_DMA_BUF_PLANE0_OFFSET_EXT, number(d.offset)?, EGL_DMA_BUF_PLANE0_PITCH_EXT, number(d.stride)?,
        ];
        if self.modifiers {
            attrs.extend([EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, d.modifier as u32 as i32, EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (d.modifier >> 32) as i32]);
        }
        attrs.push(EGL_NONE);
        // Errors of before are not this picture's. A lost context reports without end.
        for _ in 0..16 {
            if gl.get_error() == glow::NO_ERROR {
                break;
            }
        }
        let null: Handle = std::ptr::null_mut();
        let image = (self.create_image)(egl.display, null, EGL_LINUX_DMA_BUF_EXT, null, attrs.as_ptr());
        if image.is_null() {
            return Err(format!("eglCreateImageKHR: EGL error 0x{:x}", (egl.get_error)()));
        }
        let was = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        let made = gl.create_texture().and_then(|texture| {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (what, value) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, what, value as i32);
            }
            (self.image_target_texture)(glow::TEXTURE_2D, image);
            let e = gl.get_error();
            gl.bind_texture(glow::TEXTURE_2D, was);
            if e == glow::NO_ERROR {
                return Ok(texture);
            }
            gl.delete_texture(texture);
            Err(format!("glEGLImageTargetTexture2DOES: GL error 0x{e:x}"))
        });
        (self.destroy_image)(egl.display, image);
        made
    }
}

/// The code a failed page flip reports through `swap_with_code` (EGL's own for a native window it cannot use).
pub const EGL_BAD_NATIVE_WINDOW: i32 = 0x300B;

impl Drop for Egl {
    fn drop(&mut self) {
        let null: Handle = std::ptr::null_mut();
        // SAFETY: what `open` made, once, in the order EGL wants; drain pending GPU work
        // (including anything submitted during core unload) before detaching and destroying.
        // With `gbm`: the CRTC as it was before the EGL surface goes, the GBM surface after it, the device and card last (`Kms`'s drop).
        unsafe {
            if self.on_window(false).is_ok() {
                self.gl.finish();
            }
            if (self.make_current)(self.display, null, null, null) == 0 {
                eprintln!("eglMakeCurrent: failed to release context (EGL error 0x{:x})", (self.get_error)());
            }
            if let Native::Scanout(k) = &self.native {
                k.borrow_mut().restore();
            }
            if !self.pbuffer.is_null() {
                (self.destroy_surface)(self.display, self.pbuffer);
            }
            if !self.surface.is_null() {
                (self.destroy_surface)(self.display, self.surface);
            }
            if let Native::Scanout(k) = &self.native {
                k.borrow_mut().drop_surface();
            }
            (self.destroy_context)(self.display, self.context);
            (self.terminate)(self.display);
        }
    }
}

/// Compiles and links, or loads a cached binary via `ProgramCache`, or says why not.
///
/// # Safety
/// A context is current on this thread.
pub unsafe fn program(gl: &glow::Context, vertex: &str, fragment: &str) -> Result<glow::Program, String> {
    crate::video_program::ProgramCache::for_context(gl).compile_or_load(gl, vertex, fragment)
}

/// One triangle over the whole viewport, from gl_VertexID. The texture's first row is the picture's top.
/// `uv_shifted` is computed per vertex so the fragment shader samples directly with hardware `CLAMP_TO_EDGE`
/// (a non-dependent texture read on PowerVR).
const VERTEX: &str = "#version 300 es\nuniform vec2 shift; out vec2 uv; out vec2 uv_shifted; void main() { vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0); uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5); uv_shifted = uv - shift; gl_Position = vec4(p, 0.0, 1.0); }";
/// wl_shm's XRGB8888 is B, G, R, X in memory, uploaded as RGBA without a conversion: the shader puts the channels back. `picture` is the
/// newest picture, slid by `shift` (a part of the screen; the edge repeats via `CLAMP_TO_EDGE`, as the CPU's `shift_row` does) and faded
/// towards the page colour `bg`; `mixing` shows it over the picture `before` (1 only the new one: a page transition; between: a crossfade
/// between two windows). `gain` and `gain_before` are each picture's Soft look (`Presenter::set_gain`): the colour temperature, night light
/// and extra dim that pocket-ui multiplied into every pixel on the CPU before (5 ms of a Brick frame), in highp, so it rounds as the CPU's
/// multiply does.
const FRAGMENT: &str = "#version 300 es\nprecision highp float; uniform sampler2D picture; uniform sampler2D before; uniform float fade; uniform vec3 bg; uniform float mixing; uniform vec3 gain; uniform vec3 gain_before; in vec2 uv; in vec2 uv_shifted; out vec4 colour; void main() { vec3 now = mix(texture(picture, uv_shifted).bgr, bg, fade) * gain; vec3 col = mixing < 1.0 ? mix(texture(before, uv).bgr * gain_before, now, mixing) : now; colour = vec4(col, 1.0); }";

/// No Soft look: every channel times one (`Look::multipliers`' fixed point).
pub const NO_GAIN: [u32; 3] = [65536; 3];

/// How a frame shows the pictures: the newest at rest is `Look::STILL`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The newest picture moved by this many pixels (right and down).
    pub shift: (i32, i32),
    /// 0 the picture, 1 the page colour.
    pub fade: f32,
    /// The page colour, 0xRRGGBB.
    pub bg: u32,
    /// 1 the newest picture only, 0 the one before only.
    pub mixing: f32,
}

impl Look {
    pub const STILL: Look = Look { shift: (0, 0), fade: 0.0, bg: 0, mixing: 1.0 };
}

/// A client's XRGB8888 picture through a texture onto the surface, and the picture before it for a crossfade.
pub struct Presenter {
    pub egl: Egl,
    screen: (i32, i32),
    program: glow::Program,
    texture: glow::Texture,
    /// The picture shown before `texture` (`keep_previous`).
    previous: glow::Texture,
    /// The texture's size, what the last client sent.
    size: (i32, i32),
    previous_size: (i32, i32),
    /// The Soft look of `texture` and of `previous`, 16-bit fixed point per channel.
    gain: [u32; 3],
    previous_gain: [u32; 3],
    /// Whose picture `texture` and `previous` hold (`upload_rows`: a window's own number), so a window's next picture can replace
    /// only the rows it changed; None: something else, the next upload is whole.
    holds: Option<u64>,
    previous_holds: Option<u64>,
    uniforms: [Option<glow::UniformLocation>; 8],
    /// Last-uploaded per-compose uniforms so steady-state frames skip redundant `glUniform*` calls.
    last_shift: Option<[u32; 2]>,
    last_fade: Option<u32>,
    last_bg: Option<u32>,
    last_mixing: Option<u32>,
    last_gain: Option<[u32; 3]>,
    last_prev_gain: Option<[u32; 3]>,
}

impl Presenter {
    pub fn new(window: &str, screen: (i32, i32), say: &mut dyn FnMut(String)) -> Result<Presenter, Failure> {
        let egl = Egl::open(window, screen, say)?;
        // Through DRM the surface is the panel's mode (`brick_gbm::check_mode`); pictures still go top left.
        let screen = egl.scanout_size().unwrap_or(screen);
        if !egl.es3 {
            return Err(failure("GLES 3", 3, "only GLES 2 here"));
        }
        // SAFETY: the context of `egl` is current on this thread for as long as the Presenter lives.
        unsafe {
            let gl = &egl.gl;
            let program = program(gl, VERTEX, FRAGMENT).map_err(|e| failure("shaders", 18, e))?;
            let mut textures = [None, None];
            for t in &mut textures {
                let texture = gl.create_texture().map_err(|e| failure("texture", 19, e))?;
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (what, value) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, what, value as i32);
                }
                // A black pixel until a picture comes: a crossfade from nothing fades from black.
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[0, 0, 0, 255]));
                *t = Some(texture);
            }
            gl.use_program(Some(program));
            let uniforms = ["picture", "before", "shift", "fade", "bg", "mixing", "gain", "gain_before"].map(|n| gl.get_uniform_location(program, n));
            gl.uniform_1_i32(uniforms[0].as_ref(), 0);
            gl.uniform_1_i32(uniforms[1].as_ref(), 1);
            Ok(Presenter {
                egl,
                screen,
                program,
                texture: textures[0].unwrap(),
                previous: textures[1].unwrap(),
                size: (1, 1),
                previous_size: (1, 1),
                gain: NO_GAIN,
                previous_gain: NO_GAIN,
                holds: None,
                previous_holds: None,
                uniforms,
                last_shift: None,
                last_fade: None,
                last_bg: None,
                last_mixing: None,
                last_gain: None,
                last_prev_gain: None,
            })
        }
    }

    /// Restore scan-out on the next swap, even if the client has sent no new damage.
    pub fn resume_scanout(&mut self) {
        if let Native::Scanout(k) = &self.egl.native {
            k.borrow_mut().resume();
            self.holds = None;
            self.previous_holds = None;
        }
    }

    /// The picture on show becomes the one before; the next upload goes into the other texture.
    pub fn keep_previous(&mut self) {
        std::mem::swap(&mut self.texture, &mut self.previous);
        std::mem::swap(&mut self.size, &mut self.previous_size);
        std::mem::swap(&mut self.gain, &mut self.previous_gain);
        std::mem::swap(&mut self.holds, &mut self.previous_holds);
    }

    /// The Soft look of the picture uploaded last (`NO_GAIN`: none), drawn from the next `compose` on.
    pub fn set_gain(&mut self, gain: [u32; 3]) {
        self.gain = gain;
    }

    /// Uploads the picture (top left, what is larger than the screen is cut). No drawing.
    pub fn upload(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize) -> Result<(), String> {
        self.upload_rows(pixels, width, height, stride, None, &Rows::All).map(|_| ())
    }

    /// Uploads `rows` of window `whose` picture (`upload`): only those rows when the texture holds that window's picture before
    /// this one at this size, else the whole picture. The whole 1024x768 cost 6.8-7.9 ms on the Brick, memory-bound beside
    /// pocket-ui's paint (BRICK-60FPS.md). Returns the rows it uploaded.
    pub fn upload_rows(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize, whose: Option<u64>, rows: &Rows) -> Result<u32, String> {
        let (w, h) = ((width as i32).min(self.screen.0), (height as i32).min(self.screen.1));
        if w <= 0 || h <= 0 || stride < width as usize * 4 || stride % 4 != 0 {
            return Err(format!("a picture of {width}x{height}, {stride} bytes per row"));
        }
        if pixels.len() < stride * (h as usize - 1) + w as usize * 4 {
            return Err(format!("{} bytes for {w}x{h} at {stride} per row", pixels.len()));
        }
        // SAFETY: the context is current; the checks above keep the upload inside `pixels`.
        unsafe {
            let gl = &self.egl.gl;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, (stride / 4) as i32);
            let partial = self.size == (w, h) && whose.is_some() && self.holds == whose && *rows != Rows::All;
            let mut uploaded = h as u32;
            if self.size != (w, h) {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(pixels));
                self.size = (w, h);
            } else if partial {
                uploaded = 0;
                for (a, b) in rows.spans(h as u32) {
                    let from = a as usize * stride;
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, a as i32, w, (b - a) as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(&pixels[from..]));
                    uploaded += b - a;
                }
            } else {
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(pixels));
            }
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            self.holds = whose;
            Ok(uploaded)
        }
    }

    /// Draws the newest picture as `look` says, black around a picture smaller than the screen. No swap.
    pub fn compose(&mut self, look: Look) -> Result<(), String> {
        let (w, h) = self.size;
        // SAFETY: the context is current.
        unsafe {
            let gl = &self.egl.gl;
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.previous));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            let u = &self.uniforms;
            let shift = [look.shift.0 as f32 / w.max(1) as f32, look.shift.1 as f32 / h.max(1) as f32];
            let shift_bits = shift.map(f32::to_bits);
            if self.last_shift != Some(shift_bits) {
                gl.uniform_2_f32(u[2].as_ref(), shift[0], shift[1]);
                self.last_shift = Some(shift_bits);
            }
            let fade_bits = look.fade.to_bits();
            if self.last_fade != Some(fade_bits) {
                gl.uniform_1_f32(u[3].as_ref(), look.fade);
                self.last_fade = Some(fade_bits);
            }
            if self.last_bg != Some(look.bg) {
                let c = |s: u32| ((look.bg >> s) & 0xff) as f32 / 255.0;
                gl.uniform_3_f32(u[4].as_ref(), c(16), c(8), c(0));
                self.last_bg = Some(look.bg);
            }
            let mixing_bits = look.mixing.to_bits();
            if self.last_mixing != Some(mixing_bits) {
                gl.uniform_1_f32(u[5].as_ref(), look.mixing);
                self.last_mixing = Some(mixing_bits);
            }
            if self.last_gain != Some(self.gain) {
                let now = self.gain.map(|v| v as f32 / 65536.0);
                gl.uniform_3_f32(u[6].as_ref(), now[0], now[1], now[2]);
                self.last_gain = Some(self.gain);
            }
            if self.last_prev_gain != Some(self.previous_gain) {
                let was = self.previous_gain.map(|v| v as f32 / 65536.0);
                gl.uniform_3_f32(u[7].as_ref(), was[0], was[1], was[2]);
                self.last_prev_gain = Some(self.previous_gain);
            }
            compose_pass(gl, self.screen, (w, h), self.egl.es3);
            #[cfg(debug_assertions)]
            match gl.get_error() {
                glow::NO_ERROR => Ok(()),
                e => Err(format!("GL error 0x{e:x}")),
            }
            #[cfg(not(debug_assertions))]
            Ok(())
        }
    }

    /// Upload and draw at rest, no swap (the panel test draws over it).
    pub fn draw(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize) -> Result<(), String> {
        self.upload(pixels, width, height, stride)?;
        self.compose(Look::STILL)
    }

    pub fn show(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize) -> Result<(), String> {
        self.draw(pixels, width, height, stride)?;
        self.egl.swap()
    }

    /// The whole surface in one colour, swapped.
    pub fn flood(&mut self, (r, g, b): (u8, u8, u8)) -> Result<(), String> {
        // SAFETY: the context is current.
        unsafe {
            let c = |v: u8| f32::from(v) / 255.0;
            self.egl.gl.clear_color(c(r), c(g), c(b), 1.0);
            self.egl.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        self.egl.swap()
    }

    /// The drawn picture as XRGB8888, top row first: the test on a computer, whose pbuffer goes to no screen.
    pub fn read_xrgb(&self) -> Vec<u8> {
        let (w, h) = (self.screen.0 as usize, self.screen.1 as usize);
        let mut rgba = vec![0u8; w * h * 4];
        // SAFETY: the context is current; the buffer holds the whole surface.
        unsafe {
            self.egl.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut rgba));
        }
        let mut out = Vec::with_capacity(rgba.len());
        for row in rgba.chunks_exact(w * 4).rev() {
            for p in row.chunks_exact(4) {
                out.extend_from_slice(&[p[2], p[1], p[0], 0]);
            }
        }
        out
    }
}

/// Minimal GL interface for [`compose_pass`] so the TBDR clear and invalidate sequence can be verified with a mock GL recorder.
trait TbdrComposeGl {
    unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32);
    unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32);
    unsafe fn clear_color_buffer(&self);
    unsafe fn draw_fullscreen_triangle(&self);
    unsafe fn invalidate_depth_stencil(&self);
}

impl TbdrComposeGl for glow::Context {
    unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32) {
        self.viewport(x, y, w, h);
    }

    unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32) {
        self.clear_color(r, g, b, a);
    }

    unsafe fn clear_color_buffer(&self) {
        self.clear(glow::COLOR_BUFFER_BIT);
    }

    unsafe fn draw_fullscreen_triangle(&self) {
        self.draw_arrays(glow::TRIANGLES, 0, 3);
    }

    unsafe fn invalidate_depth_stencil(&self) {
        self.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::DEPTH, glow::STENCIL]);
    }
}

/// Executes the TBDR compose render pass: unconditionally clears the colour buffer at pass start
/// (preventing a ~180 MB/s RAM tile load on PowerVR GE8300 even when `picture == screen`), draws the
/// picture at its top-left viewport, and invalidates unused depth/stencil attachments on GLES 3.
unsafe fn compose_pass<G: TbdrComposeGl>(gl: &G, screen: (i32, i32), picture: (i32, i32), es3: bool) {
    gl.set_viewport(0, 0, screen.0, screen.1);
    gl.set_clear_color(0.0, 0.0, 0.0, 1.0);
    gl.clear_color_buffer();
    // Top left: GL's origin is the bottom left.
    gl.set_viewport(0, screen.1 - picture.1, picture.0, picture.1);
    gl.draw_fullscreen_triangle();
    if es3 {
        gl.invalidate_depth_stencil();
    }
    gl.set_viewport(0, 0, screen.0, screen.1);
}

#[cfg(test)]
mod tests {
    use super::{compose_pass, TbdrComposeGl};
    use std::cell::RefCell;

    #[derive(Debug, PartialEq)]
    enum Op {
        Viewport(i32, i32, i32, i32),
        ClearColor([u8; 4]),
        ClearColorBuffer,
        DrawTriangle,
        InvalidateDepthStencil,
    }

    #[derive(Default)]
    struct MockComposeGl {
        ops: RefCell<Vec<Op>>,
    }

    impl TbdrComposeGl for MockComposeGl {
        unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32) {
            self.ops.borrow_mut().push(Op::Viewport(x, y, w, h));
        }

        unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32) {
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            self.ops.borrow_mut().push(Op::ClearColor([q(r), q(g), q(b), q(a)]));
        }

        unsafe fn clear_color_buffer(&self) {
            self.ops.borrow_mut().push(Op::ClearColorBuffer);
        }

        unsafe fn draw_fullscreen_triangle(&self) {
            self.ops.borrow_mut().push(Op::DrawTriangle);
        }

        unsafe fn invalidate_depth_stencil(&self) {
            self.ops.borrow_mut().push(Op::InvalidateDepthStencil);
        }
    }

    #[test]
    fn compose_pass_clears_color_and_invalidates_depth_stencil_even_at_fullscreen() {
        let gl = MockComposeGl::default();
        unsafe { compose_pass(&gl, (1024, 768), (1024, 768), true) };
        assert_eq!(
            *gl.ops.borrow(),
            vec![
                Op::Viewport(0, 0, 1024, 768),
                Op::ClearColor([0, 0, 0, 255]),
                Op::ClearColorBuffer,
                Op::Viewport(0, 0, 1024, 768),
                Op::DrawTriangle,
                Op::InvalidateDepthStencil,
                Op::Viewport(0, 0, 1024, 768),
            ],
            "fullscreen compose must still clear colour to avoid a PowerVR TBDR tile load"
        );
    }

    /// Mali fbdev (`struct fbdev_window { unsigned short width, height; }`): 4 bytes, width at offset 0, height at 2, in the
    /// machine's byte order, for every BaseOS panel (640x480, 720x480, 720x720 and the RG28XX's 480x640).
    #[test]
    fn fbdev_window_matches_the_mali_blob_layout_on_every_baseos_panel() {
        assert_eq!(std::mem::size_of::<super::FbdevWindow>(), 4);
        assert_eq!(std::mem::align_of::<super::FbdevWindow>(), 2);
        for (w, h) in [(640u16, 480u16), (720, 480), (720, 720), (480, 640)] {
            let win = super::FbdevWindow { width: w, height: h };
            // SAFETY: a repr(C) struct of two u16 has no padding (checked above); reading its 4 bytes is defined.
            let bytes: [u8; 4] = unsafe { std::mem::transmute_copy(&win) };
            assert_eq!(u16::from_ne_bytes([bytes[0], bytes[1]]), w, "width first");
            assert_eq!(u16::from_ne_bytes([bytes[2], bytes[3]]), h, "height second");
        }
    }

    #[test]
    fn compose_pass_letterboxes_smaller_picture_at_top_left_and_respects_gles2() {
        let gl = MockComposeGl::default();
        unsafe { compose_pass(&gl, (1024, 768), (640, 480), false) };
        assert_eq!(
            *gl.ops.borrow(),
            vec![
                Op::Viewport(0, 0, 1024, 768),
                Op::ClearColor([0, 0, 0, 255]),
                Op::ClearColorBuffer,
                Op::Viewport(0, 288, 640, 480),
                Op::DrawTriangle,
                Op::Viewport(0, 0, 1024, 768),
            ]
        );
    }

    #[test]
    fn egl_config_selection_prefers_r8g8b8a8_over_r10g10b10a2() {
        use super::pick_config;
        // Mali-G31 r20p0 sorts R10 G10 B10 A2 ahead of R8 G8 B8 A8; pick_config must choose R8 G8 B8 A8.
        assert_eq!(pick_config(&[(10, 10, 10, 2), (8, 8, 8, 8), (5, 6, 5, 0)]), Some(1));
        assert_eq!(pick_config(&[(10, 10, 10, 2), (8, 8, 8, 0), (8, 8, 8, 8)]), Some(2));
        // Without RGBA8, prefer RGB8 (A0) and then 5/6/5 over 10-bit surfaces.
        assert_eq!(pick_config(&[(10, 10, 10, 2), (8, 8, 8, 0), (5, 6, 5, 0)]), Some(1));
        assert_eq!(pick_config(&[(10, 10, 10, 2), (5, 6, 5, 0)]), Some(1));
        // Only if the driver offers nothing <= 8-bit per channel do we fall back to 10-bit.
        assert_eq!(pick_config(&[(10, 10, 10, 2)]), Some(0));
        assert_eq!(pick_config(&[]), None);
    }
}
