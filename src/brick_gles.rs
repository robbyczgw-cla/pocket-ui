//! 3D cores on the Brick (docs/TRIMUI-BRICK.md, "3D cores"): N64, PSP and Dreamcast cores render with GLES. pocket-core on the Brick
//! draws the picture on the CPU (`soft_screen`) into a window of `pocket-fb`, which has the screen, so the core gets a GLES 3 context of
//! its own on the vendor's EGL with an off-screen surface: it renders into our framebuffer (`hw_render`'s `get_current_framebuffer`), and
//! each frame is read back into an ordinary picture. From there everything is as for a 2D core: the window, scaling, the pause menu's
//! picture, save-state previews. The context is current on pocket-core's main thread, where the core runs. The log's `[hw] … frames read
//! back` line splits the time into the read (with the wait for the GPU) and the conversion. Only behind `brick`.

use std::ffi::{c_char, c_uint, c_void};
use std::time::{Duration, Instant};

use glow::HasContext;
use libloading::Library;

use crate::brick_gl::{Egl, EGL_CONTEXT_LOST};
use crate::hw_render::{self, Api, Request};
use crate::libretro::{Frame, PIXEL_XRGB8888};

const ENV_SET_HW_RENDER: c_uint = 14;
type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// The start of `struct retro_hw_render_callback`, up to the field we replace.
#[repr(C)]
struct CallbackHead {
    context_type: c_uint,
    context_reset: Option<unsafe extern "C" fn()>,
    get_current_framebuffer: Option<unsafe extern "C" fn() -> usize>,
    get_proc_address: Option<GetProcAddress>,
}

/// What `get_proc_address` hands a core: the GLES library's own symbol first (an EGL 1.4 like the Brick's need not return core
/// functions from `eglGetProcAddress`), else EGL's, which has the extensions. pocket-core also exports it as
/// `eglGetProcAddress` (`src/bin/pocket_core.rs`): cores that ask EGL directly instead of the frontend (PPSSPP's GLES 3 loader,
/// `gl3stubInit`) get the same answer. The vendor's own function is reached through its library handle, never by name.
///
/// # Safety
/// `name` is null or a NUL-terminated string.
pub unsafe extern "C" fn get_proc_address(name: *const c_char) -> *const c_void {
    static LIBS: std::sync::OnceLock<(Option<Library>, Option<(Library, GetProcAddress)>)> = std::sync::OnceLock::new();
    if name.is_null() {
        return std::ptr::null();
    }
    let (gles, egl) = LIBS.get_or_init(|| {
        // The Smart Pro S has neither name: its Mali blob exports GLES and EGL itself (`brick_gl::egl_libraries`).
        let gles = crate::brick_gbm::open_first(&crate::brick_gl::gles_libraries()).ok().map(|(l, _)| l);
        let egl = crate::brick_gbm::open_first(&crate::brick_gl::egl_libraries()).ok().and_then(|(l, _)| {
            let f = *l.get::<GetProcAddress>(b"eglGetProcAddress").ok()?;
            Some((l, f))
        });
        (gles, egl)
    });
    let bytes = std::ffi::CStr::from_ptr(name).to_bytes_with_nul();
    if let Some(p) = gles.as_ref().and_then(|l| l.get::<*const c_void>(bytes).ok()).map(|s| *s).filter(|p| !p.is_null()) {
        return p;
    }
    egl.as_ref().map_or(std::ptr::null(), |(_, f)| f(name))
}

/// Whether new colour textures the core makes get their memory cleared (`tex_storage_2d`): the N64 core's GLideN64 (`core_loading`).
static CLEAR_NEW_TEXTURES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `tex_storage_2d` clears new textures for `id`: enabled by default for N64 GLideN64/ParaLLEl cores on
/// PowerVR GE8300 boards (`Board::is_powervr`) and BaseOS devices (`board == None`) unless `POCKET_CORE_BRICK_TEXZERO=0`.
/// On Mali-G57 (`Board::SmartProS`) it is off by default unless explicitly requested via `POCKET_CORE_BRICK_TEXZERO=1`.
pub fn texzero_wanted(id: &str, var: Option<&std::ffi::OsStr>, board: Option<crate::brick_profile::Board>) -> bool {
    if !matches!(id, "mupen64plus_next" | "parallel_n64") {
        return false;
    }
    match var {
        Some(v) => v != "0",
        None => board.is_none_or(crate::brick_profile::Board::is_powervr),
    }
}

/// The core about to load (its id, `core_options::core_id`). For N64 GLideN64/ParaLLEl cores on PowerVR and BaseOS
/// boards, newly allocated picture textures are zero-cleared (`tex_storage_2d`).
pub fn core_loading(id: &str) {
    let on = texzero_wanted(id, std::env::var_os("POCKET_CORE_BRICK_TEXZERO").as_deref(), crate::brick_profile::board());
    CLEAR_NEW_TEXTURES.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The cores' `glTexStorage2D` (exported by pocket-core, `src/bin/pocket_core.rs`; GLideN64 reaches it through libretro's glsm as a
/// plain symbol). GLideN64 makes a texture for each picture the N64 draws and doesn't clear it (`FrameBuffer::init`), and shows
/// what the game never draws there: the lines and columns around many N64 pictures. Desktop drivers give zeroed memory; the Brick's
/// PowerVR driver gives memory as it was, old pictures and noise, which showed in the black frame around Super Mario 64's and
/// Banjo-Kazooie's pictures (Brick, 2026-11-26). So a new colour texture of picture size is black from the start, once, when made.
///
/// # Safety
/// A GL context is current; GL's contract for the arguments.
pub unsafe extern "C" fn tex_storage_2d(target: u32, levels: i32, internal: u32, width: i32, height: i32) {
    type TexStorage2d = unsafe extern "C" fn(u32, i32, u32, i32, i32);
    type GetIntegerv = unsafe extern "C" fn(u32, *mut i32);
    type PixelStorei = unsafe extern "C" fn(u32, i32);
    type BindBuffer = unsafe extern "C" fn(u32, u32);
    type TexSubImage2d = unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    static FNS: std::sync::OnceLock<Option<(TexStorage2d, GetIntegerv, PixelStorei, BindBuffer, TexSubImage2d)>> = std::sync::OnceLock::new();
    let fns = FNS.get_or_init(|| {
        let get = |n: &[u8]| get_proc_address(n.as_ptr().cast());
        let p = [get(b"glTexStorage2D\0"), get(b"glGetIntegerv\0"), get(b"glPixelStorei\0"), get(b"glBindBuffer\0"), get(b"glTexSubImage2D\0")];
        // SAFETY: GL's own signatures for these names.
        (!p.iter().any(|f| f.is_null())).then(|| unsafe {
            (
                std::mem::transmute::<*const c_void, TexStorage2d>(p[0]),
                std::mem::transmute::<*const c_void, GetIntegerv>(p[1]),
                std::mem::transmute::<*const c_void, PixelStorei>(p[2]),
                std::mem::transmute::<*const c_void, BindBuffer>(p[3]),
                std::mem::transmute::<*const c_void, TexSubImage2d>(p[4]),
            )
        })
    });
    let Some((storage, get_integer, pixel_store, bind_buffer, sub_image)) = *fns else { return };
    storage(target, levels, internal, width, height);
    let Some((format, kind, bytes)) = picture_clear(CLEAR_NEW_TEXTURES.load(std::sync::atomic::Ordering::Relaxed), target, internal, width, height) else {
        return;
    };
    let zeros = vec![0u8; width as usize * height as usize * bytes];
    // The unpack state as the core has it, set to plain rows from our memory for the upload and put back.
    let names = [glow::UNPACK_ALIGNMENT, glow::UNPACK_ROW_LENGTH, glow::UNPACK_SKIP_ROWS, glow::UNPACK_SKIP_PIXELS];
    let mut kept = [0i32; 4];
    for (n, k) in names.iter().zip(kept.iter_mut()) {
        get_integer(*n, k);
    }
    let mut buffer = 0i32;
    get_integer(glow::PIXEL_UNPACK_BUFFER_BINDING, &mut buffer);
    bind_buffer(glow::PIXEL_UNPACK_BUFFER, 0);
    for (n, v) in names.iter().zip([1, 0, 0, 0]) {
        pixel_store(*n, v);
    }
    sub_image(target, 0, 0, 0, width, height, format, kind, zeros.as_ptr().cast());
    for (n, v) in names.iter().zip(kept) {
        pixel_store(*n, v);
    }
    bind_buffer(glow::PIXEL_UNPACK_BUFFER, buffer as u32);
    static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 6 {
        eprintln!("[hw] the core's new {width}x{height} picture texture cleared");
    }
}

/// Whether `tex_storage_2d` clears a new texture, and how (format, type, bytes a pixel for the upload of zeros): only for the core
/// that wants it (`on`), a 2D colour texture of picture size (at least 256x128: GLideN64's pictures, never its small N64 textures,
/// which it fills itself). Depth and anything else stays as the driver made it.
pub fn picture_clear(on: bool, target: u32, internal: u32, width: i32, height: i32) -> Option<(u32, u32, usize)> {
    if !on || target != glow::TEXTURE_2D || width < 256 || height < 128 {
        return None;
    }
    match internal {
        glow::RGBA8 => Some((glow::RGBA, glow::UNSIGNED_BYTE, 4)),
        glow::RGB8 => Some((glow::RGB, glow::UNSIGNED_BYTE, 3)),
        glow::RGBA4 => Some((glow::RGBA, glow::UNSIGNED_SHORT_4_4_4_4, 2)),
        glow::RGB5_A1 => Some((glow::RGBA, glow::UNSIGNED_SHORT_5_5_5_1, 2)),
        glow::RGB565 => Some((glow::RGB, glow::UNSIGNED_SHORT_5_6_5, 2)),
        _ => None,
    }
}

/// After `hw_render` answered a command (`libretro::environment`): a granted `SET_HW_RENDER` gets our `get_proc_address`.
///
/// # Safety
/// `data` is what libretro.h specifies for `cmd`.
pub unsafe fn after_environment(cmd: c_uint, data: *mut c_void, granted: bool) {
    if cmd == ENV_SET_HW_RENDER && granted && !data.is_null() && std::env::var_os("POCKET_CORE_SOFTWARE").is_some() {
        (*(data as *mut CallbackHead)).get_proc_address = Some(get_proc_address);
    }
}

/// The core's context, its framebuffer and the read-back.
pub struct BrickGles {
    egl: Egl,
    request: Request,
    fbo: glow::Framebuffer,
    /// Two ping-pong colour textures attached alternately to `fbo` so the direct path can sample the
    /// presented frame directly (zero-blit) while the core renders the next frame into the other slot.
    colors: [glow::Texture; 2],
    write_idx: usize,
    /// Deferred colour clear of the newly attached write texture, executed in `before_run` so PowerVR's
    /// TBDR merges it as `LoadOp = CLEAR` at the start of the core's next render pass (0 extra passes).
    pending_fbo_clear: bool,
    depth: Option<glow::Renderbuffer>,
    size: (u32, u32),
    rgba: Vec<u8>,
    destroyed: bool,
    context_lost: bool,
    /// The driver reads B,G,R,A without converting (`IMPLEMENTATION_COLOR_READ_FORMAT`), the order XRGB8888 has in memory.
    bgra: bool,
    frames: u32,
    cost: Cost,
    /// Frames the core presented (diagnostics: `POCKET_CORE_BRICK_DUMP_AT`, and `resume_in` countdown across direct claim).
    seen: u32,
    /// A fence after each frame on the screen, the newest last (`before_run`).
    fences: std::collections::VecDeque<glow::Fence>,
    /// What `before_run` waited, summed, and how often it waited at all.
    waited: Duration,
    waits: u32,
    /// Cached diagnostic/tuning env vars read once in `new()` instead of every frame.
    dump_at: Option<u32>,
    no_clear: bool,
    gpu_behind: usize,
    /// `POCKET_CORE_BRICK_DIRECT=1`: the prototype that shows frames on the screen itself (`Direct`).
    direct: Option<Direct>,
}

/// Frames read back the usual way before pocket-core takes the screen at a game's start: the game's window has its first pictures and
/// pocket-ui's start has handed over to it (`docs/TRIMUI-BRICK.md`, "The direct way").
pub const CLAIM_AFTER: u32 = 8;
/// After Continue pocket-ui gives the screen to the window it had in front, the native port: the next frame takes it.
pub const CLAIM_AFTER_RESUME: u32 = 1;
/// Frames the claim may wait for the frame around the picture (prepared on a thread, `Layer::ready`) before it takes the screen anyway.
pub const CLAIM_WAIT_MAX: u32 = 120;
/// Pictures kept on the GPU for a moment's photo (`BrickGles::keep`), as many as pocket-core's ring holds.
pub const KEPT: usize = 5;

/// Whether a 3D core puts its frames on the screen itself (`Direct`): `POCKET_CORE_BRICK_DIRECT=0` never, any other value wherever the
/// screen's surface is; unset on the TrimUI Brick and Brick Pro (shared A133P / PowerVR GE8300 / 1024x768 Null-WSI pipeline,
/// guarded by `direct_screen_ok`, `shaders_available` and `SWAP_ERROR_LIMIT`). Smart Pro keeps read-back by default.
pub fn direct_wanted(var: Option<&std::ffi::OsStr>, board: Option<crate::brick_profile::Board>) -> bool {
    match var {
        Some(v) => v != "0",
        None => matches!(board, Some(crate::brick_profile::Board::Brick | crate::brick_profile::Board::BrickPro)),
    }
}

/// Whether a Null-WSI window viewport matches what direct scanout expects on `board`.
/// When the board is known, require its exact framebuffer dimensions so an unexpected panel
/// or driver surface falls back cleanly to read-back instead of drawing mis-sized frames.
pub fn direct_screen_ok(board: Option<crate::brick_profile::Board>, screen: (i32, i32)) -> bool {
    if screen.0 <= 0 || screen.1 <= 0 {
        return false;
    }
    match board {
        Some(b) => {
            let (w, h) = b.screen();
            screen.0 as u32 == w && screen.1 as u32 == h
        }
        None => true,
    }
}

/// The EGL window kind of a read-back context (`Egl::open`): on the Smart Pro S a GBM device on the DRM render node (`gbm-pbuffer`),
/// which never competes with the bridge for the display's master role; the vendor's display of `eglGetDisplay(NULL)` elsewhere.
/// The core draws into our framebuffer either way (`get_current_framebuffer`), so a context without a pbuffer works the same.
/// `POCKET_CORE_BRICK_WINDOW` (`var`) names either kind for a test on another board.
pub fn offscreen_window(var: Option<&std::ffi::OsStr>, board: Option<crate::brick_profile::Board>) -> &'static str {
    match var.and_then(|v| v.to_str()) {
        Some("pbuffer") => "pbuffer",
        Some("gbm-pbuffer") => "gbm-pbuffer",
        _ if board == Some(crate::brick_profile::Board::SmartProS) => "gbm-pbuffer",
        _ => "pbuffer",
    }
}

/// Frames the GPU may run behind the core on the direct way (`before_run`).
pub const GPU_BEHIND: usize = 0;
/// Consecutive direct swap errors before falling back to read-back and releasing the screen to the bridge.
pub const SWAP_ERROR_LIMIT: u32 = 3;

/// Whether direct `show` creates a GL fence for `before_run` to wait on.
/// When `behind == 0` no fence is ever waited on, so creating and deleting one every frame is pure driver overhead.
pub fn should_fence(behind: usize) -> bool {
    behind > 0
}

