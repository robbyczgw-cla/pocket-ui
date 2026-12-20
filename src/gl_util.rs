//! GLES / OpenGL framebuffer invalidation helpers for tile-based deferred rendering (TBDR) GPUs
//! such as Mali-G31 (Panfrost and `libmali`), Mali-G52, PowerVR, and Adreno.
//!
//! Prefers core `glInvalidateFramebuffer` (OpenGL ES 3.0+, desktop OpenGL 4.3+, or
//! `GL_ARB_invalidate_subdata`) and falls back to `glDiscardFramebufferEXT` when
//! `GL_EXT_discard_framebuffer` is advertised (OpenGL ES 2.0 contexts). When neither entry point
//! is available, calls are safe no-ops.

use std::ffi::{c_char, c_void, CStr};

use glow::HasContext;

/// Default framebuffer depth attachment (`GL_DEPTH` / `GL_DEPTH_EXT`).
pub const DEFAULT_DEPTH: u32 = 0x1801;
/// Default framebuffer stencil attachment (`GL_STENCIL` / `GL_STENCIL_EXT`).
pub const DEFAULT_STENCIL: u32 = 0x1802;

type InvalidateFn = unsafe extern "C" fn(u32, i32, *const u32);

/// Which invalidation entry point is active for a GL context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidateMode {
    None,
    /// Core `glInvalidateFramebuffer` (GLES 3.0+, GL 4.3+, or `GL_ARB_invalidate_subdata`).
    Core,
    /// Extension `glDiscardFramebufferEXT` (`GL_EXT_discard_framebuffer`).
    DiscardExt,
}

#[derive(Clone, Copy, Default)]
enum Dispatch {
    #[default]
    None,
    Core(InvalidateFn),
    DiscardExt(InvalidateFn),
}

/// Resolved per-context framebuffer invalidation entry point.
#[derive(Clone, Copy, Default)]
pub struct FramebufferInvalidator {
    dispatch: Dispatch,
}

impl std::fmt::Debug for FramebufferInvalidator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FramebufferInvalidator").field("mode", &self.mode()).finish()
    }
}

impl FramebufferInvalidator {
    /// No-op invalidator.
    pub const fn none() -> Self {
        Self { dispatch: Dispatch::None }
    }

    /// Probes `gl` capabilities and resolves `glInvalidateFramebuffer` or `glDiscardFramebufferEXT`
    /// through `resolve`.
    pub fn probe(gl: &glow::Context, mut resolve: impl FnMut(&CStr) -> *const c_void) -> Self {
        let ver = gl.version();
        let ext = gl.supported_extensions();
        let has_core_spec = (ver.is_embedded && ver.major >= 3)
            || (!ver.is_embedded && (ver.major > 4 || (ver.major == 4 && ver.minor >= 3)))
            || ext.contains("GL_ARB_invalidate_subdata");
        if has_core_spec {
            let ptr = resolve(c"glInvalidateFramebuffer");
            if !ptr.is_null() {
                // SAFETY: `glInvalidateFramebuffer` has C ABI `void(GLenum, GLsizei, const GLenum*)`.
                let func: InvalidateFn = unsafe { std::mem::transmute(ptr) };
                return Self { dispatch: Dispatch::Core(func) };
            }
        }
        if ext.contains("GL_EXT_discard_framebuffer") {
            let ptr = resolve(c"glDiscardFramebufferEXT");
            if !ptr.is_null() {
                // SAFETY: `glDiscardFramebufferEXT` has C ABI `void(GLenum, GLsizei, const GLenum*)`.
                let func: InvalidateFn = unsafe { std::mem::transmute(ptr) };
                return Self { dispatch: Dispatch::DiscardExt(func) };
            }
        }
        Self::none()
    }

    /// Probes `gl` using the platform's EGL / GLES symbol resolver on Linux.
    pub fn for_context(gl: &glow::Context) -> Self {
        Self::probe(gl, resolve_egl_proc)
    }

    /// Which entry point is active.
    pub fn mode(&self) -> InvalidateMode {
        match self.dispatch {
            Dispatch::None => InvalidateMode::None,
            Dispatch::Core(_) => InvalidateMode::Core,
            Dispatch::DiscardExt(_) => InvalidateMode::DiscardExt,
        }
    }

    /// True when either `glInvalidateFramebuffer` or `glDiscardFramebufferEXT` is available.
    pub fn is_supported(&self) -> bool {
        !matches!(self.dispatch, Dispatch::None)
    }

