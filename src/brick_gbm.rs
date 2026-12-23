//! DRM/KMS scan-out through GBM, for the TrimUI Smart Pro S (TG5050: Allwinner A523, Mali-G57; docs/TRIMUI-SMART-PRO.md, "The GPU
//! on the Smart Pro S"). Its vendor library `libmali` exports EGL, GLES and GBM in one file, and `libdrm.so.2` drives the display.
//! Both are opened by name at run time (`libloading`): nothing here is linked at build time, and a board without them only loses
//! this way to the screen.
//!
//! `Kms` owns the display: the route (connector, CRTC, mode) is asked of the kernel exactly once, in `Kms::open`. The panel driver of
//! this firmware leaks a kernel mode structure on every connector query, so the frame loop never asks again. Each frame is
//! `eglSwapBuffers`, then `Kms::present`: lock the GBM front buffer, find or make its DRM framebuffer (made once per buffer and kept
//! with it, removed when GBM frees the buffer), set the CRTC on the first frame or page-flip and wait for the flip, then release the
//! buffer shown before. `Offscreen` is a GBM device on the render node, for an EGL context with no window (a 3D core's read-back).
//!
//! The decisions are plain functions and a small state machine (`discover`, `check_mode`, `pick_config`, `Flips`) so they are tested
//! on a computer without a GPU. Only behind the `brick` feature.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::time::{Duration, Instant};

use libloading::Library;

pub const GBM_FORMAT_XRGB8888: u32 = 0x3432_5258;
pub const GBM_FORMAT_ARGB8888: u32 = 0x3432_5241;
/// The scan-out formats in the order they are tried: without alpha first (the display ignores it), with alpha second.
pub const SCANOUT_FORMATS: [u32; 2] = [GBM_FORMAT_XRGB8888, GBM_FORMAT_ARGB8888];
const GBM_BO_USE_SCANOUT: u32 = 1;
const GBM_BO_USE_RENDERING: u32 = 1 << 2;
pub const DRM_MODE_CONNECTOR_DSI: u32 = 16;
pub const DRM_MODE_TYPE_PREFERRED: u32 = 1 << 3;
const DRM_MODE_PAGE_FLIP_EVENT: u32 = 1;
const DRM_MODE_CONNECTED: c_int = 1;
/// How long a page flip may take before abandoning scan-out (a flip is one refresh, about 16 ms).
const FLIP_TIMEOUT: Duration = Duration::from_millis(500);

/// `XR24` for `GBM_FORMAT_XRGB8888`: a fourcc as its four letters.
pub fn fourcc_name(format: u32) -> String {
    format.to_le_bytes().iter().map(|b| if b.is_ascii_graphic() { *b as char } else { '?' }).collect()
}

/// libdrm's `drmModeModeInfo`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModeInfo {
    pub clock: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub kind: u32,
    pub name: [c_char; 32],
}

impl ModeInfo {
    /// A mode of this size, for tests and logs.
    pub fn sized(w: u16, h: u16, kind: u32) -> ModeInfo {
        ModeInfo { clock: 0, hdisplay: w, hsync_start: 0, hsync_end: 0, htotal: 0, hskew: 0, vdisplay: h, vsync_start: 0, vsync_end: 0, vtotal: 0, vscan: 0, vrefresh: 60, flags: 0, kind, name: [0; 32] }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.hdisplay as i32, self.vdisplay as i32)
    }

    /// The refresh rate in Hz from the timings (the panel's 62.95 Hz is not the rounded `vrefresh`).
    pub fn hz(&self) -> f64 {
        let total = self.htotal as f64 * self.vtotal as f64;
        if self.clock > 0 && total > 0.0 { self.clock as f64 * 1000.0 / total } else { self.vrefresh as f64 }
    }
}

impl std::fmt::Debug for ModeInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}@{:.2}", self.hdisplay, self.vdisplay, self.hz())
    }
}

#[repr(C)]
struct DrmRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
    count_connectors: c_int,
    connectors: *mut u32,
    count_encoders: c_int,
    encoders: *mut u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
struct DrmConnector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: c_int,
    mm_width: u32,
    mm_height: u32,
    subpixel: c_int,
    count_modes: c_int,
    modes: *mut ModeInfo,
    count_props: c_int,
    props: *mut u32,
    prop_values: *mut u64,
    count_encoders: c_int,
    encoders: *mut u32,
}

#[repr(C)]
struct DrmEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
struct DrmCrtc {
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mode_valid: c_int,
    mode: ModeInfo,
    gamma_size: c_int,
}

type FlipHandler = unsafe extern "C" fn(c_int, c_uint, c_uint, c_uint, *mut c_void);

/// libdrm's `drmEventContext` at version 2: the vblank and page-flip handlers (later fields are read only at higher versions).
#[repr(C)]
struct DrmEventContext {
    version: c_int,
    vblank_handler: Option<FlipHandler>,
    page_flip_handler: Option<FlipHandler>,
}

/// `slice::from_raw_parts` for a C array that may be null or empty.
///
/// # Safety
/// A non-null `ptr` points at `count` values.
unsafe fn c_array<'a, T>(ptr: *const T, count: c_int) -> &'a [T] {
    if ptr.is_null() || count <= 0 { &[] } else { std::slice::from_raw_parts(ptr, count as usize) }
}

/// The first library of `names` that loads, with its name; else every name's reason.
pub fn open_first(names: &[String]) -> Result<(Library, String), String> {
    let mut why = Vec::new();
    for n in names {
        // SAFETY: loading a system graphics library; its initialisers are what every program on the board runs.
        match unsafe { Library::new(n) } {
            Ok(l) => return Ok((l, n.clone())),
            Err(e) => why.push(format!("{n}: {e}")),
        }
    }
    Err(why.join("; "))
}

/// A library by its usual name, then the vendor's all-in-one `libmali`; `var` (a test, or a board with another name) first.
pub fn with_mali(var: &str, usual: &str) -> Vec<String> {
    let mut names: Vec<String> = std::env::var(var).ok().filter(|v| !v.is_empty()).into_iter().collect();
    for n in [usual, "libmali.so.0", "libmali.so"] {
        if !names.iter().any(|m| m == n) {
            names.push(n.into());
        }
    }
    names
}

fn errno_of(ret: c_int) -> i32 {
    // libdrm's mode calls return -errno; older ones -1 with errno set.
    if ret < -1 { -ret } else { std::io::Error::last_os_error().raw_os_error().unwrap_or(-ret) }
}

// ---- What the kernel is asked once ----

/// One connector as the probe saw it.
#[derive(Clone, Debug)]
pub struct Connector {
    pub id: u32,
    pub kind: u32,
    pub connected: bool,
    pub encoder: u32,
    pub encoders: Vec<u32>,
    pub modes: Vec<ModeInfo>,
}