/// What a frame from the core does on the direct way (`Owner::frame`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Read back into the window, as without the direct way.
    ReadBack,
    /// Take the screen now; `force`: even with the frame around the picture not prepared yet.
    Claim { force: bool },
    /// pocket-core has the screen: on it, nothing read back.
    Show,
}

/// What came of a claim (`Owner::claimed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claimed {
    /// The bridge stopped drawing: the screen is ours.
    Ours,
    /// Not yet: the picture isn't ready to look like the bridge's (`Layer::ready`); the next frame asks again.
    NotYet,
    /// The bridge said no, or the picture can't be drawn here: the read-back for the rest of the game.
    Refused,
}

/// Who has the screen while a 3D core runs, without GL (the rules have tests): the bridge (frames read back into the game's window)
/// or pocket-core (`Step::Show`). It is taken after `CLAIM_AFTER` frames of the game with nothing holding it (the screen dark, the game
/// held, its switch-on running), given back for the pause menu (`pause`) and taken again after Continue (`resume`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    /// `pocket_port begin` was answered yes once: later claims are a focus.
    pub registered: bool,
    pub claimed: bool,
    countdown: u32,
    waited: u32,
    paused: bool,
    refused: bool,
    swap_errors: u32,
}

impl Default for Owner {
    fn default() -> Owner {
        Owner { registered: false, claimed: false, countdown: CLAIM_AFTER, waited: 0, paused: false, refused: false, swap_errors: 0 }
    }
}

impl Owner {
    /// A new frame from the core; `held`: the screen dark, the game held or its switch-on running (the countdown waits).
    pub fn frame(&mut self, held: bool) -> Step {
        if self.claimed {
            return Step::Show;
        }
        if held || self.paused || self.refused {
            return Step::ReadBack;
        }
        self.countdown = self.countdown.saturating_sub(1);
        if self.countdown > 0 {
            return Step::ReadBack;
        }
        Step::Claim { force: self.waited >= CLAIM_WAIT_MAX }
    }

    /// What came of the claim `frame` asked for.
    pub fn claimed(&mut self, how: Claimed) {
        match how {
            Claimed::Ours => {
                self.claimed = true;
                self.registered = true;
                self.waited = 0;
                self.swap_errors = 0;
            }
            Claimed::NotYet => self.waited += 1,
            Claimed::Refused => self.refused = true,
        }
    }

    /// Outcome of a direct-way swap (or window surface switch). Returns `true` when the direct path must fall back
    /// permanently to read-back (immediately on `EGL_CONTEXT_LOST`, or after `SWAP_ERROR_LIMIT` consecutive failures).
    pub fn swap_result(&mut self, ok: bool, context_lost: bool) -> bool {
        if ok {
            self.swap_errors = 0;
            return false;
        }
        self.swap_errors = self.swap_errors.saturating_add(1);
        if context_lost || self.swap_errors >= SWAP_ERROR_LIMIT {
            self.claimed = false;
            self.refused = true;
            self.swap_errors = 0;
            true
        } else {
            false
        }
    }

    /// The pause menu: the screen goes back to the bridge. True when pocket-core had it (the frame on show goes into the window).
    pub fn pause(&mut self) -> bool {
        self.paused = true;
        std::mem::replace(&mut self.claimed, false)
    }

    /// Continue: taken again with the next frame (`CLAIM_AFTER_RESUME`), or after the start's count when it was never taken.
    pub fn resume(&mut self) {
        if std::mem::replace(&mut self.paused, false) && self.registered {
            self.countdown = CLAIM_AFTER_RESUME;
        }
    }
}

/// The direct way: the core's context is on PVR's Null WSI, the screen, instead of a pbuffer. Once the game's window is up, pocket-core
/// takes the screen from `pocket-fb` the way a native port does (`pocket_port begin`: it stops drawing) and puts each frame there
/// itself: a second context, sharing the core's textures, runs the bridge's own picture renderer (`brick_picture::Layer`: scaling,
/// shaders, the screen frames, Ambient, orientation) on the core's framebuffer and the overlay (`overlay::Overlay`: the FPS line,
/// badges, toasts, the volume bar) over it, then swaps. Nothing is read back. The switch-on is drawn the usual way before the screen is
/// taken; photos, screenshots and save-state pictures read the one frame they need (`snapshot`, `keep`); the pause menu's picture and
/// the Picture page's preview are drawn by the same renderer (`shot`). The pause menu gets the screen back with one frame read back
/// (`release`), Continue takes it again (`resumed`), the end of the game gives it back (`destroy`: `pocket_port end`).
struct Direct {
    screen: (i32, i32),
    owner: Owner,
    /// The screen is dark or the game held (`hold_off`).
    held: bool,
    /// An empty vertex array of ours, bound while we draw on the core's context (its own may point at its memory).
    vao: Option<glow::VertexArray>,
    layer: crate::brick_picture::Layer,
    overlay: Option<crate::overlay::Overlay>,
    /// The size of the frame the layer has (`take_texture`).
    last: Option<(u32, u32)>,
    /// Pictures for a moment's photo, copied on the GPU (`keep`): textures with the size they hold; the next slot.
    kept: Vec<(glow::Texture, (u32, u32))>,
    kept_next: usize,
    /// The read and draw framebuffers of `keep`'s copies.
    copy_fbos: Option<(glow::Framebuffer, glow::Framebuffer)>,
    /// A frame from the core since the last `show`: copied into the renderer there.
    fresh: bool,
    shown: u32,
    /// What `show` took, summed: the picture with the overlay (with the copy), and the swap.
    draw: Duration,
    swap: Duration,
    worst: Duration,
}

/// Which groups of GL state [`Kept`] saves, neutralises and restores around our work on the core's context.
/// Steady-state direct `show()` frames only touch a minimal draw subset (~15 `glGet*` vs 41 for `FULL`),
/// while cold paths (`set_picture`, `claim`, `release`, `snapshot`, `keep`, `kept`, `shot`, `dump`) keep `FULL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeptScope {
    pub read_fb: bool,
    pub renderbuffer: bool,
    pub array_buffer: bool,
    pub pack: bool,
    pub unpack: bool,
    pub scissor_box: bool,
    pub blend: bool,
    pub blend_color: bool,
    pub extra_caps: bool,
}

impl KeptScope {
    pub(crate) const FULL: KeptScope = KeptScope {
        read_fb: true,
        renderbuffer: true,
        array_buffer: true,
        pack: true,
        unpack: true,
        scissor_box: true,
        blend: true,
        blend_color: true,
        extra_caps: true,
    };

    /// Hot-path scope for steady-state direct `show()` frames.
    pub(crate) const fn draw(can_sample_direct: bool, shows_frame: bool, frame_pending: bool, hud_active: bool) -> KeptScope {
        KeptScope {
            read_fb: !can_sample_direct,
            renderbuffer: false,
            array_buffer: false,
            pack: false,
            unpack: hud_active || frame_pending || !can_sample_direct,
            scissor_box: shows_frame,
            blend: hud_active || !can_sample_direct,
            blend_color: !can_sample_direct,
            extra_caps: false,
        }
    }
}

/// Minimal GL interface used by [`Kept`] and the TBDR FBO helpers so real mock-GL tests can verify
/// state save/restore counts, zero-blit ping-pong rotation, and `glInvalidateFramebuffer` calls.
pub(crate) trait StateGl {
    unsafe fn get_i32(&self, param: u32) -> i32;
    unsafe fn get_i32_4(&self, param: u32) -> [i32; 4];
    unsafe fn get_f32_4(&self, param: u32) -> [f32; 4];
    unsafe fn is_cap_enabled(&self, cap: u32) -> bool;
    unsafe fn enable_cap(&self, cap: u32);
    unsafe fn disable_cap(&self, cap: u32);
    unsafe fn active_tex(&self, unit: u32);
    unsafe fn bind_fb(&self, target: u32, fb: Option<u32>);
    unsafe fn bind_rb(&self, rb: Option<u32>);
    unsafe fn use_prog(&self, prog: Option<u32>);
    unsafe fn bind_vao(&self, vao: Option<u32>);
    unsafe fn bind_buf(&self, target: u32, buf: Option<u32>);
    unsafe fn bind_tex_2d(&self, tex: Option<u32>);
    unsafe fn bind_samp(&self, unit: u32, sampler: Option<u32>);
    unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32);
    unsafe fn set_scissor(&self, x: i32, y: i32, w: i32, h: i32);
    unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32);
    unsafe fn set_blend_color(&self, r: f32, g: f32, b: f32, a: f32);
    unsafe fn set_blend_func_sep(&self, sr: u32, dr: u32, sa: u32, da: u32);
    unsafe fn set_blend_eq_sep(&self, rgb: u32, alpha: u32);
    unsafe fn set_color_mask(&self, r: bool, g: bool, b: bool, a: bool);
    unsafe fn set_pixel_store(&self, param: u32, value: i32);
    unsafe fn clear_color_bit(&self);
    /// `tex` as the colour attachment of the framebuffer bound for drawing (ES 3).
    unsafe fn attach_draw_tex(&self, tex: u32);
    unsafe fn invalidate_fb(&self, target: u32, attachments: &[u32]);
    /// `glReadBuffer` on the bound read framebuffer (ES 3).
    unsafe fn set_read_buffer(&self, src: u32);
}

impl StateGl for glow::Context {
    unsafe fn get_i32(&self, param: u32) -> i32 { self.get_parameter_i32(param) }
    unsafe fn get_i32_4(&self, param: u32) -> [i32; 4] {
        let mut v = [0i32; 4];
        self.get_parameter_i32_slice(param, &mut v);
        v
    }
    unsafe fn get_f32_4(&self, param: u32) -> [f32; 4] {
        let mut v = [0f32; 4];
        self.get_parameter_f32_slice(param, &mut v);
        v
    }
    unsafe fn is_cap_enabled(&self, cap: u32) -> bool { self.is_enabled(cap) }
    unsafe fn enable_cap(&self, cap: u32) { self.enable(cap); }
    unsafe fn disable_cap(&self, cap: u32) { self.disable(cap); }
    unsafe fn active_tex(&self, unit: u32) { self.active_texture(unit); }
    unsafe fn bind_fb(&self, target: u32, fb: Option<u32>) {
        self.bind_framebuffer(target, fb.and_then(std::num::NonZeroU32::new).map(glow::NativeFramebuffer));
    }
    unsafe fn bind_rb(&self, rb: Option<u32>) {
        self.bind_renderbuffer(glow::RENDERBUFFER, rb.and_then(std::num::NonZeroU32::new).map(glow::NativeRenderbuffer));
    }
    unsafe fn use_prog(&self, prog: Option<u32>) {
        self.use_program(prog.and_then(std::num::NonZeroU32::new).map(glow::NativeProgram));
    }
    unsafe fn bind_vao(&self, vao: Option<u32>) {
        self.bind_vertex_array(vao.and_then(std::num::NonZeroU32::new).map(glow::NativeVertexArray));
    }
    unsafe fn bind_buf(&self, target: u32, buf: Option<u32>) {
        self.bind_buffer(target, buf.and_then(std::num::NonZeroU32::new).map(glow::NativeBuffer));
    }
    unsafe fn bind_tex_2d(&self, tex: Option<u32>) {
        self.bind_texture(glow::TEXTURE_2D, tex.and_then(std::num::NonZeroU32::new).map(glow::NativeTexture));
    }
    unsafe fn bind_samp(&self, unit: u32, sampler: Option<u32>) {
        self.bind_sampler(unit, sampler.and_then(std::num::NonZeroU32::new).map(glow::NativeSampler));
    }
    unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32) { self.viewport(x, y, w, h); }
    unsafe fn set_scissor(&self, x: i32, y: i32, w: i32, h: i32) { self.scissor(x, y, w, h); }
    unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32) { self.clear_color(r, g, b, a); }
    unsafe fn set_blend_color(&self, r: f32, g: f32, b: f32, a: f32) { self.blend_color(r, g, b, a); }
    unsafe fn set_blend_func_sep(&self, sr: u32, dr: u32, sa: u32, da: u32) { self.blend_func_separate(sr, dr, sa, da); }
    unsafe fn set_blend_eq_sep(&self, rgb: u32, alpha: u32) { self.blend_equation_separate(rgb, alpha); }
    unsafe fn set_color_mask(&self, r: bool, g: bool, b: bool, a: bool) { self.color_mask(r, g, b, a); }
    unsafe fn set_pixel_store(&self, param: u32, value: i32) { self.pixel_store_i32(param, value); }
    unsafe fn clear_color_bit(&self) { self.clear(glow::COLOR_BUFFER_BIT); }
    unsafe fn attach_draw_tex(&self, tex: u32) {
        self.framebuffer_texture_2d(
            glow::DRAW_FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            std::num::NonZeroU32::new(tex).map(glow::NativeTexture),
            0,
        );
    }
    unsafe fn set_read_buffer(&self, src: u32) { self.read_buffer(src); }
    unsafe fn invalidate_fb(&self, target: u32, attachments: &[u32]) {
        self.invalidate_framebuffer(target, attachments);
    }
}

/// The core's GL state that the direct way's drawing changes on the core's own context, read before and put back after (cores keep a
/// copy of their state, GLideN64's and PPSSPP's among them). Scoped via [`KeptScope`] so steady-state frames avoid querying and
/// re-writing untouched pack/unpack/blend/scissor state.
struct Kept {
    scope: KeptScope,
    draw_fb: i32,
    read_fb: i32,
    renderbuffer: i32,
    program: i32,
    vao: i32,
    array_buffer: i32,
    pack_buffer: i32,
    unpack_buffer: i32,
    active_texture: i32,
    texture0: i32,
    sampler0: i32,
    unpack_pixel: [i32; 6],
    pack_pixel: [i32; 4],
    viewport: [i32; 4],
    scissor_box: [i32; 4],
    color_mask: [i32; 4],
    blend_func: [i32; 4],
    blend_eq: [i32; 2],
    clear: [f32; 4],
    blend_color: [f32; 4],
    core_caps: [bool; 6],
    extra_caps: [bool; 3],
}

const CORE_CAPS: [u32; 6] = [glow::BLEND, glow::SCISSOR_TEST, glow::DEPTH_TEST, glow::STENCIL_TEST, glow::CULL_FACE, glow::RASTERIZER_DISCARD];
const EXTRA_CAPS: [u32; 3] = [glow::POLYGON_OFFSET_FILL, glow::SAMPLE_ALPHA_TO_COVERAGE, glow::SAMPLE_COVERAGE];
const UNPACK_PIXEL: [u32; 6] = [glow::UNPACK_ALIGNMENT, glow::UNPACK_ROW_LENGTH, glow::UNPACK_SKIP_ROWS, glow::UNPACK_SKIP_PIXELS, glow::UNPACK_IMAGE_HEIGHT, glow::UNPACK_SKIP_IMAGES];
const UNPACK_DEFAULTS: [i32; 6] = [4, 0, 0, 0, 0, 0];
const PACK_PIXEL: [u32; 4] = [glow::PACK_ALIGNMENT, glow::PACK_ROW_LENGTH, glow::PACK_SKIP_ROWS, glow::PACK_SKIP_PIXELS];
const PACK_DEFAULTS: [i32; 4] = [4, 0, 0, 0];

impl Kept {
    /// # Safety
    /// A GL context is current on this thread.
    unsafe fn take(gl: &glow::Context) -> Kept {
        Self::take_scoped(gl, KeptScope::FULL)
    }