    /// Invalidates `attachments` on `target` (safe no-op when unsupported or `attachments` is empty).
    ///
    /// # Safety
    /// The GL context this invalidator was probed for must be current on the calling thread, and
    /// `attachments` must be valid for the currently bound framebuffer on `target`.
    pub unsafe fn invalidate(&self, target: u32, attachments: &[u32]) {
        if attachments.is_empty() {
            return;
        }
        match self.dispatch {
            Dispatch::None => {}
            Dispatch::Core(func) => func(target, attachments.len() as i32, attachments.as_ptr()),
            Dispatch::DiscardExt(func) => {
                // Pure GLES 2.0 `GL_EXT_discard_framebuffer` only accepts `GL_FRAMEBUFFER`.
                let target = if target == glow::DRAW_FRAMEBUFFER || target == glow::READ_FRAMEBUFFER {
                    glow::FRAMEBUFFER
                } else {
                    target
                };
                func(target, attachments.len() as i32, attachments.as_ptr());
            }
        }
    }

    /// Discards `COLOR_ATTACHMENT0` on an FBO bound to `target` (before a full-area overwrite or
    /// after reading back an offscreen FBO) to skip unnecessary TBDR tile loads/stores.
    ///
    /// # Safety
    /// A non-default FBO with `COLOR_ATTACHMENT0` must be bound to `target` on the current context.
    pub unsafe fn invalidate_color(&self, target: u32) {
        self.invalidate(target, &[glow::COLOR_ATTACHMENT0]);
    }

    /// Discards the default framebuffer's auxiliary depth and stencil tile buffers before swapping.
    /// Attachments absent from the window config are harmlessly ignored per GLES 3.0 / EXT specs.
    ///
    /// # Safety
    /// The default framebuffer (`0`) must be bound to `GL_FRAMEBUFFER` on the current context.
    pub unsafe fn invalidate_default_depth_stencil(&self) {
        self.invalidate(glow::FRAMEBUFFER, &[DEFAULT_DEPTH, DEFAULT_STENCIL]);
    }