/// The kernel's display objects, asked during `Kms::open` only.
pub trait Probe {
    /// The connector ids and the CRTC ids (in the kernel's order: `possible_crtcs` bits index it).
    fn resources(&mut self) -> Result<(Vec<u32>, Vec<u32>), String>;
    fn current(&mut self, id: u32) -> Option<Connector>;
    fn connector(&mut self, id: u32) -> Option<Connector>;
    /// An encoder's current CRTC (0: none) and its `possible_crtcs` mask.
    fn encoder(&mut self, id: u32) -> Option<(u32, u32)>;
}

/// Where the picture goes: the connector, its CRTC and the mode.
#[derive(Clone, Copy, Debug)]
pub struct Route {
    pub connector: u32,
    pub crtc: u32,
    pub mode: ModeInfo,
}

/// The route: the first connected DSI connector (the handheld's panel), else any connected one with a mode; its preferred mode,
/// else its first; the CRTC its encoder drives now, else the first its encoders can drive. Each connector is asked once.
pub fn discover(p: &mut dyn Probe) -> Result<Route, String> {
    let (connectors, crtcs) = p.resources()?;
    // Reading cached connector state does not ask the panel to enumerate modes. Force a probe only
    // for the panel (or one fallback output), even on kernels listing several connectors.
    let mut found: Vec<_> = if connectors.len() > 1 {
        connectors.iter().filter_map(|id| p.current(*id)).collect()
    } else {
        Vec::new()
    };
    let id = found.iter().find(|c| c.kind == DRM_MODE_CONNECTOR_DSI && c.connected)
        .or_else(|| found.iter().find(|c| c.kind == DRM_MODE_CONNECTOR_DSI))
        .or_else(|| found.iter().find(|c| c.connected))
        .map(|c| c.id).or_else(|| connectors.first().copied()).ok_or("no connector")?;
    found.retain(|c| c.id != id);
    if let Some(c) = p.connector(id) {
        found.insert(0, c);
    }
    let pick = found.iter().find(|c| c.connected && !c.modes.is_empty())
        .ok_or_else(|| format!("no connected connector with a mode among {}", found.len()))?;
    let mode = *pick.modes.iter().find(|m| m.kind & DRM_MODE_TYPE_PREFERRED != 0).unwrap_or(&pick.modes[0]);
    let crtc = pick_crtc(p, pick, &crtcs).ok_or_else(|| format!("no CRTC for connector {}", pick.id))?;
    Ok(Route { connector: pick.id, crtc, mode })
}

fn pick_crtc(p: &mut dyn Probe, c: &Connector, crtcs: &[u32]) -> Option<u32> {
    if c.encoder != 0 {
        if let Some((crtc, _)) = p.encoder(c.encoder).filter(|(crtc, _)| *crtc != 0) {
            return Some(crtc);
        }
    }
    for e in &c.encoders {
        let Some((_, possible)) = p.encoder(*e) else { continue };
        if let Some(crtc) = crtcs.iter().enumerate().find(|(i, _)| *i < 32 && possible & (1 << i) != 0).map(|(_, c)| *c) {
            return Some(crtc);
        }
    }
    None
}

/// The panel's mode against the screen the caller draws for. Equal: fine. The same size turned (720x1280 for 1280x720): the panel
/// is not turned to landscape (the firmware's `card0-DSI-1/rotate`), an error, so the caller falls back instead of scanning out a
/// picture the wrong way round. Another size: a note, and the surface takes the mode's size.
pub fn check_mode(mode: (i32, i32), screen: (i32, i32)) -> Result<Option<String>, String> {
    if mode == screen {
        return Ok(None);
    }
    if mode == (screen.1, screen.0) {
        return Err(format!("the panel's mode is {}x{}, portrait for a {}x{} screen: the panel is not turned", mode.0, mode.1, screen.0, screen.1));
    }
    Ok(Some(format!("the panel's mode is {}x{}, the screen {}x{}: the surface takes the mode's size", mode.0, mode.1, screen.0, screen.1)))
}

/// The EGL config for a GBM surface of `format`: the one whose `EGL_NATIVE_VISUAL_ID` is that format (an RGB565 or ABGR config
/// would make a surface the display shows wrong). When no config names a visual at all (a driver without the attribute), the
/// first; when some do and none is this format, none: the next format is tried.
pub fn pick_config(visuals: &[Option<u32>], format: u32) -> Option<usize> {
    if let Some(i) = visuals.iter().position(|v| *v == Some(format)) {
        return Some(i);
    }
    (!visuals.is_empty() && visuals.iter().all(|v| v.is_none_or(|v| v == 0))).then_some(0)
}

// ---- Page flips ----

/// What `Flips` needs from GBM and DRM for one frame; the real one is `Kms`, a test's records the calls.
pub trait Scanout {
    type Bo: Copy + PartialEq + std::fmt::Debug;
    /// `gbm_surface_lock_front_buffer`: the buffer EGL just finished.
    fn lock_front(&mut self) -> Option<Self::Bo>;
    /// The DRM framebuffer kept with `bo`: made on its first frame (`drmModeAddFB2`), the same id on every later one.
    fn framebuffer(&mut self, bo: Self::Bo) -> Result<u32, String>;
    /// `drmModeSetCrtc` with the cached route; the errno on failure.
    fn set_crtc(&mut self, fb: u32) -> Result<(), i32>;
    /// `drmModePageFlip` and the wait for its event; the errno on failure.
    fn page_flip(&mut self, fb: u32) -> Result<(), i32>;
    /// `gbm_surface_release_buffer`.
    fn release(&mut self, bo: Self::Bo);
}

/// The scan-out state: the buffer on the screen, whether the next frame sets the mode, and whether another program has the display.
#[derive(Debug)]
pub struct Flips<B> {
    pub shown: Option<B>,
    pending: Option<B>,
    pub needs_modeset: bool,
    pub released: bool,
}

impl<B: Copy + PartialEq + std::fmt::Debug> Default for Flips<B> {
    fn default() -> Self {
        Flips { shown: None, pending: None, needs_modeset: true, released: false }
    }
}

const EBUSY: i32 = 16;
const EINVAL: i32 = 22;