    /// # Safety
    /// A GL context is current on this thread.
    unsafe fn take_scoped<G: StateGl>(gl: &G, scope: KeptScope) -> Kept {
        let active_texture = gl.get_i32(glow::ACTIVE_TEXTURE);
        gl.active_tex(glow::TEXTURE0);
        let draw_fb = gl.get_i32(glow::DRAW_FRAMEBUFFER_BINDING);
        let read_fb = if scope.read_fb { gl.get_i32(glow::READ_FRAMEBUFFER_BINDING) } else { 0 };
        let renderbuffer = if scope.renderbuffer { gl.get_i32(glow::RENDERBUFFER_BINDING) } else { 0 };
        let program = gl.get_i32(glow::CURRENT_PROGRAM);
        let vao = gl.get_i32(glow::VERTEX_ARRAY_BINDING);
        let array_buffer = if scope.array_buffer { gl.get_i32(glow::ARRAY_BUFFER_BINDING) } else { 0 };
        let pack_buffer = if scope.pack { gl.get_i32(glow::PIXEL_PACK_BUFFER_BINDING) } else { 0 };
        let unpack_buffer = if scope.unpack { gl.get_i32(glow::PIXEL_UNPACK_BUFFER_BINDING) } else { 0 };
        let texture0 = gl.get_i32(glow::TEXTURE_BINDING_2D);
        let sampler0 = gl.get_i32(glow::SAMPLER_BINDING);
        let unpack_pixel = if scope.unpack { UNPACK_PIXEL.map(|p| gl.get_i32(p)) } else { UNPACK_DEFAULTS };
        let pack_pixel = if scope.pack { PACK_PIXEL.map(|p| gl.get_i32(p)) } else { PACK_DEFAULTS };
        let viewport = gl.get_i32_4(glow::VIEWPORT);
        let scissor_box = if scope.scissor_box { gl.get_i32_4(glow::SCISSOR_BOX) } else { [0; 4] };
        let color_mask = gl.get_i32_4(glow::COLOR_WRITEMASK);
        let blend_func = if scope.blend {
            [
                gl.get_i32(glow::BLEND_SRC_RGB),
                gl.get_i32(glow::BLEND_DST_RGB),
                gl.get_i32(glow::BLEND_SRC_ALPHA),
                gl.get_i32(glow::BLEND_DST_ALPHA),
            ]
        } else {
            [0; 4]
        };
        let blend_eq = if scope.blend {
            [gl.get_i32(glow::BLEND_EQUATION_RGB), gl.get_i32(glow::BLEND_EQUATION_ALPHA)]
        } else {
            [0; 2]
        };
        let clear = gl.get_f32_4(glow::COLOR_CLEAR_VALUE);
        let blend_color = if scope.blend_color { gl.get_f32_4(glow::BLEND_COLOR) } else { [0.0; 4] };
        let core_caps = CORE_CAPS.map(|c| gl.is_cap_enabled(c));
        let extra_caps = if scope.extra_caps { EXTRA_CAPS.map(|c| gl.is_cap_enabled(c)) } else { [false; 3] };
        Kept {
            scope,
            draw_fb,
            read_fb,
            renderbuffer,
            program,
            vao,
            array_buffer,
            pack_buffer,
            unpack_buffer,
            active_texture,
            texture0,
            sampler0,
            unpack_pixel,
            pack_pixel,
            viewport,
            scissor_box,
            color_mask,
            blend_func,
            blend_eq,
            clear,
            blend_color,
            core_caps,
            extra_caps,
        }
    }

    /// What our drawing needs, whatever the core left.
    ///
    /// # Safety
    /// The context `take` read is current.
    unsafe fn neutral(gl: &glow::Context, vao: Option<&mut Option<glow::VertexArray>>) {
        let vao_id = vao.and_then(|slot| {
            if slot.is_none() {
                *slot = gl.create_vertex_array().ok();
            }
            slot.map(|v| v.0.get())
        });
        Self::neutral_scoped(gl, KeptScope::FULL, vao_id);
    }

    /// # Safety
    /// The context `take_scoped` read is current.
    unsafe fn neutral_scoped<G: StateGl>(gl: &G, scope: KeptScope, vao: Option<u32>) {
        for c in CORE_CAPS {
            gl.disable_cap(c);
        }
        if scope.extra_caps {
            for c in EXTRA_CAPS {
                gl.disable_cap(c);
            }
        }
        gl.set_color_mask(true, true, true, true);
        if scope.blend {
            gl.set_blend_eq_sep(glow::FUNC_ADD, glow::FUNC_ADD);
        }
        if scope.pack {
            gl.bind_buf(glow::PIXEL_PACK_BUFFER, None);
            for (p, v) in PACK_PIXEL.iter().zip(PACK_DEFAULTS) {
                gl.set_pixel_store(*p, v);
            }
        }
        if scope.unpack {
            gl.bind_buf(glow::PIXEL_UNPACK_BUFFER, None);
            for (p, v) in UNPACK_PIXEL.iter().zip(UNPACK_DEFAULTS) {
                gl.set_pixel_store(*p, v);
            }
        }
        gl.active_tex(glow::TEXTURE0);
        gl.bind_samp(0, None);
        if let Some(vao_id) = vao {
            gl.bind_vao(Some(vao_id));
        }
    }

    /// # Safety
    /// The context `take` / `take_scoped` read is current.
    unsafe fn put_back<G: StateGl>(&self, gl: &G) {
        let opt = |n: i32| (n > 0).then_some(n as u32);
        let s = self.scope;
        gl.bind_fb(glow::DRAW_FRAMEBUFFER, opt(self.draw_fb));
        if s.read_fb {
            gl.bind_fb(glow::READ_FRAMEBUFFER, opt(self.read_fb));
        }
        if s.renderbuffer {
            gl.bind_rb(opt(self.renderbuffer));
        }
        gl.use_prog(opt(self.program));
        gl.bind_vao(opt(self.vao));
        if s.array_buffer {
            gl.bind_buf(glow::ARRAY_BUFFER, opt(self.array_buffer));
        }
        if s.pack {
            gl.bind_buf(glow::PIXEL_PACK_BUFFER, opt(self.pack_buffer));
        }
        if s.unpack {
            gl.bind_buf(glow::PIXEL_UNPACK_BUFFER, opt(self.unpack_buffer));
        }
        gl.active_tex(glow::TEXTURE0);
        gl.bind_tex_2d(opt(self.texture0));
        gl.bind_samp(0, opt(self.sampler0));
        gl.active_tex(self.active_texture as u32);
        let v = self.viewport;
        gl.set_viewport(v[0], v[1], v[2], v[3]);
        if s.scissor_box {
            let b = self.scissor_box;
            gl.set_scissor(b[0], b[1], b[2], b[3]);
        }
        let c = self.clear;
        gl.set_clear_color(c[0], c[1], c[2], c[3]);
        if s.blend_color {
            let c = self.blend_color;
            gl.set_blend_color(c[0], c[1], c[2], c[3]);
        }
        if s.blend {
            let f = self.blend_func.map(|v| v as u32);
            gl.set_blend_func_sep(f[0], f[1], f[2], f[3]);
            gl.set_blend_eq_sep(self.blend_eq[0] as u32, self.blend_eq[1] as u32);
        }
        let m = self.color_mask.map(|v| v != 0);
        gl.set_color_mask(m[0], m[1], m[2], m[3]);
        for (c, on) in CORE_CAPS.iter().zip(self.core_caps) {
            if on { gl.enable_cap(*c) } else { gl.disable_cap(*c) }
        }
        if s.extra_caps {
            for (c, on) in EXTRA_CAPS.iter().zip(self.extra_caps) {
                if on { gl.enable_cap(*c) } else { gl.disable_cap(*c) }
            }
        }
        if s.unpack {
            for (p, v) in UNPACK_PIXEL.iter().zip(self.unpack_pixel) {
                gl.set_pixel_store(*p, v);
            }
        }
        if s.pack {
            for (p, v) in PACK_PIXEL.iter().zip(self.pack_pixel) {
                gl.set_pixel_store(*p, v);
            }
        }
    }
}

/// Invalidates depth/stencil attachments of the core's FBO, bound for drawing, after a 3D frame completes so PowerVR
/// TBDR drops them on-chip instead of writing dead depth/stencil tiles back to LPDDR4 RAM.
unsafe fn invalidate_core_depth_stencil<G: StateGl>(gl: &G, depth: bool, stencil: bool) {
    match (depth, stencil) {
        (true, true) => gl.invalidate_fb(glow::DRAW_FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
        (true, false) => gl.invalidate_fb(glow::DRAW_FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT]),
        (false, true) => gl.invalidate_fb(glow::DRAW_FRAMEBUFFER, &[glow::STENCIL_ATTACHMENT]),
        (false, false) => {}
    }
}

/// Executes the zero-blit ping-pong handoff on `gl`: discards dead depth/stencil on the core's FBO,
/// returns the texture ID holding the finished frame (for direct sampling without `glBlitFramebuffer`),
/// and attaches the alternate colour texture to the same FBO handle for the next core frame.
/// The core's FBO stays bound for drawing: whoever draws next binds its own target. The read binding is never
/// touched, since the steady direct scope doesn't save it (`KeptScope::draw`). GLES 3 only, as the direct way is.
unsafe fn rotate_ping_pong_fbo<G: StateGl>(
    gl: &G,
    fbo: u32,
    colors: [u32; 2],
    write_idx: &mut usize,
    depth: bool,
    stencil: bool,
) -> u32 {
    gl.bind_fb(glow::DRAW_FRAMEBUFFER, Some(fbo));
    invalidate_core_depth_stencil(gl, depth, stencil);
    let presented = colors[*write_idx];
    *write_idx ^= 1;
    gl.attach_draw_tex(colors[*write_idx]);
    presented
}

/// Runs `read` with the read framebuffer bound to `fbo`, `PIXEL_PACK_BUFFER` unbound, and pixel pack
/// parameters reset (`PACK_ALIGNMENT=4`, `PACK_ROW_LENGTH=0`, `PACK_SKIP_ROWS=0`, `PACK_SKIP_PIXELS=0`),
/// then restores every modified GL binding so cores that cache GL state or use PBO/row-length readbacks
/// (such as GLideN64 in *Mario Kart 64*) never overflow `glReadPixels` or see clobbered state.
unsafe fn with_pack_read_state<G: StateGl>(gl: &G, fbo: u32, es3: bool, read: impl FnOnce()) {
    if es3 {
        let prev_read_fb = gl.get_i32(glow::READ_FRAMEBUFFER_BINDING);
        let prev_pack_buf = gl.get_i32(glow::PIXEL_PACK_BUFFER_BINDING);
        let prev_pack = PACK_PIXEL.map(|p| gl.get_i32(p));
        if prev_pack_buf != 0 {
            gl.bind_buf(glow::PIXEL_PACK_BUFFER, None);
        }
        for (param, (&prev, &want)) in PACK_PIXEL.iter().zip(prev_pack.iter().zip(PACK_DEFAULTS.iter())) {
            if prev != want {
                gl.set_pixel_store(*param, want);
            }
        }
        gl.bind_fb(glow::READ_FRAMEBUFFER, Some(fbo));
        // The read buffer is our FBO's own state, and the core renders into that FBO: one that called
        // glReadBuffer(GL_NONE) there would make glReadPixels fail (GL_INVALID_OPERATION). Set, then put back while
        // our FBO is still bound.
        let prev_read_buf = gl.get_i32(glow::READ_BUFFER);
        if prev_read_buf != glow::COLOR_ATTACHMENT0 as i32 {
            gl.set_read_buffer(glow::COLOR_ATTACHMENT0);
        }
        read();
        if prev_read_buf != glow::COLOR_ATTACHMENT0 as i32 {
            gl.set_read_buffer(prev_read_buf as u32);
        }
        gl.bind_fb(glow::READ_FRAMEBUFFER, (prev_read_fb > 0).then_some(prev_read_fb as u32));
        for (param, (&prev, &want)) in PACK_PIXEL.iter().zip(prev_pack.iter().zip(PACK_DEFAULTS.iter())) {
            if prev != want {
                gl.set_pixel_store(*param, prev);
            }
        }
        if prev_pack_buf != 0 {
            gl.bind_buf(glow::PIXEL_PACK_BUFFER, Some(prev_pack_buf as u32));
        }
    } else {
        let prev_fb = gl.get_i32(glow::FRAMEBUFFER_BINDING);
        let prev_align = gl.get_i32(glow::PACK_ALIGNMENT);
        if prev_align != 4 {
            gl.set_pixel_store(glow::PACK_ALIGNMENT, 4);
        }
        gl.bind_fb(glow::FRAMEBUFFER, Some(fbo));
        read();
        gl.bind_fb(glow::FRAMEBUFFER, (prev_fb > 0).then_some(prev_fb as u32));
        if prev_align != 4 {
            gl.set_pixel_store(glow::PACK_ALIGNMENT, prev_align);
        }
    }
}

/// Minimal-state colour clear of the core FBO before `retro_run` (4 saved states instead of 41) so
/// PowerVR TBDR fuses it as `LoadOp = CLEAR` into the core's next render pass at zero extra pass cost.
unsafe fn clear_fbo_minimal<G: StateGl>(gl: &G, fbo: u32) {
    let prev_fb = gl.get_i32(glow::DRAW_FRAMEBUFFER_BINDING);
    let prev_scissor = gl.is_cap_enabled(glow::SCISSOR_TEST);
    let prev_mask = gl.get_i32_4(glow::COLOR_WRITEMASK);
    let prev_clear = gl.get_f32_4(glow::COLOR_CLEAR_VALUE);
    gl.bind_fb(glow::DRAW_FRAMEBUFFER, Some(fbo));
    if prev_scissor {
        gl.disable_cap(glow::SCISSOR_TEST);
    }
    gl.set_color_mask(true, true, true, true);
    gl.set_clear_color(0.0, 0.0, 0.0, 1.0);
    gl.clear_color_bit();
    gl.set_clear_color(prev_clear[0], prev_clear[1], prev_clear[2], prev_clear[3]);
    gl.set_color_mask(prev_mask[0] != 0, prev_mask[1] != 0, prev_mask[2] != 0, prev_mask[3] != 0);
    if prev_scissor {
        gl.enable_cap(glow::SCISSOR_TEST);
    }
    gl.bind_fb(glow::DRAW_FRAMEBUFFER, (prev_fb > 0).then_some(prev_fb as u32));
}

/// What the read-back took, summed over the frames: `glReadPixels` (with the wait for the GPU to finish the frame: on the Brick most of
/// it is reading the GPU's memory, which the CPU doesn't cache), turning it into an upright XRGB8888 picture, and the worst frame.
#[derive(Default)]
struct Cost {
    read: Duration,
    convert: Duration,
    worst: Duration,
}

/// Pixels as read (`src`, `w`×`h`, rows of `w`×4 bytes; B,G,R,A when `bgra`, else R,G,B,A) as XRGB8888 (B,G,R,0) with the top row
/// first; `flip` when the first row read is the bottom one (a core whose origin is the bottom left).
pub fn upright_xrgb(src: &[u8], w: usize, h: usize, bgra: bool, flip: bool) -> Vec<u8> {
    let row = w * 4;
    let mut data = vec![0u8; row * h];
    for (y, dst) in data.chunks_exact_mut(row).enumerate() {
        let sy = if flip { h - 1 - y } else { y };
        let Some(s) = src.get(sy * row..(sy + 1) * row) else { break };
        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(s.as_chunks::<4>().0) {
            let v = u32::from_le_bytes(*s);
            let x = if bgra { v & 0x00ff_ffff } else { (v & 0xff00) | (v >> 16 & 0xff) | (v & 0xff) << 16 };
            *d = x.to_le_bytes();
        }
    }
    data
}