    /// Discards depth and/or stencil attachments on `fbo` after a 3D core render pass, preserving
    /// whatever framebuffer the core currently had bound.
    ///
    /// # Safety
    /// `gl` must be the current context owning `fbo`.
    pub unsafe fn invalidate_fbo_depth_stencil(
        &self,
        gl: &glow::Context,
        fbo: glow::Framebuffer,
        depth: bool,
        stencil: bool,
    ) {
        if !self.is_supported() || (!depth && !stencil) {
            return;
        }
        let (target, binding_pname) = match self.dispatch {
            Dispatch::Core(_) => (glow::DRAW_FRAMEBUFFER, glow::DRAW_FRAMEBUFFER_BINDING),
            Dispatch::DiscardExt(_) => (glow::FRAMEBUFFER, glow::FRAMEBUFFER_BINDING),
            Dispatch::None => return,
        };
        let old_fbo = gl.get_parameter_i32(binding_pname);
        let need_bind = old_fbo != fbo.0.get() as i32;
        if need_bind {
            gl.bind_framebuffer(target, Some(fbo));
        }
        match (depth, stencil) {
            (true, true) => self.invalidate(target, &[glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
            (true, false) => self.invalidate(target, &[glow::DEPTH_ATTACHMENT]),
            (false, true) => self.invalidate(target, &[glow::STENCIL_ATTACHMENT]),
            (false, false) => {}
        }
        if need_bind {
            let prev = std::num::NonZeroU32::new(old_fbo.max(0) as u32).map(glow::NativeFramebuffer);
            gl.bind_framebuffer(target, prev);
        }
    }
}

/// Resolves a GL/GLES entry point via `libEGL.so.1` (`eglGetProcAddress`) with a `libGLESv2.so.2`
/// `dlsym` fallback for drivers (such as `libmali`) where `eglGetProcAddress` only resolves extensions.
#[cfg(target_os = "linux")]
pub fn resolve_egl_proc(name: &CStr) -> *const c_void {
    use std::sync::OnceLock;
    type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;
    struct Loader {
        _egl: Option<libloading::Library>,
        egl_gpa: Option<GetProcAddress>,
        gles: Option<libloading::Library>,
    }
    // SAFETY: Library handles and function pointers loaded once for process lifetime are thread-safe to read.
    unsafe impl Send for Loader {}
    unsafe impl Sync for Loader {}

    static LOADER: OnceLock<Loader> = OnceLock::new();
    let loader = LOADER.get_or_init(|| unsafe {
        let egl = libloading::Library::new("libEGL.so.1").ok();
        let egl_gpa = egl.as_ref().and_then(|lib| lib.get::<GetProcAddress>(b"eglGetProcAddress").ok().map(|f| *f));
        let gles = libloading::Library::new("libGLESv2.so.2").ok();
        Loader { _egl: egl, egl_gpa, gles }
    });
    if let Some(gpa) = loader.egl_gpa {
        let p = unsafe { gpa(name.as_ptr()) };
        if !p.is_null() {
            return p;
        }
    }
    if let Some(gles) = &loader.gles {
        if let Ok(sym) = unsafe { gles.get::<*const c_void>(name.to_bytes_with_nul()) } {
            let p = *sym;
            if !p.is_null() {
                return p;
            }
        }
    }
    std::ptr::null()
}

#[cfg(not(target_os = "linux"))]
pub fn resolve_egl_proc(_name: &CStr) -> *const c_void {
    std::ptr::null()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Mutex;

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        BindFramebuffer { target: u32, fbo: u32 },
        Invalidate { target: u32, attachments: Vec<u32> },
        DiscardExt { target: u32, attachments: Vec<u32> },
    }

    static LOCK: Mutex<()> = Mutex::new(());
    static LOG: Mutex<Vec<Call>> = Mutex::new(Vec::new());
    static BOUND_DRAW: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" fn mock_invalidate(target: u32, count: i32, attachments: *const u32) {
        let slice = if count > 0 && !attachments.is_null() {
            std::slice::from_raw_parts(attachments, count as usize).to_vec()
        } else {
            Vec::new()
        };
        LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::Invalidate { target, attachments: slice });
    }

    unsafe extern "C" fn mock_discard_ext(target: u32, count: i32, attachments: *const u32) {
        let slice = if count > 0 && !attachments.is_null() {
            std::slice::from_raw_parts(attachments, count as usize).to_vec()
        } else {
            Vec::new()
        };
        LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::DiscardExt { target, attachments: slice });
    }

    unsafe extern "C" fn mock_bind_framebuffer(target: u32, fbo: u32) {
        if target == glow::DRAW_FRAMEBUFFER || target == glow::FRAMEBUFFER {
            BOUND_DRAW.store(fbo as i32, Ordering::Relaxed);
        }
        LOG.lock().unwrap_or_else(|e| e.into_inner()).push(Call::BindFramebuffer { target, fbo });
    }

    unsafe extern "C" fn mock_get_integerv(pname: u32, data: *mut i32) {
        if data.is_null() {
            return;
        }
        *data = match pname {
            glow::DRAW_FRAMEBUFFER_BINDING | glow::FRAMEBUFFER_BINDING => BOUND_DRAW.load(Ordering::Relaxed),
            glow::NUM_EXTENSIONS => 0,
            _ => 0,
        };
    }

    fn take_log() -> Vec<Call> {
        std::mem::take(&mut *LOG.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn mock_gl(version: &'static CStr, extensions: &'static CStr) -> glow::Context {
        thread_local! {
            static VER: std::cell::Cell<*const c_char> = const { std::cell::Cell::new(std::ptr::null()) };
            static EXT: std::cell::Cell<*const c_char> = const { std::cell::Cell::new(std::ptr::null()) };
        }
        VER.set(version.as_ptr());
        EXT.set(extensions.as_ptr());
        unsafe extern "C" fn get_string(name: u32) -> *const u8 {
            match name {
                glow::VERSION => VER.get().cast(),
                glow::EXTENSIONS => EXT.get().cast(),
                _ => c"".as_ptr().cast(),
            }
        }
        unsafe {
            glow::Context::from_loader_function(|name| match name {
                "glGetString" => get_string as *const c_void,
                "glGetIntegerv" => mock_get_integerv as *const c_void,
                "glBindFramebuffer" => mock_bind_framebuffer as *const c_void,
                _ => std::ptr::null(),
            })
        }
    }

    #[test]
    fn gles3_uses_core_gl_invalidate_framebuffer_and_preserves_fbo_binding() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        take_log();
        let gl = mock_gl(c"OpenGL ES 3.0 Mali-G31", c"GL_EXT_discard_framebuffer");
        let inv = FramebufferInvalidator::probe(&gl, |name| match name.to_bytes() {
            b"glInvalidateFramebuffer" => mock_invalidate as *const c_void,
            b"glDiscardFramebufferEXT" => mock_discard_ext as *const c_void,
            _ => std::ptr::null(),
        });
        assert_eq!(inv.mode(), InvalidateMode::Core);
        assert!(inv.is_supported());

        let core_fbo = glow::NativeFramebuffer(std::num::NonZeroU32::new(7).unwrap());
        BOUND_DRAW.store(3, Ordering::Relaxed);
        unsafe {
            inv.invalidate_fbo_depth_stencil(&gl, core_fbo, true, true);
            inv.invalidate_color(glow::DRAW_FRAMEBUFFER);
            inv.invalidate_default_depth_stencil();
        }
        assert_eq!(
            take_log(),
            vec![
                Call::BindFramebuffer { target: glow::DRAW_FRAMEBUFFER, fbo: 7 },
                Call::Invalidate {
                    target: glow::DRAW_FRAMEBUFFER,
                    attachments: vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT],
                },
                Call::BindFramebuffer { target: glow::DRAW_FRAMEBUFFER, fbo: 3 },
                Call::Invalidate {
                    target: glow::DRAW_FRAMEBUFFER,
                    attachments: vec![glow::COLOR_ATTACHMENT0],
                },
                Call::Invalidate {
                    target: glow::FRAMEBUFFER,
                    attachments: vec![DEFAULT_DEPTH, DEFAULT_STENCIL],
                },
            ]
        );
        // When the target FBO is already bound, skip redundant binds and handle depth-only.
        BOUND_DRAW.store(7, Ordering::Relaxed);
        unsafe { inv.invalidate_fbo_depth_stencil(&gl, core_fbo, true, false) };
        assert_eq!(
            take_log(),
            vec![Call::Invalidate {
                target: glow::DRAW_FRAMEBUFFER,
                attachments: vec![glow::DEPTH_ATTACHMENT],
            }]
        );
    }

    #[test]
    fn gles2_falls_back_to_ext_discard_framebuffer_with_gles2_target() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        take_log();
        let gl = mock_gl(c"OpenGL ES 2.0", c"GL_OES_depth24 GL_EXT_discard_framebuffer");
        let inv = FramebufferInvalidator::probe(&gl, |name| match name.to_bytes() {
            b"glDiscardFramebufferEXT" => mock_discard_ext as *const c_void,
            _ => std::ptr::null(),
        });
        assert_eq!(inv.mode(), InvalidateMode::DiscardExt);

        let core_fbo = glow::NativeFramebuffer(std::num::NonZeroU32::new(5).unwrap());
        BOUND_DRAW.store(0, Ordering::Relaxed);
        unsafe {
            inv.invalidate_fbo_depth_stencil(&gl, core_fbo, true, false);
            // DRAW_FRAMEBUFFER must normalize to GL_FRAMEBUFFER on GLES 2.0 EXT_discard_framebuffer.
            inv.invalidate_color(glow::DRAW_FRAMEBUFFER);
        }
        assert_eq!(
            take_log(),
            vec![
                Call::BindFramebuffer { target: glow::FRAMEBUFFER, fbo: 5 },
                Call::DiscardExt { target: glow::FRAMEBUFFER, attachments: vec![glow::DEPTH_ATTACHMENT] },
                Call::BindFramebuffer { target: glow::FRAMEBUFFER, fbo: 0 },
                Call::DiscardExt { target: glow::FRAMEBUFFER, attachments: vec![glow::COLOR_ATTACHMENT0] },
            ]
        );
    }

    #[test]
    fn unsupported_contexts_and_null_loaders_are_safe_noops() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        take_log();
        let gles2_plain = mock_gl(c"OpenGL ES 2.0", c"GL_OES_depth24");
        let inv1 = FramebufferInvalidator::probe(&gles2_plain, |_| mock_invalidate as *const c_void);
        assert_eq!(inv1.mode(), InvalidateMode::None);

        let gles3_null = mock_gl(c"OpenGL ES 3.0", c"GL_EXT_discard_framebuffer");
        let inv2 = FramebufferInvalidator::probe(&gles3_null, |_| std::ptr::null());
        assert_eq!(inv2.mode(), InvalidateMode::None);

        let gl33 = mock_gl(c"3.3.0 Mesa", c"");
        let inv3 = FramebufferInvalidator::probe(&gl33, |_| mock_invalidate as *const c_void);
        assert_eq!(inv3.mode(), InvalidateMode::None);

        let gl43 = mock_gl(c"4.3.0 Mesa", c"");
        let inv4 = FramebufferInvalidator::probe(&gl43, |n| match n.to_bytes() {
            b"glInvalidateFramebuffer" => mock_invalidate as *const c_void,
            _ => std::ptr::null(),
        });
        assert_eq!(inv4.mode(), InvalidateMode::Core);

        let fbo = glow::NativeFramebuffer(std::num::NonZeroU32::new(2).unwrap());
        for inv in [inv1, inv2, inv3] {
            unsafe {
                inv.invalidate_fbo_depth_stencil(&gles2_plain, fbo, true, true);
                inv.invalidate_color(glow::DRAW_FRAMEBUFFER);
                inv.invalidate_default_depth_stencil();
            }
        }
        assert!(take_log().is_empty(), "unsupported invalidators must emit zero GL calls");
    }
}