impl<B: Copy + PartialEq + std::fmt::Debug> Flips<B> {
    /// After `eglSwapBuffers`: the new buffer on the screen, the one before released. The first frame (and the first after
    /// `reclaim`) sets the mode; later ones flip, and a flip the kernel refuses as busy or invalid (after a resume, or after another
    /// program had the display) sets the mode once instead. While another program has the display the buffer goes straight back.
    pub fn present<S: Scanout<Bo = B>>(&mut self, s: &mut S) -> Result<(), String> {
        if self.pending.is_some() {
            return Err(std::io::Error::from_raw_os_error(libc::ETIMEDOUT).to_string());
        }
        let next = s.lock_front().ok_or("gbm_surface_lock_front_buffer: no buffer")?;
        let fb = match s.framebuffer(next) {
            Ok(fb) => fb,
            Err(e) => {
                s.release(next);
                return Err(e);
            }
        };
        if self.released {
            s.release(next);
            return Ok(());
        }
        let shown = if self.needs_modeset {
            s.set_crtc(fb).map_err(|e| format!("drmModeSetCrtc: errno {e}"))
        } else {
            match s.page_flip(fb) {
                Ok(()) => Ok(()),
                // Once submitted, either buffer may be scanned out until the event arrives. Stop
                // presenting and retain both until restore instead of recycling a live buffer.
                Err(libc::ETIMEDOUT) => {
                    self.pending = Some(next);
                    return Err(std::io::Error::from_raw_os_error(libc::ETIMEDOUT).to_string());
                }
                Err(e) if e == EBUSY || e == EINVAL => s.set_crtc(fb).map_err(|e2| format!("drmModePageFlip: errno {e}, then drmModeSetCrtc: errno {e2}")),
                Err(e) => Err(format!("drmModePageFlip: errno {e}")),
            }
        };
        if let Err(e) = shown {
            s.release(next);
            return Err(e);
        }
        self.needs_modeset = false;
        if let Some(before) = self.shown.replace(next) {
            if before != next {
                s.release(before);
            }
        }
        Ok(())
    }

    /// Another program takes the display (`pocket_port begin`): frames go on without reaching it.
    pub fn release_display(&mut self) {
        self.released = true;
    }

    /// The display is ours again (`pocket_port end`): the next frame sets the mode.
    pub fn reclaim_display(&mut self) {
        self.released = false;
        self.needs_modeset = true;
    }
}

// ---- The libraries ----

/// One symbol of a library as the function type the caller says, or the symbol's name as the error.
macro_rules! sym {
    ($lib:expr, $name:literal, $ty:ty) => {{
        // SAFETY: the type is the library's own C signature for this name.
        *unsafe { $lib.get::<$ty>(concat!($name, "\0").as_bytes()) }.map_err(|e| format!("{}: {e}", $name))?
    }};
}

struct Drm {
    get_resources: unsafe extern "C" fn(c_int) -> *mut DrmRes,
    free_resources: unsafe extern "C" fn(*mut DrmRes),
    current: Option<unsafe extern "C" fn(c_int, u32) -> *mut DrmConnector>,
    get_connector: unsafe extern "C" fn(c_int, u32) -> *mut DrmConnector,
    free_connector: unsafe extern "C" fn(*mut DrmConnector),
    get_encoder: unsafe extern "C" fn(c_int, u32) -> *mut DrmEncoder,
    free_encoder: unsafe extern "C" fn(*mut DrmEncoder),
    get_crtc: unsafe extern "C" fn(c_int, u32) -> *mut DrmCrtc,
    free_crtc: unsafe extern "C" fn(*mut DrmCrtc),
    set_crtc: unsafe extern "C" fn(c_int, u32, u32, u32, u32, *const u32, c_int, *const ModeInfo) -> c_int,
    add_fb: unsafe extern "C" fn(c_int, u32, u32, u8, u8, u32, u32, *mut u32) -> c_int,
    add_fb2: Option<unsafe extern "C" fn(c_int, u32, u32, u32, *const u32, *const u32, *const u32, *mut u32, u32) -> c_int>,
    rm_fb: unsafe extern "C" fn(c_int, u32) -> c_int,
    page_flip: unsafe extern "C" fn(c_int, u32, u32, u32, *mut c_void) -> c_int,
    handle_event: unsafe extern "C" fn(c_int, *mut DrmEventContext) -> c_int,
    set_master: unsafe extern "C" fn(c_int) -> c_int,
    drop_master: unsafe extern "C" fn(c_int) -> c_int,
    _lib: Library,
}

impl Drm {
    fn load() -> Result<Drm, String> {
        let (lib, _) = open_first(&[std::env::var("BRICK_DRM_LIB").unwrap_or_else(|_| "libdrm.so.2".into())])?;
        // SAFETY: libdrm's own signature for this name.
        let add_fb2 = unsafe { lib.get(b"drmModeAddFB2\0") }.ok().map(|s| *s);
        Ok(Drm {
            get_resources: sym!(lib, "drmModeGetResources", unsafe extern "C" fn(c_int) -> *mut DrmRes),
            free_resources: sym!(lib, "drmModeFreeResources", unsafe extern "C" fn(*mut DrmRes)),
            current: unsafe { lib.get(b"drmModeGetConnectorCurrent\0") }.ok().map(|s| *s),
            get_connector: sym!(lib, "drmModeGetConnector", unsafe extern "C" fn(c_int, u32) -> *mut DrmConnector),
            free_connector: sym!(lib, "drmModeFreeConnector", unsafe extern "C" fn(*mut DrmConnector)),
            get_encoder: sym!(lib, "drmModeGetEncoder", unsafe extern "C" fn(c_int, u32) -> *mut DrmEncoder),
            free_encoder: sym!(lib, "drmModeFreeEncoder", unsafe extern "C" fn(*mut DrmEncoder)),
            get_crtc: sym!(lib, "drmModeGetCrtc", unsafe extern "C" fn(c_int, u32) -> *mut DrmCrtc),
            free_crtc: sym!(lib, "drmModeFreeCrtc", unsafe extern "C" fn(*mut DrmCrtc)),
            set_crtc: sym!(lib, "drmModeSetCrtc", unsafe extern "C" fn(c_int, u32, u32, u32, u32, *const u32, c_int, *const ModeInfo) -> c_int),
            add_fb: sym!(lib, "drmModeAddFB", unsafe extern "C" fn(c_int, u32, u32, u8, u8, u32, u32, *mut u32) -> c_int),
            add_fb2,
            rm_fb: sym!(lib, "drmModeRmFB", unsafe extern "C" fn(c_int, u32) -> c_int),
            page_flip: sym!(lib, "drmModePageFlip", unsafe extern "C" fn(c_int, u32, u32, u32, *mut c_void) -> c_int),
            handle_event: sym!(lib, "drmHandleEvent", unsafe extern "C" fn(c_int, *mut DrmEventContext) -> c_int),
            set_master: sym!(lib, "drmSetMaster", unsafe extern "C" fn(c_int) -> c_int),
            drop_master: sym!(lib, "drmDropMaster", unsafe extern "C" fn(c_int) -> c_int),
            _lib: lib,
        })
    }
}

type GbmPtr = *mut c_void;