impl BrickGles {
    /// The context for the core that asked for one (`hw_render::requested`), a framebuffer at its largest frame, `context_reset`
    /// called, for which `first` is the right. An error says why there is none: the game can't run without it.
    pub fn new(max: (u32, u32), first: crate::resume_gate::FirstContext) -> Result<BrickGles, String> {
        let request = hw_render::requested().ok_or("no hardware render request")?;
        if let Api::Gl { major, minor, .. } = request.api {
            return Err(format!("the core wants desktop OpenGL {major}.{minor}; this GPU has only GLES"));
        }
        let say: &mut dyn FnMut(String) = &mut |line| eprintln!("[hw] {line}");
        let board = crate::brick_profile::board();
        let (egl, direct) = match direct_wanted(std::env::var_os("POCKET_CORE_BRICK_DIRECT").as_deref(), board) {
            true => Self::open_direct(board, &mut *say),
            false => (None, None),
        };
        let egl = match egl {
            Some(egl) => egl,
            None => Egl::open(offscreen_window(std::env::var_os("POCKET_CORE_BRICK_WINDOW").as_deref(), crate::brick_profile::board()), (16, 16), &mut *say).map_err(|f| format!("[hw] GL context: {f}"))?,
        };
        if !egl.es3 && matches!(request.api, Api::Gles(3, _)) {
            return Err("the core wants GLES 3; only GLES 2 here".into());
        }
        Self::with_context(egl, direct, request, max, first)
    }