struct Gbm {
    create_device: unsafe extern "C" fn(c_int) -> GbmPtr,
    device_destroy: unsafe extern "C" fn(GbmPtr),
    is_format_supported: unsafe extern "C" fn(GbmPtr, u32, u32) -> c_int,
    surface_create: unsafe extern "C" fn(GbmPtr, u32, u32, u32, u32) -> GbmPtr,
    surface_destroy: unsafe extern "C" fn(GbmPtr),
    lock_front_buffer: unsafe extern "C" fn(GbmPtr) -> GbmPtr,
    release_buffer: unsafe extern "C" fn(GbmPtr, GbmPtr),
    bo_get_width: unsafe extern "C" fn(GbmPtr) -> u32,
    bo_get_height: unsafe extern "C" fn(GbmPtr) -> u32,
    bo_get_stride: unsafe extern "C" fn(GbmPtr) -> u32,
    bo_get_format: unsafe extern "C" fn(GbmPtr) -> u32,
    /// `union gbm_bo_handle` (8 bytes, returned in a register); `.u32` is its low half.
    bo_get_handle: unsafe extern "C" fn(GbmPtr) -> u64,
    bo_set_user_data: unsafe extern "C" fn(GbmPtr, *mut c_void, Option<unsafe extern "C" fn(GbmPtr, *mut c_void)>),
    bo_get_user_data: unsafe extern "C" fn(GbmPtr) -> *mut c_void,
    name: String,
    _lib: Library,
}

impl Gbm {
    fn load() -> Result<Gbm, String> {
        let (lib, name) = open_first(&with_mali("BRICK_GBM_LIB", "libgbm.so.1"))?;
        Ok(Gbm {
            create_device: sym!(lib, "gbm_create_device", unsafe extern "C" fn(c_int) -> GbmPtr),
            device_destroy: sym!(lib, "gbm_device_destroy", unsafe extern "C" fn(GbmPtr)),
            is_format_supported: sym!(lib, "gbm_device_is_format_supported", unsafe extern "C" fn(GbmPtr, u32, u32) -> c_int),
            surface_create: sym!(lib, "gbm_surface_create", unsafe extern "C" fn(GbmPtr, u32, u32, u32, u32) -> GbmPtr),
            surface_destroy: sym!(lib, "gbm_surface_destroy", unsafe extern "C" fn(GbmPtr)),
            lock_front_buffer: sym!(lib, "gbm_surface_lock_front_buffer", unsafe extern "C" fn(GbmPtr) -> GbmPtr),
            release_buffer: sym!(lib, "gbm_surface_release_buffer", unsafe extern "C" fn(GbmPtr, GbmPtr)),
            bo_get_width: sym!(lib, "gbm_bo_get_width", unsafe extern "C" fn(GbmPtr) -> u32),
            bo_get_height: sym!(lib, "gbm_bo_get_height", unsafe extern "C" fn(GbmPtr) -> u32),
            bo_get_stride: sym!(lib, "gbm_bo_get_stride", unsafe extern "C" fn(GbmPtr) -> u32),
            bo_get_format: sym!(lib, "gbm_bo_get_format", unsafe extern "C" fn(GbmPtr) -> u32),
            bo_get_handle: sym!(lib, "gbm_bo_get_handle", unsafe extern "C" fn(GbmPtr) -> u64),
            bo_set_user_data: sym!(lib, "gbm_bo_set_user_data", unsafe extern "C" fn(GbmPtr, *mut c_void, Option<unsafe extern "C" fn(GbmPtr, *mut c_void)>)),
            bo_get_user_data: sym!(lib, "gbm_bo_get_user_data", unsafe extern "C" fn(GbmPtr) -> *mut c_void),
            name,
            _lib: lib,
        })
    }
}

fn open_node(path: &str) -> Result<c_int, String> {
    let c = CString::new(path).map_err(|e| e.to_string())?;
    // SAFETY: a NUL-terminated path; the fd is owned by the caller from here on.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 { Err(format!("{path}: {}", std::io::Error::last_os_error())) } else { Ok(fd) }
}

/// The DRM framebuffer kept with a GBM buffer (`gbm_bo_set_user_data`), removed when GBM destroys the buffer.
struct FbData {
    fd: c_int,
    fb: u32,
    rm_fb: unsafe extern "C" fn(c_int, u32) -> c_int,
}

unsafe extern "C" fn fb_destroyed(_bo: GbmPtr, data: *mut c_void) {
    if !data.is_null() {
        let d = Box::from_raw(data.cast::<FbData>());
        (d.rm_fb)(d.fd, d.fb);
    }
}

unsafe extern "C" fn flip_done(_fd: c_int, _seq: c_uint, _sec: c_uint, _usec: c_uint, data: *mut c_void) {
    if !data.is_null() {
        *data.cast::<u64>() += 1;
    }
}

struct KernelProbe<'a> {
    drm: &'a Drm,
    fd: c_int,
}

impl KernelProbe<'_> {
    fn read_connector(&self, id: u32, get: unsafe extern "C" fn(c_int, u32) -> *mut DrmConnector) -> Option<Connector> {
        // SAFETY: both connector queries return a libdrm allocation copied before free.
        unsafe {
            let c = get(self.fd, id);
            if c.is_null() {
                return None;
            }
            let out = Connector {
                id: (*c).connector_id,
                kind: (*c).connector_type,
                connected: (*c).connection == DRM_MODE_CONNECTED,
                encoder: (*c).encoder_id,
                encoders: c_array((*c).encoders, (*c).count_encoders).to_vec(),
                modes: c_array((*c).modes, (*c).count_modes).to_vec(),
            };
            (self.drm.free_connector)(c);
            Some(out)
        }
    }

}

impl Probe for KernelProbe<'_> {
    fn resources(&mut self) -> Result<(Vec<u32>, Vec<u32>), String> {
        // SAFETY: libdrm's call on our fd; the result is copied and freed with libdrm's own free.
        unsafe {
            let r = (self.drm.get_resources)(self.fd);
            if r.is_null() {
                return Err(format!("drmModeGetResources: {}", std::io::Error::last_os_error()));
            }
            let out = (c_array((*r).connectors, (*r).count_connectors).to_vec(), c_array((*r).crtcs, (*r).count_crtcs).to_vec());
            (self.drm.free_resources)(r);
            Ok(out)
        }
    }

    fn current(&mut self, id: u32) -> Option<Connector> {
        self.read_connector(id, self.drm.current?)
    }

    fn connector(&mut self, id: u32) -> Option<Connector> {
        self.read_connector(id, self.drm.get_connector)
    }

    fn encoder(&mut self, id: u32) -> Option<(u32, u32)> {
        // SAFETY: as above.
        unsafe {
            let e = (self.drm.get_encoder)(self.fd, id);
            if e.is_null() {
                return None;
            }
            let out = ((*e).crtc_id, (*e).possible_crtcs);
            (self.drm.free_encoder)(e);
            Some(out)
        }
    }
}

/// The display through DRM/KMS: the route asked once, a GBM device and window surface on it, and the page flips.
pub struct Kms {
    fd: c_int,
    pub route: Route,
    /// The CRTC as it was before us, put back on drop (when it showed a framebuffer).
    saved: *mut DrmCrtc,
    device: GbmPtr,
    surface: GbmPtr,
    format: u32,
    flips: Flips<GbmPtr>,
    /// Page-flip events counted by `flip_done`, at a fixed address for the kernel's user data.
    flips_done: Box<u64>,
    flips_sent: u64,
    gbm: Gbm,
    drm: Drm,
}

impl Kms {
    /// The display for a `screen`-sized picture: `BRICK_DRM_CARD` or `/dev/dri/card0`, the master role, the route, a GBM device.
    /// The window surface comes with `make_surface`, once EGL has a config for one of `formats`.
    pub fn open(screen: (i32, i32), say: &mut dyn FnMut(String)) -> Result<Kms, String> {
        let drm = Drm::load()?;
        let gbm = Gbm::load()?;
        say(format!("GBM from {}", gbm.name));
        let card = std::env::var("BRICK_DRM_CARD").unwrap_or_else(|_| "/dev/dri/card0".into());
        let fd = open_node(&card)?;
        let fail = |fd: c_int, e: String| {
            // SAFETY: our own fd, closed once.
            unsafe { libc::close(fd) };
            e
        };
        // SAFETY: libdrm's call on our fd. The first opener of the card is master already; this asks again after a handover.
        if unsafe { (drm.set_master)(fd) } != 0 {
            say(format!("drmSetMaster: {} (another program may hold the display)", std::io::Error::last_os_error()));
        }
        let route = discover(&mut KernelProbe { drm: &drm, fd }).map_err(|e| fail(fd, e))?;
        let note = check_mode(route.mode.size(), screen).map_err(|e| fail(fd, e))?;
        say(format!("DRM {card}: connector {} on CRTC {}, mode {:?}", route.connector, route.crtc, route.mode));
        if let Some(n) = note {
            say(n);
        }
        // SAFETY: libdrm's calls on our fd; the saved CRTC is freed on drop.
        let saved = unsafe { (drm.get_crtc)(fd, route.crtc) };
        let device = unsafe { (gbm.create_device)(fd) };
        if device.is_null() {
            if !saved.is_null() {
                unsafe { (drm.free_crtc)(saved) };
            }
            return Err(fail(fd, "gbm_create_device failed".into()));
        }
        Ok(Kms { fd, route, saved, device, surface: std::ptr::null_mut(), format: 0, flips: Flips::default(), flips_done: Box::new(0), flips_sent: 0, gbm, drm })
    }

    /// The GBM device, EGL's native display.
    pub fn device(&self) -> *mut c_void {
        self.device
    }

    /// The scan-out formats this device takes, in `SCANOUT_FORMATS` order.
    pub fn formats(&self) -> Vec<u32> {
        // SAFETY: the device is alive.
        SCANOUT_FORMATS.into_iter().filter(|f| unsafe { (self.gbm.is_format_supported)(self.device, *f, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING) } != 0).collect()
    }

    /// The window surface at the mode's size in `format`: EGL's native window.
    pub fn make_surface(&mut self, format: u32) -> Result<*mut c_void, String> {
        let (w, h) = self.route.mode.size();
        // SAFETY: the device is alive; the surface is destroyed in `drop_surface`.
        let s = unsafe { (self.gbm.surface_create)(self.device, w as u32, h as u32, format, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING) };
        if s.is_null() {
            return Err(format!("gbm_surface_create {w}x{h} {}", fourcc_name(format)));
        }
        self.surface = s;
        self.format = format;
        Ok(s)
    }

    /// The GBM window surface (`make_surface`), EGL's native window.
    pub fn surface_handle(&self) -> *mut c_void {
        self.surface
    }

    pub fn format(&self) -> u32 {
        self.format
    }

    /// After `eglSwapBuffers`: the finished buffer on the screen (`Flips::present`).
    pub fn present(&mut self) -> Result<(), String> {
        let mut flips = std::mem::take(&mut self.flips);
        let r = flips.present(self);
        self.flips = flips;
        r
    }

    /// Another program takes the display: our master role goes, frames no longer reach the screen.
    pub fn release_display(&mut self) {
        self.flips.release_display();
        // SAFETY: libdrm's call on our fd.
        if unsafe { (self.drm.drop_master)(self.fd) } != 0 {
            eprintln!("brick-gbm: drmDropMaster: {}", std::io::Error::last_os_error());
        }
    }

    /// The display is ours again: master back, the next frame sets the mode.
    pub fn reclaim_display(&mut self) {
        // SAFETY: libdrm's call on our fd.
        if unsafe { (self.drm.set_master)(self.fd) } != 0 {
            eprintln!("brick-gbm: drmSetMaster: {}", std::io::Error::last_os_error());
        }
        self.flips.reclaim_display();
    }

    /// Puts back the CRTC as it was before us (when it showed a framebuffer: a CRTC without one stays on our last picture rather
    /// than going dark) and gives the shown buffer back. Before EGL's surface goes.
    pub fn restore(&mut self) {
        // SAFETY: the saved CRTC is libdrm's copy, alive until drop; the route is the kernel's.
        unsafe {
            if !self.saved.is_null() && (*self.saved).mode_valid != 0 && (*self.saved).buffer_id != 0 && !self.flips.released {
                let s = &*self.saved;
                (self.drm.set_crtc)(self.fd, s.crtc_id, s.buffer_id, s.x, s.y, &self.route.connector, 1, &s.mode);
            }
        }
        if let Some(bo) = self.flips.pending.take() { self.release(bo); }
        if let Some(bo) = self.flips.shown.take() {
            self.release(bo);
        }
    }

    /// The GBM window surface goes (and with its buffers their DRM framebuffers, `fb_destroyed`). After EGL's surface.
    pub fn drop_surface(&mut self) {
        if let Some(bo) = self.flips.pending.take() { self.release(bo); }
        if let Some(bo) = self.flips.shown.take() {
            self.release(bo);
        }
        if !self.surface.is_null() {
            // SAFETY: made by `make_surface`, destroyed once.
            unsafe { (self.gbm.surface_destroy)(self.surface) };
            self.surface = std::ptr::null_mut();
        }
    }
}

impl Scanout for Kms {
    type Bo = GbmPtr;