    /// `new` once there is a context: our framebuffer in it at `max`, then the core's `context_reset`.
    fn with_context(egl: Egl, direct: Option<Direct>, request: Request, max: (u32, u32), first: crate::resume_gate::FirstContext) -> Result<BrickGles, String> {
        // SAFETY: the context of `egl` is current on this thread from here on.
        let (fbo, color0, color1) = unsafe { (egl.gl.create_framebuffer()?, egl.gl.create_texture()?, egl.gl.create_texture()?) };
        let dump_at = std::env::var("POCKET_CORE_BRICK_DUMP_AT").ok().and_then(|v| v.parse::<u32>().ok());
        let no_clear = std::env::var_os("POCKET_CORE_BRICK_NO_CLEAR").is_some();
        let gpu_behind = std::env::var("POCKET_CORE_BRICK_GPU_BEHIND").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(GPU_BEHIND);
        let mut hw = BrickGles { egl, request, fbo, colors: [color0, color1], write_idx: 0, pending_fbo_clear: false, depth: None, size: (0, 0), rgba: Vec::new(), destroyed: false, context_lost: false, bgra: false, frames: 0, cost: Cost::default(), seen: 0, fences: std::collections::VecDeque::new(), waited: Duration::ZERO, waits: 0, dump_at, no_clear, gpu_behind, direct };
        hw.resize(max)?;
        // SAFETY: the context is current, our framebuffer bound (`resize`): the format is the one its reads have without converting.
        hw.bgra = unsafe { (hw.egl.gl.get_parameter_i32(glow::IMPLEMENTATION_COLOR_READ_FORMAT) as u32, hw.egl.gl.get_parameter_i32(glow::IMPLEMENTATION_COLOR_READ_TYPE) as u32) == (glow::BGRA, glow::UNSIGNED_BYTE) };
        eprintln!("[hw] {:?} for the core on the vendor's EGL, framebuffer {}x{}, read back to the CPU ({})", request.api, hw.size.0, hw.size.1, hw.way());
        if let Some(d) = &hw.direct {
            eprintln!("[hw] direct: on the screen ({}x{}) itself after {CLAIM_AFTER} frames, the bridge's renderer on the core's context", d.screen.0, d.screen.1);
        }
        // SAFETY: the core's context is current; the core binds its framebuffer through `get_current_framebuffer`.
        unsafe { hw.egl.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(hw.fbo)) };
        let watched = first.watched();
        // SAFETY: as above.
        if let Err(e) = first.start(|| unsafe { request.reset_context() }) {
            if watched {
                // A thread of the core may be at work with it: it stays as it is until the process ends.
                std::mem::forget(hw);
            }
            return Err(e.to_string());
        }
        Ok(hw)
    }

    /// The core's context on the screen's surface with the second context's renderer and overlay (`Direct`); None for the direct way
    /// (and the reason in the log) where any of it is missing: the bridge without its GPU path, no Null WSI (a computer), a shared
    /// context or a shader refused. The context is the screen's then all the same only when everything is there.
    fn open_direct(board: Option<crate::brick_profile::Board>, say: &mut dyn FnMut(String)) -> (Option<Egl>, Option<Direct>) {
        // Three pages on the Null WSI: with two the swap waits for the flip (3.7 ms a frame for Super Mario 64, 52.9 fps), with three it
        // doesn't (1.5 ms, 54.9 fps; Brick, 2026-11-21). The variable is the WSI's own, read when the display is opened.
        if std::env::var_os("NULLWS_BUFFERS_COUNT").is_none() {
            std::env::set_var("NULLWS_BUFFERS_COUNT", "3");
        }
        let mut egl = match Egl::open("null", (16, 16), &mut *say) {
            Ok(egl) => egl,
            Err(f) => {
                eprintln!("[hw] direct: no screen surface ({f}), read back");
                return (None, None);
            }
        };
        // The pause menu, the shelf and the switch-on are the bridge's; it draws pictures on the GPU only with `--gl`.
        if !crate::brick_picture::shaders_available() {
            eprintln!("[hw] direct: the bridge has no GPU path, read back");
            return (None, None);
        }
        // SAFETY: the context is current; a window surface's first viewport is its size.
        let screen = unsafe {
            let mut v = [0i32; 4];
            egl.gl.get_parameter_i32_slice(glow::VIEWPORT, &mut v);
            (v[2], v[3])
        };
        // The core runs on a pbuffer as on the read-back; only our picture and the swap are on the window (`show`).
        if std::env::var_os("POCKET_CORE_BRICK_ON_WINDOW").is_none() {
            if let Err(e) = egl.add_pbuffer() {
                eprintln!("[hw] direct: {e}, read back");
                return (None, None);
            }
        }
        // The renderer and the overlay draw on the core's own context, its GL state kept around them (`Kept`): on PVR's driver a second
        // context sharing the core's textures cost a frame in ten more late (44.5 fps against 45.9 for Super Mario 64, 2026-11-25).
        let mut vao = None;
        // SAFETY: the core's context is current; the core has no state yet, kept all the same.
        let made = unsafe {
            let kept = Kept::take(&egl.gl);
            Kept::neutral(&egl.gl, Some(&mut vao));
            let layer = crate::brick_picture::Layer::new(egl.another_gl());
            let overlay = layer.as_ref().ok().and_then(|l| crate::overlay::Overlay::new(l.gl()).map_err(|e| eprintln!("[hw] direct: no overlay ({e})")).ok());
            kept.put_back(&egl.gl);
            layer.map(|l| (l, overlay))
        };
        match made {
            Ok((layer, overlay)) if egl.es3 && direct_screen_ok(board, screen) => {
                let direct = Direct { screen, owner: Owner::default(), held: false, vao, layer, overlay, last: None, kept: Vec::new(), kept_next: 0, copy_fbos: None, fresh: false, shown: 0, draw: Duration::ZERO, swap: Duration::ZERO, worst: Duration::ZERO };
                (Some(egl), Some(direct))
            }
            made => {
                let why = made.err().unwrap_or_else(|| format!("GLES 3 {}, screen {}x{}", egl.es3, screen.0, screen.1));
                eprintln!("[hw] direct: {why}, read back");
                (None, None)
            }
        }
    }

    /// (Re)allocates both ping-pong colour textures and the depth/stencil buffer for frames up to `w`×`h`; `fbo` keeps its name.
    fn resize(&mut self, (w, h): (u32, u32)) -> Result<(), String> {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == self.size {
            return Ok(());
        }
        let gl = &self.egl.gl;
        let mid_game = self.size != (0, 0);
        // Preserve any directly bound frame before reallocating the ping-pong colour textures on a mid-game size change.
        if mid_game {
            if let Some(d) = self.direct.as_mut() {
                // SAFETY: the core's context is current; its state is kept around the copy.
                unsafe {
                    let kept = Kept::take(gl);
                    Kept::neutral(gl, Some(&mut d.vao));
                    d.layer.materialize();
                    kept.put_back(gl);
                }
            }
        }
        // SAFETY: the core's context is current. Mid-game resizes preserve and restore the core's GL state.
        let res: Result<(), String> = unsafe {
            let kept = mid_game.then(|| {
                let k = Kept::take(gl);
                Kept::neutral(gl, None);
                k
            });
            let mut inner = || -> Result<(), String> {
                for tex in self.colors {
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
                    for (p, v) in [
                        (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                        (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    ] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                    }
                }
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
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
                    gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(rb));
                    if self.request.stencil {
                        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(rb));
                    }
                }
                // Clear both ping-pong textures once so PowerVR/Mali never expose stale VRAM on first use.
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                for slot in [self.write_idx ^ 1, self.write_idx] {
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(self.colors[slot]), 0);
                    let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                    if status != glow::FRAMEBUFFER_COMPLETE {
                        return Err(format!("core framebuffer incomplete: {status:#x}"));
                    }
                    gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
                }
                Ok(())
            };
            let outcome = inner();
            if let Some(k) = kept {
                k.put_back(gl);
            }
            outcome
        };
        res?;
        self.pending_fbo_clear = false;
        hw_render::set_framebuffer(self.fbo.0.get());
        self.size = (w, h);
        Ok(())
    }

    /// Number of hardware frames the core has presented so far (increments on both read-back and direct frames).
    pub fn frames_seen(&self) -> u32 {
        self.seen
    }

    /// After `retro_run`: the frame the core presented, read back as XRGB8888 with its top row first; None when it presented none
    /// (a duped frame: the last picture stays). `max` is the core's largest frame, for a geometry that changed.
    pub fn frame(&mut self, max: (u32, u32)) -> Option<Frame> {
        if let Err(e) = self.resize(max) {
            eprintln!("[hw] {e}");
        }
        let (w, h) = hw_render::take_frame()?;
        let (w, h) = (w.min(self.size.0).max(1), h.min(self.size.1).max(1));
        self.seen += 1;
        // Diagnostics: the core's framebuffer as it is after frame N, raw XRGB, to a file.
        if self.dump_at == Some(self.seen) {
            // SAFETY: the core's context is current; its state is put back.
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            unsafe {
                let gl = &self.egl.gl;
                let k = Kept::take(gl);
                Kept::neutral(gl, None);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
                gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut rgba));
                k.put_back(gl);
            }
            let to = std::env::var("POCKET_CORE_BRICK_DUMP_TO").unwrap_or_else(|_| "/tmp/pocket-core-dump.raw".into());
            let _ = std::fs::write(&to, &upright_xrgb(&rgba, w as usize, h as usize, false, self.request.bottom_left_origin));
            eprintln!("[hw] dump: frame {} {}x{} to {to}", self.seen, w, h);
        }
        let Some(d) = self.direct.as_mut() else { return Some(self.read_back(w, h)) };
        match d.owner.frame(d.held) {
            Step::ReadBack => {}
            Step::Show => {
                d.last = Some((w, h));
                d.fresh = true;
                return None;
            }
            Step::Claim { force } => {
                d.last = Some((w, h));
                d.fresh = true;
                if self.claim(force) {
                    return None;
                }
            }
        }
        Some(self.read_back(w, h))
    }

    /// The w×h frame in our framebuffer, read now (`glReadPixels` in the order the driver gives) and turned upright.
    fn read_back(&mut self, w: u32, h: u32) -> Frame {
        let format = if self.bgra { glow::BGRA } else { glow::RGBA };
        let t = Instant::now();
        self.rgba.resize(w as usize * h as usize * 4, 0);
        // SAFETY: the core's context is current; the buffer holds w×h RGBA. Save/neutralise/restore all pixel-pack
        // parameters and read-framebuffer bindings around `glReadPixels` so cores using PBOs or non-zero pack
        // row-length/skip values (e.g. GLideN64 on Mario Kart 64) never overflow `self.rgba` or see clobbered state.
        unsafe {
            let gl = &self.egl.gl;
            let rgba = &mut self.rgba;
            with_pack_read_state(gl, self.fbo.0.get(), self.egl.es3, || {
                gl.read_pixels(0, 0, w as i32, h as i32, format, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(rgba));
            });
        }
        let read = t.elapsed();
        let data = upright_xrgb(&self.rgba, w as usize, h as usize, self.bgra, self.request.bottom_left_origin);
        let took = t.elapsed();
        self.frames += 1;
        self.cost.read += read;
        self.cost.convert += took - read;
        self.cost.worst = self.cost.worst.max(took);
        Frame { width: w, height: h, pitch: w as usize * 4, format: PIXEL_XRGB8888, data }
    }

    /// The direct way is set up (`Direct`): its renderer wants the Picture settings (`set_picture`).
    pub fn direct_way(&self) -> bool {
        self.direct.is_some()
    }

    /// Whether pocket-core has the screen (`Direct`): then it draws nothing into its window.
    pub fn direct(&self) -> bool {
        self.direct.as_ref().is_some_and(|d| d.owner.claimed)
    }

    /// Screen off or the game held, or its switch-on still running (`held`): the screen isn't taken meanwhile.
    pub fn hold_off(&mut self, held: bool) {
        if let Some(d) = self.direct.as_mut() {
            d.held = held;
        }
    }

    /// The Picture settings the direct way draws with (the bridge's for this game, `brick_picture::Request`): taken when they differ
    /// from the ones it has, the shader they need compiled now.
    pub fn set_picture(&mut self, request: &crate::brick_picture::Request) {
        let gl = &self.egl.gl;
        let Some(d) = self.direct.as_mut().filter(|d| d.layer.request() != Some(request)) else { return };
        // SAFETY: the core's context is current; its state is put back.
        unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, Some(&mut d.vao));
            d.layer.set(request.clone());
            kept.put_back(gl);
        }
    }

    /// Zero-blit direct handoff when a fresh frame arrived (`d.fresh`): invalidates dead depth/stencil
    /// on the core's FBO, binds the finished colour texture directly to `d.layer` (0 `glBlitFramebuffer`),
    /// attaches the alternate ping-pong colour texture to `self.fbo` for the next core frame, and marks a
    /// deferred colour clear for `before_run` so PowerVR fuses it as `LoadOp = CLEAR`.
    ///
    /// # Safety
    /// The core's context is current, its state kept and set for us (`Kept::neutral_scoped`).
    #[allow(clippy::too_many_arguments)]
    unsafe fn present_fresh(
        gl: &glow::Context,
        d: &mut Direct,
        fbo: glow::Framebuffer,
        colors: [glow::Texture; 2],
        write_idx: &mut usize,
        tex_size: (u32, u32),
        request: &Request,
        no_clear: bool,
        pending_fbo_clear: &mut bool,
    ) {
        let (true, Some((w, h))) = (std::mem::take(&mut d.fresh), d.last) else { return };
        let presented_id = rotate_ping_pong_fbo(
            gl,
            fbo.0.get(),
            [colors[0].0.get(), colors[1].0.get()],
            write_idx,
            request.depth,
            request.stencil,
        );
        let presented = if presented_id == colors[0].0.get() { colors[0] } else { colors[1] };
        d.layer.bind_texture(presented, w, h, tex_size, request.bottom_left_origin);
        *pending_fbo_clear = !no_clear;
    }

    /// Takes the screen from `pocket-fb`: once the picture looks as the bridge drew it (unless `force`), registered as its native port
    /// (`pocket_port begin`: it stops drawing) or, after the pause menu, focused again. True: the screen is ours.
    fn claim(&mut self, force: bool) -> bool {
        use crate::control::ipc;
        let gl = &self.egl.gl;
        let fbo = self.fbo;
        let colors = self.colors;
        let tex_size = self.size;
        let request = self.request;
        let no_clear = self.no_clear;
        let write_idx = self.write_idx;
        let Some(d) = self.direct.as_mut() else { return false };
        let screen = (d.screen.0 as u32, d.screen.1 as u32);
        // Bind the current colour texture without rotating `fbo` yet: if the claim is not ready or refused,
        // `frame()` falls through to `read_back` on `self.fbo`, which must still hold this frame.
        // SAFETY: the core's context is current; its state is put back.
        let ready = unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, Some(&mut d.vao));
            if let Some((w, h)) = d.last {
                d.layer.bind_texture(colors[write_idx], w, h, tex_size, request.bottom_left_origin);
            }
            let ready = force || d.layer.ready(screen);
            kept.put_back(gl);
            ready
        };
        if !ready {
            d.owner.claimed(Claimed::NotYet);
            return false;
        }
        let command = if d.owner.registered { r#"[app_id="pocket-native-port"] focus"#.to_string() } else { format!("pocket_port begin {}", std::process::id()) };
        let ok = ipc::request(ipc::RUN_COMMAND, &command, Duration::from_millis(300)).is_ok_and(|r| ipc::all_succeeded(&r));
        eprintln!("[hw] direct: {command}: {}{}", if ok { "the screen is ours" } else { "refused, read back" }, if force { " (the frame around the picture not ready)" } else { "" });
        d.owner.claimed(if ok { Claimed::Ours } else { Claimed::Refused });
        if ok {
            // SAFETY: the core's context is current; rotate the ping-pong FBO now that direct mode owns the screen.
            unsafe {
                let kept = Kept::take(gl);
                Kept::neutral(gl, Some(&mut d.vao));
                Self::present_fresh(gl, d, fbo, colors, &mut self.write_idx, tex_size, &request, no_clear, &mut self.pending_fbo_clear);
                kept.put_back(gl);
            }
        }
        ok
    }

    /// The picture the renderer has (the frame on show), read back once: a photo, a screenshot, a save state's picture. None without
    /// the screen: the window's picture is the one then (`last_frame`).
    pub fn snapshot(&self) -> Option<Frame> {
        let d = self.direct.as_ref().filter(|d| d.owner.claimed)?;
        Self::read_picture(&self.egl.gl, d)
    }

    fn read_picture(gl: &glow::Context, d: &Direct) -> Option<Frame> {
        // SAFETY: the core's context is current; its state is put back.
        unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, None);
            let frame = d.layer.read_picture();
            kept.put_back(gl);
            frame
        }
    }

    /// With the screen taken: the frame on show copied on the GPU for a moment's photo (pocket-core keeps one every 2 s, `album_keep`),
    /// read only when a photo is taken (`kept`). The slot it went into; None without the screen (the read-back has `last_frame`).
    pub fn keep(&mut self) -> Option<usize> {
        let gl = &self.egl.gl;
        let d = self.direct.as_mut().filter(|d| d.owner.claimed)?;
        let (src, w, h, bottom_left) = d.layer.picture_with_origin()?;
        let slot = d.kept_next % KEPT;
        // SAFETY: the core's context is current; the copies' framebuffers and the slot's texture are ours; the core's state is put back.
        let copied = unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, None);
            let copied = Self::copy_into(gl, d, slot, src, (w, h), bottom_left);
            kept.put_back(gl);
            copied
        };
        copied?;
        d.kept_next += 1;
        Some(slot)
    }

    /// `keep`'s copy, texture to texture on the GPU, flipped upright when `bottom_left` is true.
    ///
    /// # Safety
    /// The core's context is current, its state kept.
    unsafe fn copy_into(gl: &glow::Context, d: &mut Direct, slot: usize, src: glow::Texture, (w, h): (u32, u32), bottom_left: bool) -> Option<()> {
        let (read, draw) = match d.copy_fbos {
            Some(f) => f,
            None => *d.copy_fbos.insert((gl.create_framebuffer().ok()?, gl.create_framebuffer().ok()?)),
        };
        if d.kept.len() <= slot {
            let t = gl.create_texture().ok()?;
            d.kept.push((t, (0, 0)));
        }
        let (tex, size) = &mut d.kept[slot];
        if *size != (w, h) {
            gl.bind_texture(glow::TEXTURE_2D, Some(*tex));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
            *size = (w, h);
        }
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
        gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(src), 0);
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
        gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(*tex), 0);
        let (y0, y1) = if bottom_left { (h as i32, 0) } else { (0, h as i32) };
        gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, y0, w as i32, y1, glow::COLOR_BUFFER_BIT, glow::NEAREST);
        Some(())
    }

    /// The picture `keep` put in `slot`, read back now (XRGB8888, upright as the renderer holds it).
    pub fn kept(&self, slot: usize) -> Option<Frame> {
        let d = self.direct.as_ref()?;
        let (tex, (w, h)) = *d.kept.get(slot)?;
        let (read, _) = d.copy_fbos?;
        if w == 0 {
            return None;
        }
        let gl = &self.egl.gl;
        let mut data = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: the core's context is current; the buffer holds w×h RGBA; the core's state is put back.
        unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, None);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut data));
            kept.put_back(gl);
        }
        // RGBA to XRGB8888's B, G, R, X, as `Renderer::read_frame`.
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Some(Frame { width: w, height: h, pitch: w as usize * 4, format: PIXEL_XRGB8888, data })
    }

    /// The pause menu's picture and the Picture page's preview on the direct way: the frame the renderer has, drawn at `w` by `h` with
    /// the settings as the menu has them now (`set_picture` first), as the screen shows it (RGBA, top row first), and where the game
    /// sits in it. None before the direct way had a frame: the bridge's renderer has the picture then.
    pub fn shot(&mut self, w: u32, h: u32) -> Option<(Vec<u8>, Option<crate::preview::GameRect>)> {
        let gl = &self.egl.gl;
        let fbo = self.fbo;
        let colors = self.colors;
        let tex_size = self.size;
        let request = self.request;
        let no_clear = self.no_clear;
        let d = self.direct.as_mut().filter(|d| d.last.is_some() && d.layer.active())?;
        // SAFETY: the core's context is current; its state is put back.
        unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, Some(&mut d.vao));
            Self::present_fresh(gl, d, fbo, colors, &mut self.write_idx, tex_size, &request, no_clear, &mut self.pending_fbo_clear);
            let shot = d.layer.shot(w, h).map(|rgba| (rgba, d.layer.game_rect(w, h)));
            kept.put_back(gl);
            shot
        }
    }

    /// With the screen taken: the frame on it as the settings say with `hud` over it, then the swap. Called once a loop (pocket-core's
    /// `draw`), so a duped frame still shows the overlay moving.
    pub fn show(&mut self, hud: &mut crate::overlay::Hud) {
        let gl = &self.egl.gl;
        let fbo = self.fbo;
        let colors = self.colors;
        let tex_size = self.size;
        let request = self.request;
        let no_clear = self.no_clear;
        let fence = should_fence(self.gpu_behind);
        let es3 = self.egl.es3;
        let Some(d) = self.direct.as_mut().filter(|d| d.owner.claimed) else { return };
        let t = Instant::now();
        let screen = (d.screen.0 as u32, d.screen.1 as u32);
        if let Err((code, e)) = self.egl.on_window_with_code(true) {
            eprintln!("[hw] direct: {e}");
            let lost = code == EGL_CONTEXT_LOST;
            if lost {
                self.context_lost = true;
            }
            if d.owner.swap_result(false, lost) {
                Self::release_port(d, &e);
            }
            return;
        }
        let hud_active = d.overlay.is_some() && !hud.quiet();
        let scope = KeptScope::draw(d.layer.can_sample_direct(), d.layer.shows_frame(), d.layer.frame_pending(), hud_active);
        // SAFETY: the core's context is current; only the draw-touched state subset is kept around our draw and put back after swap.
        let kept = unsafe {
            let kept = Kept::take_scoped(gl, scope);
            let vao_id = {
                if d.vao.is_none() {
                    d.vao = gl.create_vertex_array().ok();
                }
                d.vao.map(|v| v.0.get())
            };
            Kept::neutral_scoped(gl, scope, vao_id);
            Self::present_fresh(gl, d, fbo, colors, &mut self.write_idx, tex_size, &request, no_clear, &mut self.pending_fbo_clear);
            // Still bound here: the core's framebuffer with its next texture (a fresh frame), or whatever the core drew into last
            // (a repeated one). The picture and the overlay go to the screen.
            gl.bind_fb(glow::DRAW_FRAMEBUFFER, None);
            kept
        };
        d.layer.set_tint(hud.tint);
        let drawn = d.layer.draw_on(screen);
        if drawn.is_ok() {
            if let Some(o) = d.overlay.as_mut() {
                if hud_active {
                    o.draw_without_tint(d.layer.gl(), hud, screen.0, screen.1);
                }
            }
            if es3 {
                // SAFETY: the screen is still the draw framebuffer; discard unused depth/stencil tiles on TBDR GPUs. The read binding
                // stays the core's.
                unsafe { gl.invalidate_framebuffer(glow::DRAW_FRAMEBUFFER, &[glow::DEPTH, glow::STENCIL]) };
            }
        }
        let drew = t.elapsed();
        let swap_err: Option<(bool, String)> = match drawn {
            Ok(()) => match self.egl.swap_with_code() {
                Ok(()) => None,
                Err((code, e)) => Some((code == EGL_CONTEXT_LOST, e)),
            },
            Err(e) => Some((false, e)),
        };
        if let Some((_, ref e)) = swap_err {
            eprintln!("[hw] direct: {e}");
        }
        // SAFETY: as above; the fence is `before_run`'s, skipped when `gpu_behind == 0`.
        unsafe {
            if fence {
                if let Ok(f) = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) {
                    self.fences.push_back(f);
                }
            }
            kept.put_back(gl);
        }
        if let Err(e) = self.egl.on_window(false) {
            eprintln!("[hw] direct: {e}");
        }
        match swap_err {
            None => {
                d.owner.swap_result(true, false);
            }
            Some((lost, e)) => {
                if lost {
                    self.context_lost = true;
                }
                if d.owner.swap_result(false, lost) {
                    Self::release_port(d, &e);
                }
            }
        }
        let took = t.elapsed();
        d.shown += 1;
        d.draw += drew;
        d.swap += took - drew;
        d.worst = d.worst.max(took);
    }

    /// Hands the screen back to `pocket-fb` after a permanent direct swap failure so read-back takes over visibly.
    fn release_port(d: &mut Direct, detail: &str) {
        eprintln!("[hw] direct: falling back to read-back ({detail})");
        if std::mem::replace(&mut d.owner.registered, false) {
            use crate::control::ipc;
            let _ = ipc::request(ipc::RUN_COMMAND, &format!("pocket_port end {}", std::process::id()), Duration::from_millis(300));
        }
    }

    /// Pause: the screen goes back to `pocket-fb` (the pause menu draws there) with the frame on show frozen into the
    /// layer's own texture (so pause previews and Picture settings remain stable) and read back once for the game's window.
    /// None when pocket-core didn't have the screen.
    pub fn release(&mut self) -> Option<Frame> {
        let gl = &self.egl.gl;
        let fbo = self.fbo;
        let colors = self.colors;
        let tex_size = self.size;
        let request = self.request;
        let no_clear = self.no_clear;
        let d = self.direct.as_mut()?;
        if !d.owner.pause() {
            return None;
        }
        // SAFETY: the core's context is current; its state is kept once across handoff, freeze and read-back.
        unsafe {
            let kept = Kept::take(gl);
            Kept::neutral(gl, Some(&mut d.vao));
            Self::present_fresh(gl, d, fbo, colors, &mut self.write_idx, tex_size, &request, no_clear, &mut self.pending_fbo_clear);
            d.layer.materialize();
            let frame = d.layer.read_picture();
            kept.put_back(gl);
            frame
        }
    }

    /// Drains pending GPU work before system suspend (`Sleep`): leaves the window surface and waits for submitted
    /// commands to complete so the GPU driver is idle across suspend without disturbing `Owner`'s resume state.
    pub fn drain_for_sleep(&mut self) {
        let _ = self.egl.on_window(false);
        // SAFETY: the core's context is current on this thread.
        unsafe { self.egl.gl.finish(); }
    }

    /// Before the core runs: performs any deferred colour clear on the newly active ping-pong FBO (so PowerVR TBDR
    /// merges it into the core's pass as `LoadOp = CLEAR`) and enforces `GPU_BEHIND` when fences are enabled.
    pub fn before_run(&mut self) {
        if std::mem::take(&mut self.pending_fbo_clear) {
            // SAFETY: the core's context is current on its offscreen/core surface; minimal 4-state clear.
            unsafe { clear_fbo_minimal(&self.egl.gl, self.fbo.0.get()); }
        }
        let behind = self.gpu_behind;
        if !should_fence(behind) {
            while let Some(f) = self.fences.pop_front() {
                // SAFETY: the core's context is current; the fence is ours.
                unsafe { self.egl.gl.delete_sync(f) };
            }
            return;
        }
        if self.fences.len() < behind {
            return;
        }
        let Some(f) = self.fences.pop_front() else { return };
        let t = Instant::now();
        // SAFETY: the core's context is current; the fence is ours, waited for once and deleted.
        unsafe {
            let gl = &self.egl.gl;
            let done = gl.client_wait_sync(f, 0, 0);
            if done == glow::TIMEOUT_EXPIRED {
                gl.client_wait_sync(f, glow::SYNC_FLUSH_COMMANDS_BIT, 100_000_000);
                self.waits += 1;
                self.waited += t.elapsed();
            }
            gl.delete_sync(f);
        }
    }

    /// Continue: the screen is taken again with the next frame.
    pub fn resumed(&mut self) {
        if let Some(d) = self.direct.as_mut() {
            d.owner.resume();
        }
    }

    /// The order frames are read in, for the log.
    fn way(&self) -> &'static str {
        if self.bgra { "bgra" } else { "rgba" }
    }

    /// The core's `context_destroy`, once, before `retro_unload_game` (RetroArch's order); the read-back's numbers to the log.
    /// Returns `false` if re-activating the core's EGL context failed (context lost).
    pub fn destroy(&mut self) -> bool {
        if std::mem::replace(&mut self.destroyed, true) {
            return !self.context_lost;
        }
        if self.frames > 0 {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(self.frames);
            let c = &self.cost;
            eprintln!(
                "[hw] {} frames read back ({}, {}x{} max), {:.2} ms each: read {:.2}, convert {:.2}; worst {:.2} ms",
                self.frames,
                self.way(),
                self.size.0,
                self.size.1,
                ms(c.read + c.convert),
                ms(c.read),
                ms(c.convert),
                c.worst.as_secs_f64() * 1000.0
            );
        }
        if self.direct.as_ref().is_some_and(|d| d.owner.registered) {
            use crate::control::ipc;
            let _ = ipc::request(ipc::RUN_COMMAND, &format!("pocket_port end {}", std::process::id()), Duration::from_millis(300));
        }
        if let Some(d) = self.direct.as_ref().filter(|d| d.shown > 0) {
            let ms = |t: Duration| t.as_secs_f64() * 1000.0 / f64::from(d.shown);
            eprintln!("[hw] direct: {} frames on the screen, {:.2} ms each: picture and overlay {:.2}, swap {:.2}; worst {:.2} ms; waited for the GPU {} times, {:.2} ms each", d.shown, ms(d.draw + d.swap), ms(d.draw), ms(d.swap), d.worst.as_secs_f64() * 1000.0, self.waits, self.waited.as_secs_f64() * 1000.0 / f64::from(self.waits.max(1)));
        }
        // SAFETY: `ensure_offscreen_current()` forces EGL validation to detect any silent context loss before teardown.
        let ok = unsafe { self.request.destroy_context(|| self.egl.ensure_offscreen_current(), &self.egl.gl) };
        if !ok {
            self.context_lost = true;
        }
        ok
    }
}


#[cfg(test)]
mod tests {
    use super::{direct_screen_ok, direct_wanted, offscreen_window, upright_xrgb, Claimed, Owner, Step, CLAIM_AFTER, CLAIM_WAIT_MAX};
    use crate::brick_profile::Board;
    use std::ffi::OsStr;

    /// Frames until `frame` stops reading back; the step it ends on.
    fn until_not_read_back(o: &mut Owner, held: bool, max: u32) -> (u32, Step) {
        for n in 1..=max {
            let step = o.frame(held);
            if step != Step::ReadBack {
                return (n, step);
            }
        }
        (max, Step::ReadBack)
    }

    #[test]
    fn the_direct_way_is_the_bricks_by_default_and_the_switch_wins() {
        assert!(direct_wanted(None, Some(Board::Brick)), "Brick: direct scanout on by default");
        assert!(direct_wanted(None, Some(Board::BrickPro)), "Brick Pro shares the Brick GE8300 1024x768 pipeline");
        assert!(!direct_wanted(None, Some(Board::SmartPro)), "Smart Pro keeps read-back by default");
        assert!(!direct_wanted(None, Some(Board::SmartProS)), "Smart Pro S keeps read-back by default");
        assert!(!direct_wanted(None, None), "host and non-Brick targets never enable direct scanout on their own");
        assert!(!direct_wanted(Some(OsStr::new("0")), Some(Board::Brick)), "0 switches it off on Brick");
        assert!(!direct_wanted(Some(OsStr::new("0")), Some(Board::BrickPro)), "0 switches it off on Brick Pro");
        assert!(direct_wanted(Some(OsStr::new("1")), Some(Board::SmartPro)), "override still forces direct on Smart Pro");
        assert!(direct_wanted(Some(OsStr::new("1")), None), "any non-zero value asks for it anywhere");
        assert!(direct_screen_ok(Some(Board::Brick), (1024, 768)));
        assert!(direct_screen_ok(Some(Board::BrickPro), (1024, 768)));
        assert!(!direct_screen_ok(Some(Board::BrickPro), (768, 1024)), "rotated or mismatched viewport must fall back to read-back");
        assert!(!direct_screen_ok(Some(Board::BrickPro), (0, 0)));
        assert!(direct_screen_ok(Some(Board::SmartPro), (1280, 720)));
        assert!(!direct_screen_ok(Some(Board::SmartPro), (1024, 768)));
        assert!(direct_screen_ok(Some(Board::SmartProS), (1280, 720)));
        assert!(!direct_screen_ok(Some(Board::SmartProS), (1024, 768)));
        assert!(direct_screen_ok(None, (640, 480)) && !direct_screen_ok(None, (0, 480)));
    }

    #[test]
    fn a_3d_core_on_the_smart_pro_s_reads_back_from_a_render_node_context_and_every_other_board_keeps_its_pbuffer() {
        assert_eq!(offscreen_window(None, Some(Board::SmartProS)), "gbm-pbuffer", "Mali: a GBM render device, never the display's master");
        for board in [Some(Board::Brick), Some(Board::BrickPro), Some(Board::SmartPro), None] {
            assert_eq!(offscreen_window(None, board), "pbuffer", "{board:?}: PowerVR's own display, as before");
        }
        assert_eq!(offscreen_window(Some(OsStr::new("pbuffer")), Some(Board::SmartProS)), "pbuffer");
        assert_eq!(offscreen_window(Some(OsStr::new("gbm-pbuffer")), Some(Board::Brick)), "gbm-pbuffer");
        assert_eq!(offscreen_window(Some(OsStr::new("null")), Some(Board::Brick)), "pbuffer", "never the screen's window by a typo");
    }

    #[test]
    fn texzero_applies_to_powervr_boards_and_skips_mali_smart_pro_s_by_default() {
        use super::texzero_wanted;
        assert!(texzero_wanted("mupen64plus_next", None, Some(Board::Brick)));
        assert!(texzero_wanted("mupen64plus_next", None, Some(Board::SmartPro)));
        assert!(texzero_wanted("mupen64plus_next", None, Some(Board::BrickPro)));
        assert!(!texzero_wanted("mupen64plus_next", None, Some(Board::SmartProS)), "Mali-G57 does not need PowerVR texture zeroing");
        assert!(texzero_wanted("mupen64plus_next", Some(OsStr::new("1")), Some(Board::SmartProS)), "explicit override wins");
        assert!(!texzero_wanted("mupen64plus_next", Some(OsStr::new("0")), Some(Board::Brick)));
        assert!(!texzero_wanted("ppsspp", None, Some(Board::Brick)));
    }

    #[test]
    fn the_screen_is_taken_after_the_start_and_never_while_held() {
        let mut o = Owner::default();
        // The screen dark, the game held or its switch-on running: read back, the count waits.
        assert_eq!(until_not_read_back(&mut o, true, 500), (500, Step::ReadBack));
        assert_eq!(until_not_read_back(&mut o, false, 500), (8, Step::Claim { force: false }), "with the 8th frame once nothing holds it: well under half a second");
        o.claimed(Claimed::Ours);
        assert!(o.claimed && o.registered);
        assert_eq!(o.frame(false), Step::Show);
        assert_eq!(o.frame(true), Step::Show, "a dark screen keeps it (pocket-core draws nothing then)");
    }

    #[test]
    fn a_claim_waits_for_the_frame_around_the_picture_but_not_for_ever() {
        let mut o = Owner::default();
        assert_eq!(until_not_read_back(&mut o, false, 500).1, Step::Claim { force: false });
        for _ in 0..CLAIM_WAIT_MAX {
            o.claimed(Claimed::NotYet);
            assert!(matches!(o.frame(false), Step::Claim { .. }), "asked again with the next frame");
        }
        o.claimed(Claimed::NotYet);
        assert_eq!(o.frame(false), Step::Claim { force: true }, "taken anyway after {CLAIM_WAIT_MAX} frames");
    }

    #[test]
    fn a_refused_claim_reads_back_for_the_rest_of_the_game() {
        let mut o = Owner::default();
        until_not_read_back(&mut o, false, 500);
        o.claimed(Claimed::Refused);
        assert_eq!(until_not_read_back(&mut o, false, 1000), (1000, Step::ReadBack));
        o.pause();
        o.resume();
        assert_eq!(until_not_read_back(&mut o, false, 1000), (1000, Step::ReadBack), "Continue doesn't ask again");
    }

    #[test]
    fn the_pause_menu_gets_the_screen_and_continue_takes_it_with_the_next_frame() {
        let mut o = Owner::default();
        until_not_read_back(&mut o, false, 500);
        o.claimed(Claimed::Ours);
        assert!(o.pause(), "had the screen: its frame goes into the window");
        assert!(!o.claimed);
        assert!(!o.pause(), "a second pause has nothing to give back");
        assert_eq!(until_not_read_back(&mut o, false, 100), (100, Step::ReadBack), "paused: the bridge's");
        o.resume();
        assert_eq!(o.frame(false), Step::Claim { force: false }, "pocket-ui gave the screen to the native port: the next frame takes it");
        o.claimed(Claimed::Ours);
        assert_eq!(o.frame(false), Step::Show);
    }

    #[test]
    fn a_pause_before_the_screen_was_taken_keeps_the_starts_count() {
        let mut o = Owner::default();
        let early = CLAIM_AFTER / 2;
        assert!(early > 0 && early < CLAIM_AFTER);
        assert_eq!(until_not_read_back(&mut o, false, early), (early, Step::ReadBack));
        assert!(!o.pause(), "nothing to give back");
        o.resume();
        assert_eq!(until_not_read_back(&mut o, false, 500), (CLAIM_AFTER - early, Step::Claim { force: false }), "the rest of the start's count: the window is the one on show");
    }

    /// Two rows of two pixels, red green / blue white, as the GPU's bottom row first.
    const RGBA_BOTTOM_FIRST: [u8; 16] = [0, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255];

    /// The N64 border (Brick, 2026-11-26): GLideN64's new picture textures came with the PowerVR driver's old memory, shown in the black
    /// frame around the picture. No test saw it: Mesa, where the tests run, hands out zeroed textures; only the policy is testable here.
    #[test]
    fn the_n64_cores_new_pictures_are_cleared_in_every_size_it_makes_and_nothing_else_is() {
        use super::picture_clear;
        for (w, h) in [(640, 480), (320, 240), (292, 240), (640, 526), (640, 580), (1280, 960)] {
            assert_eq!(picture_clear(true, glow::TEXTURE_2D, glow::RGBA8, w, h), Some((glow::RGBA, glow::UNSIGNED_BYTE, 4)), "{w}x{h}");
        }
        assert!(picture_clear(true, glow::TEXTURE_2D, glow::RGB565, 320, 240).is_some());
        assert_eq!(picture_clear(false, glow::TEXTURE_2D, glow::RGBA8, 640, 480), None, "other cores keep the driver's texture");
        assert_eq!(picture_clear(true, glow::TEXTURE_2D, glow::RGBA8, 64, 32), None, "the N64's own small textures are filled by the core");
        assert_eq!(picture_clear(true, glow::TEXTURE_2D, glow::DEPTH_COMPONENT24, 640, 480), None, "depth stays");
        assert_eq!(picture_clear(true, glow::TEXTURE_2D_ARRAY, glow::RGBA8, 640, 480), None);
    }

    #[test]
    fn rgba_read_from_the_bottom_comes_out_upright_as_xrgb() {
        let px = upright_xrgb(&RGBA_BOTTOM_FIRST, 2, 2, false, true);
        assert_eq!(px, [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0], "red green on top, blue white below");
    }

    #[test]
    fn bgra_is_kept_with_x_zero_and_the_rows_stay_without_flip() {
        let bgra: Vec<u8> = RGBA_BOTTOM_FIRST.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        assert_eq!(upright_xrgb(&bgra, 2, 2, true, false), [255, 0, 0, 0, 255, 255, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0]);
        assert_eq!(upright_xrgb(&bgra, 2, 2, true, true), upright_xrgb(&RGBA_BOTTOM_FIRST, 2, 2, false, true));
    }