    fn lock_front(&mut self) -> Option<GbmPtr> {
        // SAFETY: the surface is alive and EGL has just swapped it.
        let bo = unsafe { (self.gbm.lock_front_buffer)(self.surface) };
        (!bo.is_null()).then_some(bo)
    }

    fn framebuffer(&mut self, bo: GbmPtr) -> Result<u32, String> {
        // SAFETY: `bo` is locked; its user data is only ever an `FbData` of ours.
        unsafe {
            let data = (self.gbm.bo_get_user_data)(bo);
            if !data.is_null() {
                return Ok((*data.cast::<FbData>()).fb);
            }
            let (w, h, stride, format) = ((self.gbm.bo_get_width)(bo), (self.gbm.bo_get_height)(bo), (self.gbm.bo_get_stride)(bo), (self.gbm.bo_get_format)(bo));
            let handle = (self.gbm.bo_get_handle)(bo) as u32;
            let mut fb = 0u32;
            let mut ret = -1;
            if let Some(add_fb2) = self.drm.add_fb2 {
                ret = add_fb2(self.fd, w, h, format, [handle, 0, 0, 0].as_ptr(), [stride, 0, 0, 0].as_ptr(), [0u32; 4].as_ptr(), &mut fb, 0);
            }
            if ret != 0 {
                let depth = if format == GBM_FORMAT_ARGB8888 { 32 } else { 24 };
                ret = (self.drm.add_fb)(self.fd, w, h, depth, 32, stride, handle, &mut fb);
            }
            if ret != 0 {
                return Err(format!("drmModeAddFB {w}x{h} {}: errno {}", fourcc_name(format), errno_of(ret)));
            }
            let data = Box::into_raw(Box::new(FbData { fd: self.fd, fb, rm_fb: self.drm.rm_fb }));
            (self.gbm.bo_set_user_data)(bo, data.cast(), Some(fb_destroyed));
            Ok(fb)
        }
    }

    fn set_crtc(&mut self, fb: u32) -> Result<(), i32> {
        let r = self.route;
        // SAFETY: the route and mode are the kernel's, `fb` one of ours.
        let ret = unsafe { (self.drm.set_crtc)(self.fd, r.crtc, fb, 0, 0, &r.connector, 1, &r.mode) };
        if ret != 0 { Err(errno_of(ret)) } else { Ok(()) }
    }

    fn page_flip(&mut self, fb: u32) -> Result<(), i32> {
        let data: *mut u64 = &mut *self.flips_done;
        // SAFETY: `flips_done` lives in a box as long as `self` (a late event still finds it).
        let ret = unsafe { (self.drm.page_flip)(self.fd, self.route.crtc, fb, DRM_MODE_PAGE_FLIP_EVENT, data.cast()) };
        if ret != 0 {
            return Err(errno_of(ret));
        }
        self.flips_sent += 1;
        let mut events = DrmEventContext { version: 2, vblank_handler: None, page_flip_handler: Some(flip_done) };
        let until = Instant::now() + FLIP_TIMEOUT;
        while *self.flips_done < self.flips_sent {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err(libc::ETIMEDOUT); }
            let mut pfd = libc::pollfd { fd: self.fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd for our fd.
            let n = unsafe { libc::poll(&mut pfd, 1, left.as_millis() as c_int) };
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if n <= 0 || pfd.revents & libc::POLLIN == 0 {
                return Err(libc::ETIMEDOUT);
            }
            // SAFETY: libdrm reads the event and calls flip_done with our user data.
            if unsafe { (self.drm.handle_event)(self.fd, &mut events) } != 0 {
                return Err(libc::ETIMEDOUT);
            }
        }
        Ok(())
    }

    fn release(&mut self, bo: GbmPtr) {
        // SAFETY: `bo` came from this surface's `lock_front_buffer` and is released once.
        unsafe { (self.gbm.release_buffer)(self.surface, bo) };
    }
}

impl Drop for Kms {
    fn drop(&mut self) {
        self.drop_surface();
        // SAFETY: made in `open`, destroyed once, the fd closed last (the framebuffers' removal above needs it).
        unsafe {
            (self.gbm.device_destroy)(self.device);
            if !self.saved.is_null() {
                (self.drm.free_crtc)(self.saved);
            }
            libc::close(self.fd);
        }
    }
}

/// A GBM device on the render node, for an EGL context without a window. The render node has no display and no master role, so it
/// never competes with the bridge for the screen; without it the card node is used and its master role given up at once.
pub struct Offscreen {
    fd: c_int,
    device: GbmPtr,
    gbm: Gbm,
}

impl Offscreen {
    pub fn open(say: &mut dyn FnMut(String)) -> Result<Offscreen, String> {
        let gbm = Gbm::load()?;
        let render = std::env::var("BRICK_DRM_RENDER").unwrap_or_else(|_| "/dev/dri/renderD128".into());
        let fd = match open_node(&render) {
            Ok(fd) => fd,
            Err(e) => {
                let card = std::env::var("BRICK_DRM_CARD").unwrap_or_else(|_| "/dev/dri/card0".into());
                say(format!("{e}; using {card} without the display"));
                let drm = Drm::load()?;
                let fd = open_node(&card)?;
                // A primary node can grant master to its first opener. An existing master
                // belongs to another fd and cannot be dropped through this one.
                if unsafe { (drm.drop_master)(fd) } != 0 {
                    let err = std::io::Error::last_os_error();
                    let is_master = unsafe { drm._lib.get::<unsafe extern "C" fn(c_int) -> c_int>(b"drmIsMaster\0") };
                    let non_master = is_master.map_or(err.raw_os_error() == Some(libc::EINVAL), |check| unsafe { check(fd) == 0 });
                    if !non_master {
                        unsafe { libc::close(fd) };
                        return Err(err.to_string());
                    }
                }
                fd
            }
        };
        // SAFETY: our fd; the device is destroyed on drop, before the fd closes.
        let device = unsafe { (gbm.create_device)(fd) };
        if device.is_null() {
            // SAFETY: our own fd, closed once.
            unsafe { libc::close(fd) };
            return Err("gbm_create_device failed".into());
        }
        say(format!("GBM render device from {}", gbm.name));
        Ok(Offscreen { fd, device, gbm })
    }

    pub fn device(&self) -> *mut c_void {
        self.device
    }
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        // SAFETY: made in `open`, destroyed once, then the fd closed.
        unsafe {
            (self.gbm.device_destroy)(self.device);
            libc::close(self.fd);
        }
    }
}