    #[test]
    fn a_short_read_leaves_the_missing_rows_black() {
        assert_eq!(upright_xrgb(&RGBA_BOTTOM_FIRST[..8], 2, 2, false, false), [255, 0, 0, 0, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn fence_sync_is_skipped_when_gpu_behind_is_zero() {
        use super::{should_fence, GPU_BEHIND};
        assert_eq!(GPU_BEHIND, 0);
        assert!(!should_fence(0));
        assert!(should_fence(1));
        assert!(should_fence(2));
    }

    #[test]
    fn direct_swap_errors_fall_back_to_read_back_permanently() {
        use super::SWAP_ERROR_LIMIT;
        let mut o = Owner::default();
        until_not_read_back(&mut o, false, 500);
        o.claimed(Claimed::Ours);
        assert_eq!(o.frame(false), Step::Show);
        // Transient errors below limit keep direct mode, and a good swap resets the streak.
        for _ in 1..SWAP_ERROR_LIMIT {
            assert!(!o.swap_result(false, false));
            assert!(o.claimed);
        }
        assert!(!o.swap_result(true, false));
        // Reaching the consecutive limit drops direct mode permanently.
        for _ in 1..SWAP_ERROR_LIMIT {
            assert!(!o.swap_result(false, false));
        }
        assert!(o.swap_result(false, false));
        assert!(!o.claimed);
        assert_eq!(until_not_read_back(&mut o, false, 200), (200, Step::ReadBack));
        o.pause();
        o.resume();
        assert_eq!(until_not_read_back(&mut o, false, 200), (200, Step::ReadBack), "never reclaims after fallback");
    }

    #[test]
    fn context_lost_falls_back_to_read_back_immediately() {
        let mut o = Owner::default();
        until_not_read_back(&mut o, false, 500);
        o.claimed(Claimed::Ours);
        assert!(o.swap_result(false, true));
        assert!(!o.claimed);
        assert_eq!(until_not_read_back(&mut o, false, 100), (100, Step::ReadBack));
    }

    mod mock_gl_tests {
        use super::super::{clear_fbo_minimal, rotate_ping_pong_fbo, with_pack_read_state, Kept, KeptScope, StateGl};
        use std::cell::{Cell, RefCell};
        use std::collections::BTreeMap;

        #[derive(Debug, Clone, PartialEq)]
        enum Event {
            BindFb(u32, Option<u32>),
            /// (the framebuffer bound for drawing, the texture attached to it)
            AttachDrawTex(u32, u32),
            InvalidateFb(u32, Vec<u32>),
            ClearColorBit,
        }

        struct MockStateGl {
            gets: Cell<usize>,
            ints: RefCell<BTreeMap<u32, i32>>,
            i4: RefCell<BTreeMap<u32, [i32; 4]>>,
            f4: RefCell<BTreeMap<u32, [f32; 4]>>,
            caps: RefCell<BTreeMap<u32, bool>>,
            events: RefCell<Vec<Event>>,
            pixel_stores: RefCell<Vec<(u32, i32)>>,
            blend_ops: Cell<usize>,
        }

        impl MockStateGl {
            fn core_state() -> Self {
                let mut ints = BTreeMap::new();
                ints.insert(glow::ACTIVE_TEXTURE, glow::TEXTURE2 as i32);
                ints.insert(glow::DRAW_FRAMEBUFFER_BINDING, 7);
                ints.insert(glow::READ_FRAMEBUFFER_BINDING, 8);
                ints.insert(glow::RENDERBUFFER_BINDING, 9);
                ints.insert(glow::CURRENT_PROGRAM, 11);
                ints.insert(glow::VERTEX_ARRAY_BINDING, 12);
                ints.insert(glow::ARRAY_BUFFER_BINDING, 13);
                ints.insert(glow::PIXEL_PACK_BUFFER_BINDING, 14);
                ints.insert(glow::PIXEL_UNPACK_BUFFER_BINDING, 15);
                ints.insert(glow::TEXTURE_BINDING_2D, 16);
                ints.insert(glow::SAMPLER_BINDING, 17);
                ints.insert(glow::BLEND_SRC_RGB, glow::SRC_ALPHA as i32);
                ints.insert(glow::BLEND_DST_RGB, glow::ONE_MINUS_SRC_ALPHA as i32);
                ints.insert(glow::BLEND_SRC_ALPHA, glow::ONE as i32);
                ints.insert(glow::BLEND_DST_ALPHA, glow::ZERO as i32);
                ints.insert(glow::BLEND_EQUATION_RGB, glow::FUNC_REVERSE_SUBTRACT as i32);
                ints.insert(glow::BLEND_EQUATION_ALPHA, glow::FUNC_ADD as i32);
                ints.insert(glow::UNPACK_ALIGNMENT, 1);
                ints.insert(glow::UNPACK_ROW_LENGTH, 320);
                ints.insert(glow::UNPACK_SKIP_ROWS, 2);
                ints.insert(glow::UNPACK_SKIP_PIXELS, 4);
                ints.insert(glow::UNPACK_IMAGE_HEIGHT, 0);
                ints.insert(glow::UNPACK_SKIP_IMAGES, 0);
                ints.insert(glow::PACK_ALIGNMENT, 2);
                ints.insert(glow::PACK_ROW_LENGTH, 640);
                ints.insert(glow::PACK_SKIP_ROWS, 1);
                ints.insert(glow::PACK_SKIP_PIXELS, 3);
                ints.insert(glow::READ_BUFFER, glow::COLOR_ATTACHMENT0 as i32);

                let mut i4 = BTreeMap::new();
                i4.insert(glow::VIEWPORT, [10, 20, 640, 480]);
                i4.insert(glow::SCISSOR_BOX, [5, 6, 300, 200]);
                i4.insert(glow::COLOR_WRITEMASK, [1, 0, 1, 0]);

                let mut f4 = BTreeMap::new();
                f4.insert(glow::COLOR_CLEAR_VALUE, [0.25, 0.5, 0.75, 1.0]);
                f4.insert(glow::BLEND_COLOR, [0.1, 0.2, 0.3, 0.4]);

                let mut caps = BTreeMap::new();
                caps.insert(glow::BLEND, true);
                caps.insert(glow::SCISSOR_TEST, true);
                caps.insert(glow::DEPTH_TEST, true);
                caps.insert(glow::STENCIL_TEST, false);
                caps.insert(glow::CULL_FACE, true);
                caps.insert(glow::RASTERIZER_DISCARD, false);
                caps.insert(glow::POLYGON_OFFSET_FILL, true);
                caps.insert(glow::SAMPLE_ALPHA_TO_COVERAGE, false);
                caps.insert(glow::SAMPLE_COVERAGE, false);

                Self {
                    gets: Cell::new(0),
                    ints: RefCell::new(ints),
                    i4: RefCell::new(i4),
                    f4: RefCell::new(f4),
                    caps: RefCell::new(caps),
                    events: RefCell::new(Vec::new()),
                    pixel_stores: RefCell::new(Vec::new()),
                    blend_ops: Cell::new(0),
                }
            }
        }

        impl StateGl for MockStateGl {
            unsafe fn get_i32(&self, param: u32) -> i32 {
                self.gets.set(self.gets.get() + 1);
                *self.ints.borrow().get(&param).unwrap_or(&0)
            }
            unsafe fn get_i32_4(&self, param: u32) -> [i32; 4] {
                self.gets.set(self.gets.get() + 1);
                *self.i4.borrow().get(&param).unwrap_or(&[0; 4])
            }
            unsafe fn get_f32_4(&self, param: u32) -> [f32; 4] {
                self.gets.set(self.gets.get() + 1);
                *self.f4.borrow().get(&param).unwrap_or(&[0.0; 4])
            }
            unsafe fn is_cap_enabled(&self, cap: u32) -> bool {
                self.gets.set(self.gets.get() + 1);
                *self.caps.borrow().get(&cap).unwrap_or(&false)
            }
            unsafe fn enable_cap(&self, cap: u32) { self.caps.borrow_mut().insert(cap, true); }
            unsafe fn disable_cap(&self, cap: u32) { self.caps.borrow_mut().insert(cap, false); }
            unsafe fn active_tex(&self, unit: u32) { self.ints.borrow_mut().insert(glow::ACTIVE_TEXTURE, unit as i32); }
            unsafe fn bind_fb(&self, target: u32, fb: Option<u32>) {
                self.events.borrow_mut().push(Event::BindFb(target, fb));
                let v = fb.map_or(0, |id| id as i32);
                if target == glow::FRAMEBUFFER || target == glow::DRAW_FRAMEBUFFER {
                    self.ints.borrow_mut().insert(glow::DRAW_FRAMEBUFFER_BINDING, v);
                }
                if target == glow::FRAMEBUFFER || target == glow::READ_FRAMEBUFFER {
                    self.ints.borrow_mut().insert(glow::READ_FRAMEBUFFER_BINDING, v);
                }
            }
            unsafe fn bind_rb(&self, rb: Option<u32>) {
                self.ints.borrow_mut().insert(glow::RENDERBUFFER_BINDING, rb.map_or(0, |id| id as i32));
            }
            unsafe fn use_prog(&self, prog: Option<u32>) {
                self.ints.borrow_mut().insert(glow::CURRENT_PROGRAM, prog.map_or(0, |id| id as i32));
            }
            unsafe fn bind_vao(&self, vao: Option<u32>) {
                self.ints.borrow_mut().insert(glow::VERTEX_ARRAY_BINDING, vao.map_or(0, |id| id as i32));
            }
            unsafe fn bind_buf(&self, target: u32, buf: Option<u32>) {
                let key = match target {
                    glow::ARRAY_BUFFER => glow::ARRAY_BUFFER_BINDING,
                    glow::PIXEL_PACK_BUFFER => glow::PIXEL_PACK_BUFFER_BINDING,
                    glow::PIXEL_UNPACK_BUFFER => glow::PIXEL_UNPACK_BUFFER_BINDING,
                    _ => target,
                };
                self.ints.borrow_mut().insert(key, buf.map_or(0, |id| id as i32));
            }
            unsafe fn bind_tex_2d(&self, tex: Option<u32>) {
                self.ints.borrow_mut().insert(glow::TEXTURE_BINDING_2D, tex.map_or(0, |id| id as i32));
            }
            unsafe fn bind_samp(&self, _unit: u32, sampler: Option<u32>) {
                self.ints.borrow_mut().insert(glow::SAMPLER_BINDING, sampler.map_or(0, |id| id as i32));
            }
            unsafe fn set_viewport(&self, x: i32, y: i32, w: i32, h: i32) {
                self.i4.borrow_mut().insert(glow::VIEWPORT, [x, y, w, h]);
            }
            unsafe fn set_scissor(&self, x: i32, y: i32, w: i32, h: i32) {
                self.i4.borrow_mut().insert(glow::SCISSOR_BOX, [x, y, w, h]);
            }
            unsafe fn set_clear_color(&self, r: f32, g: f32, b: f32, a: f32) {
                self.f4.borrow_mut().insert(glow::COLOR_CLEAR_VALUE, [r, g, b, a]);
            }
            unsafe fn set_blend_color(&self, r: f32, g: f32, b: f32, a: f32) {
                self.blend_ops.set(self.blend_ops.get() + 1);
                self.f4.borrow_mut().insert(glow::BLEND_COLOR, [r, g, b, a]);
            }
            unsafe fn set_blend_func_sep(&self, sr: u32, dr: u32, sa: u32, da: u32) {
                self.blend_ops.set(self.blend_ops.get() + 1);
                let mut m = self.ints.borrow_mut();
                m.insert(glow::BLEND_SRC_RGB, sr as i32);
                m.insert(glow::BLEND_DST_RGB, dr as i32);
                m.insert(glow::BLEND_SRC_ALPHA, sa as i32);
                m.insert(glow::BLEND_DST_ALPHA, da as i32);
            }
            unsafe fn set_blend_eq_sep(&self, rgb: u32, alpha: u32) {
                self.blend_ops.set(self.blend_ops.get() + 1);
                let mut m = self.ints.borrow_mut();
                m.insert(glow::BLEND_EQUATION_RGB, rgb as i32);
                m.insert(glow::BLEND_EQUATION_ALPHA, alpha as i32);
            }
            unsafe fn set_color_mask(&self, r: bool, g: bool, b: bool, a: bool) {
                self.i4.borrow_mut().insert(glow::COLOR_WRITEMASK, [i32::from(r), i32::from(g), i32::from(b), i32::from(a)]);
            }
            unsafe fn set_pixel_store(&self, param: u32, value: i32) {
                self.pixel_stores.borrow_mut().push((param, value));
                self.ints.borrow_mut().insert(param, value);
            }
            unsafe fn clear_color_bit(&self) {
                self.events.borrow_mut().push(Event::ClearColorBit);
            }
            unsafe fn attach_draw_tex(&self, tex: u32) {
                let fbo = self.ints.borrow()[&glow::DRAW_FRAMEBUFFER_BINDING] as u32;
                self.events.borrow_mut().push(Event::AttachDrawTex(fbo, tex));
            }
            unsafe fn invalidate_fb(&self, target: u32, attachments: &[u32]) {
                self.events.borrow_mut().push(Event::InvalidateFb(target, attachments.to_vec()));
            }
            unsafe fn set_read_buffer(&self, src: u32) {
                self.ints.borrow_mut().insert(glow::READ_BUFFER, src as i32);
            }
        }

        #[test]
        fn steady_state_kept_scope_cuts_gl_gets_and_restores_every_core_state() {
            let gl = MockStateGl::core_state();
            let scope = KeptScope::draw(true, false, false, false);
            let before_ints = gl.ints.borrow().clone();
            let before_i4 = gl.i4.borrow().clone();
            let before_f4 = gl.f4.borrow().clone();
            let before_caps = gl.caps.borrow().clone();

            unsafe {
                let kept = Kept::take_scoped(&gl, scope);
                assert!(gl.gets.get() <= 16, "steady direct draw should issue <= 16 glGet* queries, got {}", gl.gets.get());
                Kept::neutral_scoped(&gl, scope, Some(99));
                // Simulate our quad pass mutating program, viewport, colour clear, FBO and texture0.
                gl.bind_fb(glow::DRAW_FRAMEBUFFER, None);
                gl.use_prog(Some(42));
                gl.bind_tex_2d(Some(77));
                gl.set_viewport(0, 0, 1024, 768);
                gl.set_clear_color(0.0, 0.0, 0.0, 1.0);
                kept.put_back(&gl);
            }

            assert!(gl.pixel_stores.borrow().is_empty(), "steady direct draw must not touch pixel store");
            assert_eq!(gl.blend_ops.get(), 0, "quiet steady draw must not touch blend functions");
            assert_eq!(*gl.ints.borrow(), before_ints);
            assert_eq!(*gl.i4.borrow(), before_i4);
            assert_eq!(*gl.f4.borrow(), before_f4);
            assert_eq!(*gl.caps.borrow(), before_caps);
        }

        #[test]
        fn full_and_hud_scopes_save_and_restore_extra_blend_scissor_and_unpack_state() {
            let gl = MockStateGl::core_state();
            let hud_scope = KeptScope::draw(true, true, false, true);
            assert!(hud_scope.blend && hud_scope.unpack && hud_scope.scissor_box && !hud_scope.pack);
            let before_ints = gl.ints.borrow().clone();
            let before_i4 = gl.i4.borrow().clone();
            let before_f4 = gl.f4.borrow().clone();
            let before_caps = gl.caps.borrow().clone();

            unsafe {
                let kept = Kept::take_scoped(&gl, hud_scope);
                Kept::neutral_scoped(&gl, hud_scope, Some(88));
                gl.set_scissor(0, 0, 1024, 768);
                gl.set_blend_func_sep(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.set_pixel_store(glow::UNPACK_ALIGNMENT, 4);
                kept.put_back(&gl);
            }
            assert_eq!(*gl.ints.borrow(), before_ints);
            assert_eq!(*gl.i4.borrow(), before_i4);
            assert_eq!(*gl.f4.borrow(), before_f4);
            assert_eq!(*gl.caps.borrow(), before_caps);
        }

        #[test]
        fn zero_blit_ping_pong_rotates_attachments_invalidates_depth_stencil_and_defers_clear() {
            let gl = MockStateGl::core_state();
            let mut write_idx = 0usize;
            let colors = [101u32, 202u32];

            // Frame 1: core wrote to 101; zero-blit presents 101, invalidates depth+stencil, attaches 202.
            let p1 = unsafe { rotate_ping_pong_fbo(&gl, 7, colors, &mut write_idx, true, true) };
            assert_eq!((p1, write_idx), (101, 1));
            // Frame 2: core wrote to 202; zero-blit presents 202, attaches 101.
            let p2 = unsafe { rotate_ping_pong_fbo(&gl, 7, colors, &mut write_idx, true, true) };
            assert_eq!((p2, write_idx), (202, 0));
            // Frame 3: depth-only core invalidates only DEPTH_ATTACHMENT.
            let p3 = unsafe { rotate_ping_pong_fbo(&gl, 7, colors, &mut write_idx, true, false) };
            assert_eq!((p3, write_idx), (101, 1));

            let ev = gl.events.borrow().clone();
            assert_eq!(
                ev,
                vec![
                    Event::BindFb(glow::DRAW_FRAMEBUFFER, Some(7)),
                    Event::InvalidateFb(glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
                    Event::AttachDrawTex(7, 202),
                    Event::BindFb(glow::DRAW_FRAMEBUFFER, Some(7)),
                    Event::InvalidateFb(glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT, glow::STENCIL_ATTACHMENT]),
                    Event::AttachDrawTex(7, 101),
                    Event::BindFb(glow::DRAW_FRAMEBUFFER, Some(7)),
                    Event::InvalidateFb(glow::DRAW_FRAMEBUFFER, vec![glow::DEPTH_ATTACHMENT]),
                    Event::AttachDrawTex(7, 202),
                ]
            );
            assert_eq!(gl.ints.borrow()[&glow::READ_FRAMEBUFFER_BINDING], 8, "the core's read framebuffer stays bound");
            assert!(!ev.contains(&Event::ClearColorBit), "colour clear is deferred to before_run, never run mid-present");

            // Deferred before_run clear uses only 4 GL queries and restores every mutated core state.
            let before_ints = gl.ints.borrow().clone();
            let before_i4 = gl.i4.borrow().clone();
            let before_f4 = gl.f4.borrow().clone();
            let before_caps = gl.caps.borrow().clone();
            gl.gets.set(0);
            gl.events.borrow_mut().clear();
            unsafe { clear_fbo_minimal(&gl, 7) };
            assert_eq!(gl.gets.get(), 4, "deferred clear saves only 4 states");
            assert!(gl.events.borrow().contains(&Event::ClearColorBit));
            assert_eq!(*gl.ints.borrow(), before_ints);
            assert_eq!(*gl.i4.borrow(), before_i4);
            assert_eq!(*gl.f4.borrow(), before_f4);
            assert_eq!(*gl.caps.borrow(), before_caps);
        }

        #[test]
        fn read_back_neutralizes_pack_row_length_pbo_and_restores_core_state() {
            let gl = MockStateGl::core_state();
            let before_ints = gl.ints.borrow().clone();
            let mut saw_read = false;

            unsafe {
                with_pack_read_state(&gl, 42, true, || {
                    saw_read = true;
                    let ints = gl.ints.borrow();
                    assert_eq!(ints.get(&glow::READ_FRAMEBUFFER_BINDING), Some(&42), "reads from our FBO");
                    assert_eq!(ints.get(&glow::DRAW_FRAMEBUFFER_BINDING), Some(&7), "leaves core DRAW_FRAMEBUFFER untouched");
                    assert_eq!(ints.get(&glow::PIXEL_PACK_BUFFER_BINDING), Some(&0), "unbinds core PIXEL_PACK_BUFFER");
                    assert_eq!(ints.get(&glow::PACK_ALIGNMENT), Some(&4), "sets tight 4-byte alignment");
                    assert_eq!(ints.get(&glow::PACK_ROW_LENGTH), Some(&0), "resets PACK_ROW_LENGTH to prevent heap overwrite");
                    assert_eq!(ints.get(&glow::PACK_SKIP_ROWS), Some(&0), "resets PACK_SKIP_ROWS to prevent heap overwrite");
                    assert_eq!(ints.get(&glow::PACK_SKIP_PIXELS), Some(&0), "resets PACK_SKIP_PIXELS to prevent heap overwrite");
                });
            }

            assert!(saw_read);
            assert_eq!(*gl.ints.borrow(), before_ints, "all core pack and framebuffer bindings must be restored after read_back");
        }

        /// A core that called glReadBuffer(GL_NONE) on the FBO it renders into (ours): the read-back still reads
        /// COLOR_ATTACHMENT0 and leaves the core's choice as it was. Red before: the read buffer was never looked at and
        /// glReadPixels failed with GL_INVALID_OPERATION.
        #[test]
        fn read_back_reads_colour_attachment_zero_whatever_the_core_set_and_puts_it_back() {
            let gl = MockStateGl::core_state();
            gl.ints.borrow_mut().insert(glow::READ_BUFFER, glow::NONE as i32);
            let before_ints = gl.ints.borrow().clone();
            let mut saw = None;
            unsafe {
                with_pack_read_state(&gl, 42, true, || {
                    saw = gl.ints.borrow().get(&glow::READ_BUFFER).copied();
                });
            }
            assert_eq!(saw, Some(glow::COLOR_ATTACHMENT0 as i32), "the read-back reads the colour attachment");
            assert_eq!(*gl.ints.borrow(), before_ints, "the core's read buffer is put back");
        }

        #[test]
        fn non_direct_draw_scope_neutralizes_unpack_buffer_and_restores_it() {
            use super::super::UNPACK_DEFAULTS;
            use super::super::UNPACK_PIXEL;

            let steady = KeptScope::draw(true, false, false, false);
            assert!(!steady.unpack, "steady direct draw keeps unpack state untouched");

            let gl = MockStateGl::core_state();
            let scope = KeptScope::draw(false, false, false, false);
            assert!(scope.unpack, "materializing copy needs unpack state neutralized");
            let before_ints = gl.ints.borrow().clone();

            unsafe {
                let kept = Kept::take_scoped(&gl, scope);
                Kept::neutral_scoped(&gl, scope, None);
                assert_eq!(gl.ints.borrow().get(&glow::PIXEL_UNPACK_BUFFER_BINDING), Some(&0));
                for (param, default) in UNPACK_PIXEL.iter().zip(UNPACK_DEFAULTS) {
                    assert_eq!(gl.ints.borrow().get(param), Some(&default), "param {param:#x}");
                }
                kept.put_back(&gl);
            }
            assert_eq!(*gl.ints.borrow(), before_ints, "core unpack buffer and pixel store restored");
        }

        #[test]
        fn real_gles_materialize_succeeds_with_bound_unpack_buffer_under_non_direct_scope() {
            use glow::HasContext;

            let (gl, _headless) = crate::headless_gl::context().expect("headless GLES 3 context required");
            let mut renderer = crate::video::Renderer::new(gl).expect("renderer compiles");
            let (w, h) = (32u32, 24u32);
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    // Bottom-left origin: row 0 is bottom (blue), top row is red.
                    let (r, g, b) = if y >= h / 2 { (255, 0, 0) } else { (0, 0, 255) };
                    rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
            let src = unsafe {
                let gl = renderer.gl();
                let tex = gl.create_texture().expect("src texture");
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                tex
            };
            let pbo = unsafe {
                let gl = renderer.gl();
                let buf = gl.create_buffer().expect("unpack buffer");
                gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(buf));
                // Tiny buffer so glTexImage2D(..., None) would fail or misbehave if still bound.
                gl.buffer_data_size(glow::PIXEL_UNPACK_BUFFER, 4, glow::STATIC_DRAW);
                buf
            };
            let scope = KeptScope::draw(false, false, false, false);
            assert!(scope.unpack, "non-direct draw must neutralize PIXEL_UNPACK_BUFFER");
            renderer.bind_hw_texture(src, w, h, (w, h), true);
            unsafe {
                while renderer.gl().get_error() != glow::NO_ERROR {}
                let kept = Kept::take_scoped(renderer.gl(), scope);
                Kept::neutral_scoped(renderer.gl(), scope, None);
                renderer.materialize_hw_texture();
                let err = renderer.gl().get_error();
                assert_eq!(err, glow::NO_ERROR, "materialize_hw_texture hit GL error {err:#x}");
                kept.put_back(renderer.gl());
                let gl = renderer.gl();
                assert_eq!(gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING), pbo.0.get() as i32);
                gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
                gl.delete_buffer(pbo);
                gl.delete_texture(src);
            }
            let frame = renderer.read_frame().expect("materialized frame");
            let px = |x: u32, y: u32| {
                let i = ((y * w + x) * 4) as usize;
                [frame.data[i + 2], frame.data[i + 1], frame.data[i]]
            };
            assert_eq!(px(16, 4), [255, 0, 0], "top half must be red");
            assert_eq!(px(16, 20), [0, 0, 255], "bottom half must be blue");
        }
    }

    /// `show` as the game runs it, on a real GLES 3 driver: one pbuffer stands for the screen's window, the small one beside it is the
    /// surface the core runs on, as on the device.
    mod show_on_a_driver {
        use super::super::*;

        const SCREEN: (u32, u32) = (320, 240);
        /// The core's framebuffer, and the frame in its corner.
        const MAX: (u32, u32) = (256, 128);
        const FRAME: (u32, u32) = (160, 120);
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        const YELLOW: [u8; 4] = [255, 255, 0, 255];
        /// What is where no frame may be drawn.
        const UNTOUCHED: [u8; 4] = [255, 0, 255, 255];
        /// The screen before each `show`.
        const STALE: [u8; 4] = [0, 255, 255, 255];

        /// `Egl` ends the display it opened, which every `Egl` of the process shares.
        static DISPLAY: std::sync::Mutex<()> = std::sync::Mutex::new(());

        /// A core that has the screen, its picture drawn with these settings.
        fn core_on_the_screen(values: &[(&str, &str)]) -> BrickGles {
            // Mesa's default display wants a desktop; this platform has pbuffers without one.
            std::env::set_var("EGL_PLATFORM", "surfaceless");
            let mut egl = Egl::open("pbuffer", (SCREEN.0 as i32, SCREEN.1 as i32), &mut |_| {}).expect("a GLES context on a pbuffer is required");
            assert!(egl.es3, "GLES 3 is required");
            egl.add_pbuffer().expect("the core's own surface");
            let layer = crate::brick_picture::Layer::new(egl.another_gl()).expect("the picture's renderer");
            let overlay = crate::overlay::Overlay::new(layer.gl()).expect("the overlay");
            // Claimed without a bridge: nothing to tell it at the end.
            let owner = Owner { claimed: true, ..Owner::default() };
            let direct = Direct { screen: (SCREEN.0 as i32, SCREEN.1 as i32), owner, held: false, vao: None, layer, overlay: Some(overlay), last: None, kept: Vec::new(), kept_next: 0, copy_fbos: None, fresh: false, shown: 0, draw: Duration::ZERO, swap: Duration::ZERO, worst: Duration::ZERO };
            let mut hw = BrickGles::with_context(egl, Some(direct), hw_render::test_request(), MAX, crate::resume_gate::FirstContext::new(&crate::resume_gate::LIFE, None)).expect("the core's framebuffer");
            let values = values.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            hw.set_picture(&crate::brick_picture::Request { system: "n64".into(), aspect: 4.0 / 3.0, turns: 0, frames_dirs: Vec::new(), values });
            hw
        }

        /// A framebuffer with a texture of the core's own, all `UNTOUCHED`.
        unsafe fn framebuffer_of_the_core(gl: &glow::Context) -> glow::Framebuffer {
            let (fbo, tex) = (gl.create_framebuffer().unwrap(), gl.create_texture().unwrap());
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, MAX.0 as i32, MAX.1 as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            fill(gl, Some(fbo), UNTOUCHED);
            fbo
        }

        unsafe fn fill(gl: &glow::Context, fbo: Option<glow::Framebuffer>, colour: [u8; 4]) {
            let [r, g, b, a] = colour.map(|c| f32::from(c) / 255.0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.clear_color(r, g, b, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }

        /// RGBA, the bottom row first.
        unsafe fn pixels(gl: &glow::Context, fbo: Option<glow::Framebuffer>, (w, h): (u32, u32)) -> Vec<[u8; 4]> {
            let mut data = vec![0u8; (w * h * 4) as usize];
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut data));
            data.as_chunks::<4>().0.to_vec()
        }

        /// The core's finished frame in the texture it draws into, bottom up: red and green above, blue and yellow below.
        unsafe fn core_draws_a_frame(hw: &mut BrickGles) {
            let gl = &hw.egl.gl;
            let (w, h) = (FRAME.0 as i32 / 2, FRAME.1 as i32 / 2);
            gl.enable(glow::SCISSOR_TEST);
            for (x, y, colour) in [(0, h, RED), (w, h, GREEN), (0, 0, BLUE), (w, 0, YELLOW)] {
                gl.scissor(x, y, w, h);
                fill(gl, Some(hw.fbo), colour);
            }
            gl.disable(glow::SCISSOR_TEST);
            let d = hw.direct.as_mut().unwrap();
            d.last = Some(FRAME);
            d.fresh = true;
        }

        /// What one `show` left behind.
        struct Shown {
            label: String,
            screen: Vec<[u8; 4]>,
            /// The texture the core draws its next frame into.
            next_frame: Vec<[u8; 4]>,
            /// The core's own framebuffers: what is in them, and (as bound before, as bound after) for drawing and for reading.
            core_pictures: [Vec<[u8; 4]>; 2],
            draw: (i32, i32),
            read: (i32, i32),
            error: u32,
        }

        /// A new frame and the same one again, each without and with a badge over it, for pictures sampled from the core's texture and
        /// ones that need a copy first.
        fn every_kind_of_show() -> Vec<Shown> {
            let _one = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = Vec::new();
            for (picture, values) in [
                ("plain", &[("scaling", "aspect"), ("sharpness", "sharp"), ("effect", "none"), ("frame", "none")][..]),
                ("crt", &[("scaling", "aspect"), ("effect", "crt"), ("frame", "none")][..]),
            ] {
                let mut hw = core_on_the_screen(values);
                assert_eq!(hw.direct.as_ref().unwrap().layer.can_sample_direct(), picture == "plain", "{picture}");
                // SAFETY: the context of `hw` is current until it is dropped.
                unsafe {
                    let own = [framebuffer_of_the_core(&hw.egl.gl), framebuffer_of_the_core(&hw.egl.gl)];
                    for badge in ["", "2x"] {
                        for fresh in [true, false] {
                            let next = match fresh {
                                true => {
                                    core_draws_a_frame(&mut hw);
                                    hw.colors[hw.write_idx ^ 1]
                                }
                                false => hw.colors[hw.write_idx],
                            };
                            let gl = &hw.egl.gl;
                            // The next frame's texture seen through a framebuffer of the test's.
                            let probe = gl.create_framebuffer().unwrap();
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(probe));
                            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(next), 0);
                            fill(gl, Some(probe), UNTOUCHED);
                            hw.egl.on_window(true).unwrap();
                            fill(gl, None, STALE);
                            hw.egl.on_window(false).unwrap();
                            // A core may leave any framebuffer bound; after a run without a new picture it is often the one it draws into.
                            let (draw, read) = (if fresh { own[0] } else { hw.fbo }, own[1]);
                            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
                            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
                            while gl.get_error() != glow::NO_ERROR {}

                            let mut hud = crate::overlay::Hud::default();
                            hud.badge = badge.into();
                            hw.show(&mut hud);

                            let gl = &hw.egl.gl;
                            let error = gl.get_error();
                            let bound = |of: u32| gl.get_parameter_i32(of);
                            let (draw, read) = ((draw.0.get() as i32, bound(glow::DRAW_FRAMEBUFFER_BINDING)), (read.0.get() as i32, bound(glow::READ_FRAMEBUFFER_BINDING)));
                            let next_frame = pixels(gl, Some(probe), MAX);
                            let core_pictures = own.map(|fbo| pixels(gl, Some(fbo), MAX));
                            hw.egl.on_window(true).unwrap();
                            let screen = pixels(gl, None, SCREEN);
                            hw.egl.on_window(false).unwrap();
                            gl.delete_framebuffer(probe);
                            let label = format!("{picture}, {}, {}", if fresh { "new frame" } else { "same frame again" }, if badge.is_empty() { "nothing over it" } else { "a badge over it" });
                            all.push(Shown { label, screen, next_frame, core_pictures, draw, read, error });
                        }
                    }
                }
            }
            all
        }

        #[test]
        fn every_frame_and_its_overlay_land_on_the_screen_and_not_in_the_cores_pictures() {
            let all = every_kind_of_show();
            for s in &all {
                let label = &s.label;
                // The mean of a patch in the middle of a quarter: the CRT darkens between its lines.
                let quarter = |cx: u32, cy: u32| {
                    let mut sum = [0u32; 3];
                    for (x, y) in (cy - 8..cy + 8).flat_map(|y| (cx - 8..cx + 8).map(move |x| (x, y))) {
                        let px = s.screen[(y * SCREEN.0 + x) as usize];
                        (0..3).for_each(|c| sum[c] += u32::from(px[c]));
                    }
                    sum.map(|v| v / 256)
                };
                for (name, x, y, want) in [("top left", 80, 180, RED), ("top right", 240, 180, GREEN), ("bottom left", 80, 60, BLUE), ("bottom right", 240, 60, YELLOW)] {
                    let got = quarter(x, y);
                    let right = (0..3).all(|c| if want[c] == 255 { got[c] > 90 } else { got[c] < 60 });
                    assert!(right, "{label}: {name} of the screen is {got:?}, the frame has {want:?} there");
                }
                assert!(s.next_frame.iter().all(|px| *px == UNTOUCHED), "{label}: drawn into the texture of the core's next frame");
                assert!(s.core_pictures.iter().flatten().all(|px| *px == UNTOUCHED), "{label}: drawn into a framebuffer of the core's own");
                assert_eq!(s.error, glow::NO_ERROR, "{label}: GL error {:#x}", s.error);
            }
            for quiet_and_badge in all.chunks(4) {
                for (quiet, badge) in [(0, 2), (1, 3)] {
                    let (quiet, badge) = (&quiet_and_badge[quiet], &quiet_and_badge[badge]);
                    let changed = quiet.screen.iter().zip(&badge.screen).filter(|(a, b)| a != b).count();
                    assert!(changed > 40, "{}: the badge is not on the screen ({changed} pixels differ)", badge.label);
                }
            }
        }

        #[test]
        fn the_cores_draw_and_read_framebuffers_are_bound_again_after_every_frame() {
            for s in every_kind_of_show() {
                assert_ne!(s.draw.0, s.read.0, "{}: two different framebuffers to tell apart", s.label);
                assert_eq!(s.read.1, s.read.0, "{}: the core's read framebuffer", s.label);
                assert_eq!(s.draw.1, s.draw.0, "{}: the core's draw framebuffer", s.label);
            }
        }
    }
}