/// Whether `name` is in a space-separated EGL extension string (a null string has none).
///
/// # Safety
/// `s` is null or a NUL-terminated string.
pub unsafe fn has_extension(s: *const c_char, name: &str) -> bool {
    !s.is_null() && CStr::from_ptr(s).to_string_lossy().split_ascii_whitespace().any(|e| e == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn mode(w: u16, h: u16, preferred: bool) -> ModeInfo {
        ModeInfo::sized(w, h, if preferred { DRM_MODE_TYPE_PREFERRED } else { 0 })
    }

    #[derive(Default)]
    struct FakeKernel {
        connectors: Vec<Connector>,
        crtcs: Vec<u32>,
        encoders: HashMap<u32, (u32, u32)>,
        connector_queries: HashMap<u32, u32>,
    }

    impl Probe for FakeKernel {
        fn resources(&mut self) -> Result<(Vec<u32>, Vec<u32>), String> {
            Ok((self.connectors.iter().map(|c| c.id).collect(), self.crtcs.clone()))
        }
        fn current(&mut self, id: u32) -> Option<Connector> {
            self.connectors.iter().find(|c| c.id == id).cloned()
        }
        fn connector(&mut self, id: u32) -> Option<Connector> {
            *self.connector_queries.entry(id).or_default() += 1;
            self.connectors.iter().find(|c| c.id == id).cloned()
        }
        fn encoder(&mut self, id: u32) -> Option<(u32, u32)> {
            self.encoders.get(&id).copied()
        }
    }

    fn smart_pro_s() -> FakeKernel {
        FakeKernel {
            connectors: vec![
                Connector { id: 30, kind: 11, connected: false, encoder: 0, encoders: vec![29], modes: vec![mode(1920, 1080, true)] },
                Connector { id: 147, kind: DRM_MODE_CONNECTOR_DSI, connected: true, encoder: 0, encoders: vec![146], modes: vec![mode(1024, 600, false), mode(1280, 720, true)] },
            ],
            crtcs: vec![100, 101],
            encoders: HashMap::from([(146, (0, 0b10)), (29, (0, 0b01))]),
            ..Default::default()
        }
    }

    #[test]
    fn the_panel_route_is_the_connected_dsi_connector_its_preferred_mode_and_a_crtc_it_can_drive() {
        let mut k = smart_pro_s();
        let r = discover(&mut k).unwrap();
        assert_eq!((r.connector, r.crtc, r.mode.size()), (147, 101, (1280, 720)));
        // The connector query leaks a kernel mode structure on this firmware: each connector is asked exactly once.
        assert!(k.connector_queries.values().all(|n| *n == 1), "{:?}", k.connector_queries);
        assert_eq!(k.connector_queries, HashMap::from([(147, 1)]));
    }

    #[test]
    fn a_crtc_already_driven_wins_and_a_board_without_dsi_takes_any_connected_screen() {
        let mut k = smart_pro_s();
        k.encoders.insert(146, (100, 0b11));
        k.connectors[1].encoder = 146;
        assert_eq!(discover(&mut k).unwrap().crtc, 100);

        let mut hdmi = smart_pro_s();
        hdmi.connectors.retain(|c| c.id == 30);
        hdmi.connectors[0].connected = true;
        let r = discover(&mut hdmi).unwrap();
        assert_eq!((r.connector, r.crtc, r.mode.size()), (30, 100, (1920, 1080)));

        let mut dark = smart_pro_s();
        dark.connectors[1].connected = false;
        assert!(discover(&mut dark).is_err(), "nothing connected: no route, the bridge falls back");
    }

    #[test]
    fn a_mode_without_the_preferred_flag_takes_the_first() {
        let mut k = smart_pro_s();
        k.connectors[1].modes = vec![mode(1280, 720, false), mode(640, 480, false)];
        assert_eq!(discover(&mut k).unwrap().mode.size(), (1280, 720));
    }

    #[test]
    fn an_unturned_portrait_panel_is_refused_and_another_size_noted() {
        assert_eq!(check_mode((1280, 720), (1280, 720)), Ok(None));
        assert!(check_mode((720, 1280), (1280, 720)).is_err(), "a portrait mode would scan out a landscape picture sideways");
        assert!(check_mode((1920, 1080), (1280, 720)).unwrap().is_some());
    }

    #[test]
    fn the_config_is_the_one_whose_visual_is_the_gbm_format() {
        let rgb565 = Some(0x3631_4752);
        let abgr = Some(0x3432_4241);
        // The driver's list starts with configs of other visuals: the XR24 one is picked, not the first.
        assert_eq!(pick_config(&[rgb565, abgr, Some(GBM_FORMAT_ARGB8888), Some(GBM_FORMAT_XRGB8888)], GBM_FORMAT_XRGB8888), Some(3));
        assert_eq!(pick_config(&[rgb565, Some(GBM_FORMAT_ARGB8888)], GBM_FORMAT_ARGB8888), Some(1));
        // Visuals named, none this format: no config for it, the caller tries AR24 next.
        assert_eq!(pick_config(&[rgb565, Some(GBM_FORMAT_ARGB8888)], GBM_FORMAT_XRGB8888), None);
        // A driver that names no visual at all: its first config.
        assert_eq!(pick_config(&[None, Some(0)], GBM_FORMAT_XRGB8888), Some(0));
        assert_eq!(pick_config(&[], GBM_FORMAT_XRGB8888), None);
        assert_eq!((fourcc_name(GBM_FORMAT_XRGB8888).as_str(), fourcc_name(GBM_FORMAT_ARGB8888).as_str()), ("XR24", "AR24"));
    }

    #[test]
    fn libraries_fall_back_to_the_vendors_all_in_one_mali() {
        std::env::remove_var("BRICK_TEST_NO_SUCH_LIB_VAR");
        assert_eq!(with_mali("BRICK_TEST_NO_SUCH_LIB_VAR", "libgbm.so.1"), ["libgbm.so.1", "libmali.so.0", "libmali.so"]);
        let e = open_first(&["libpocket-ui-no-such-gbm.so.1".into(), "libpocket-ui-no-such-mali.so.0".into()]).unwrap_err();
        assert!(e.contains("libpocket-ui-no-such-gbm.so.1") && e.contains("libpocket-ui-no-such-mali.so.0"), "{e}");
    }

    /// A GBM surface of three buffers and a display, recording what reaches the kernel.
    #[derive(Default)]
    struct FakeScanout {
        free: Vec<u32>,
        locked: Vec<u32>,
        fbs: HashMap<u32, u32>,
        removed: Vec<u32>,
        next_fb: u32,
        calls: Vec<String>,
        flip_errno: Option<i32>,
        crtc_errno: Option<i32>,
        on_screen: Option<u32>,
    }

    impl FakeScanout {
        fn new() -> FakeScanout {
            FakeScanout { free: vec![1, 2, 3], next_fb: 40, ..Default::default() }
        }
        /// `eglSwapBuffers`: the oldest free buffer becomes the front buffer (None when every buffer is locked).
        fn swap(&mut self) -> bool {
            !self.free.is_empty()
        }
        /// `gbm_surface_destroy`: every buffer's framebuffer goes with it.
        fn destroy(&mut self) {
            let mut fbs: Vec<u32> = self.fbs.drain().map(|(_, fb)| fb).collect();
            fbs.sort();
            self.removed.extend(fbs);
        }
    }

    impl Scanout for FakeScanout {
        type Bo = u32;
        fn lock_front(&mut self) -> Option<u32> {
            if self.free.is_empty() {
                return None;
            }
            let bo = self.free.remove(0);
            self.locked.push(bo);
            Some(bo)
        }
        fn framebuffer(&mut self, bo: u32) -> Result<u32, String> {
            if let Some(fb) = self.fbs.get(&bo) {
                return Ok(*fb);
            }
            self.next_fb += 1;
            self.calls.push(format!("addfb {bo}"));
            self.fbs.insert(bo, self.next_fb);
            Ok(self.next_fb)
        }
        fn set_crtc(&mut self, fb: u32) -> Result<(), i32> {
            self.calls.push(format!("setcrtc {fb}"));
            if let Some(e) = self.crtc_errno {
                return Err(e);
            }
            self.on_screen = Some(fb);
            Ok(())
        }
        fn page_flip(&mut self, fb: u32) -> Result<(), i32> {
            self.calls.push(format!("flip {fb}"));
            if let Some(e) = self.flip_errno.take() {
                return Err(e);
            }
            self.on_screen = Some(fb);
            Ok(())
        }
        fn release(&mut self, bo: u32) {
            self.calls.push(format!("release {bo}"));
            self.locked.retain(|b| *b != bo);
            self.free.push(bo);
        }
    }

    #[test]
    fn frames_set_the_mode_once_then_flip_and_each_buffer_gets_one_framebuffer() {
        let mut s = FakeScanout::new();
        let mut f = Flips::default();
        for _ in 0..8 {
            assert!(s.swap());
            f.present(&mut s).unwrap();
            // At most the shown buffer stays locked: EGL always has buffers to draw into.
            assert_eq!(s.locked.len(), 1, "{:?}", s.calls);
        }
        let adds = s.calls.iter().filter(|c| c.starts_with("addfb")).count();
        assert_eq!(adds, 3, "one framebuffer per GBM buffer, cached: {:?}", s.calls);
        assert_eq!(s.calls.iter().filter(|c| c.starts_with("setcrtc")).count(), 1);
        assert_eq!(s.calls.iter().filter(|c| c.starts_with("flip")).count(), 7);
        assert_eq!(&s.calls[..2], ["addfb 1", "setcrtc 41"]);
        // The buffer shown before is released only after the next one is on the screen.
        let first_release = s.calls.iter().position(|c| c == "release 1").unwrap();
        let second_on = s.calls.iter().position(|c| c == "flip 42").unwrap();
        assert!(second_on < first_release, "{:?}", s.calls);
        // Teardown: the surface's destruction removes every framebuffer, each once.
        if let Some(bo) = f.shown.take() {
            s.release(bo);
        }
        s.destroy();
        assert_eq!(s.removed, [41, 42, 43]);
        assert!(s.locked.is_empty());
    }

    #[test]
    fn missing_flip_confirmation_keeps_both_buffers_locked_until_teardown() {
        let mut s = FakeScanout::new();
        let mut f = Flips::default();
        f.present(&mut s).unwrap();
        s.flip_errno = Some(libc::ETIMEDOUT);
        assert!(f.present(&mut s).is_err());
        assert_eq!(s.locked, [1, 2]);
        assert!(f.present(&mut s).is_err());
        assert_eq!(s.locked, [1, 2]);
    }

    #[test]
    fn a_busy_or_invalid_flip_sets_the_mode_instead_and_other_errors_give_up_the_frame() {
        for errno in [EBUSY, EINVAL] {
            let mut s = FakeScanout::new();
            let mut f = Flips::default();
            f.present(&mut s).unwrap();
            s.flip_errno = Some(errno);
            f.present(&mut s).unwrap();
            assert_eq!(s.calls[s.calls.len() - 3..], ["flip 42", "setcrtc 42", "release 1"], "errno {errno}");
            assert_eq!(s.on_screen, Some(42));
        }
        let mut s = FakeScanout::new();
        let mut f = Flips::default();
        f.present(&mut s).unwrap();
        s.flip_errno = Some(13);
        let e = f.present(&mut s).unwrap_err();
        assert!(e.contains("errno 13"), "{e}");
        // The refused buffer goes back, the shown one stays shown and locked.
        assert_eq!(f.shown, Some(1));
        assert_eq!(s.locked, [1]);
        assert_eq!(s.on_screen, Some(41));
    }

    #[test]
    fn a_failed_first_modeset_is_an_error_with_no_buffer_kept() {
        let mut s = FakeScanout::new();
        s.crtc_errno = Some(13);
        let mut f = Flips::default();
        assert!(f.present(&mut s).unwrap_err().contains("drmModeSetCrtc"));
        assert!(s.locked.is_empty());
        assert_eq!(f.shown, None);
        assert!(f.needs_modeset, "the next try sets the mode again");
    }

    #[test]
    fn a_port_with_the_display_gets_no_frames_and_the_next_frame_after_it_sets_the_mode() {
        let mut s = FakeScanout::new();
        let mut f = Flips::default();
        f.present(&mut s).unwrap();
        f.present(&mut s).unwrap();
        f.release_display();
        let before = s.calls.iter().filter(|c| c.starts_with("flip") || c.starts_with("setcrtc")).count();
        for _ in 0..4 {
            f.present(&mut s).unwrap();
        }
        assert_eq!(s.calls.iter().filter(|c| c.starts_with("flip") || c.starts_with("setcrtc")).count(), before, "{:?}", s.calls);
        assert_eq!(s.locked.len(), 1, "only the last shown buffer stays locked while the port draws");
        f.reclaim_display();
        f.present(&mut s).unwrap();
        assert!(s.calls.last().unwrap().starts_with("release"));
        assert!(s.calls.iter().rev().nth(1).unwrap().starts_with("setcrtc"), "{:?}", s.calls);
        f.present(&mut s).unwrap();
        assert!(s.calls.iter().rev().nth(1).unwrap().starts_with("flip"), "{:?}", s.calls);
    }

    #[test]
    fn the_mode_size_and_refresh_come_from_the_timings() {
        let mut m = ModeInfo::sized(1280, 720, DRM_MODE_TYPE_PREFERRED);
        m.clock = 62_948;
        m.htotal = 1000;
        m.vtotal = 1000;
        assert_eq!(m.size(), (1280, 720));
        assert!((m.hz() - 62.948).abs() < 0.001);
        assert_eq!(format!("{m:?}"), "1280x720@62.95");
    }
}
