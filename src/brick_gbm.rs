//! DRM/KMS scan-out through GBM, for the TrimUI Smart Pro S (TG5050: Allwinner A523, Mali-G57; docs/TRIMUI-SMART-PRO.md, "The GPU
//! on the Smart Pro S"). Its vendor library `libmali` exports EGL, GLES and GBM in one file, and `libdrm.so.2` drives the display.
//! Both are opened by name at run time (`libloading`): nothing here is linked at build time, and a board without them only loses
//! this way to the screen.
//!
//! `Kms` owns the display: the route (connector, CRTC, mode) is asked of the kernel exactly once, in `Kms::open`. The panel driver of
//! this firmware leaks a kernel mode structure on every connector query, so the frame loop never asks again. Each frame is
//! `eglSwapBuffers`, then `Kms::present`: lock the GBM front buffer, find or make its DRM framebuffer (made once per buffer and kept
//! with it, removed when GBM frees the buffer), set the CRTC on the first frame or page-flip and wait for the flip, then release the
//! buffer shown before. `Offscreen` is a GBM device on the render node, for an EGL context with no window (a 3D core's read-back);
//! `DmaBo` is a picture's memory from it that another process can show.
//!
//! The decisions are plain functions and a small state machine (`discover`, `check_mode`, `pick_config`, `Flips`) so they are tested
//! on a computer without a GPU. Only behind the `brick` feature.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;

use crate::display_out;

pub const GBM_FORMAT_XRGB8888: u32 = 0x3432_5258;
pub const GBM_FORMAT_ARGB8888: u32 = 0x3432_5241;
/// The scan-out formats in the order they are tried: without alpha first (the display ignores it), with alpha second.
pub const SCANOUT_FORMATS: [u32; 2] = [GBM_FORMAT_XRGB8888, GBM_FORMAT_ARGB8888];
const GBM_BO_USE_SCANOUT: u32 = 1;
const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const GBM_BO_USE_LINEAR: u32 = 1 << 4;
/// Red, green, blue, alpha in memory (GL's RGBA8): what a 3D core renders into.
pub const GBM_FORMAT_ABGR8888: u32 = 0x3432_4241;
/// The same bytes with the alpha ignored: what the screen's side reads.
pub const GBM_FORMAT_XBGR8888: u32 = 0x3432_4258;
/// Rows one after the other, `stride` bytes apart.
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;
const DRM_MODE_CONNECTOR_UNKNOWN: u32 = 0;
const DRM_MODE_CONNECTOR_LVDS: u32 = 7;
const DRM_MODE_CONNECTOR_DISPLAYPORT: u32 = 10;
const DRM_MODE_CONNECTOR_HDMIA: u32 = 11;
const DRM_MODE_CONNECTOR_HDMIB: u32 = 12;
const DRM_MODE_CONNECTOR_EDP: u32 = 14;
pub const DRM_MODE_CONNECTOR_DSI: u32 = 16;
const DRM_MODE_CONNECTOR_DPI: u32 = 17;
pub const DRM_MODE_TYPE_PREFERRED: u32 = 1 << 3;
const DRM_MODE_TYPE_USERDEF: u32 = 1 << 5;
const DRM_MODE_FLAG_PHSYNC: u32 = 1;
const DRM_MODE_FLAG_NHSYNC: u32 = 1 << 1;
const DRM_MODE_FLAG_PVSYNC: u32 = 1 << 2;
const DRM_MODE_FLAG_NVSYNC: u32 = 1 << 3;
const DRM_MODE_FLAG_INTERLACE: u32 = 1 << 4;
const DRM_MODE_FLAG_DBLSCAN: u32 = 1 << 5;
const DRM_MODE_PAGE_FLIP_EVENT: u32 = 1;
const DRM_MODE_CONNECTED: c_int = 1;
/// The lines a TV is asked for (`display_out::tv_lines`): the boards with `--output` have a small chip.
const TV_LINES: u32 = 720;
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

    /// The mode as the TV rules (`display_out`) read it.
    fn listed(&self) -> display_out::Mode {
        display_out::Mode { w: self.hdisplay.into(), h: self.vdisplay.into(), mhz: (self.hz() * 1000.0).round() as u32 }
    }

    /// A modeline's arguments (`display_out::cea_modeline`: the clock in MHz, four horizontal and four vertical timings, the sync
    /// polarities) as a mode the kernel takes, for a TV that lists none.
    fn from_modeline(line: &str) -> Option<ModeInfo> {
        let mut words = line.split_whitespace();
        let clock = (words.next()?.parse::<f64>().ok()? * 1000.0).round() as u32;
        let mut t = [0u16; 8];
        for v in &mut t {
            *v = words.next()?.parse().ok()?;
        }
        let mut flags = 0;
        for word in words {
            flags |= match word {
                "+hsync" => DRM_MODE_FLAG_PHSYNC,
                "-hsync" => DRM_MODE_FLAG_NHSYNC,
                "+vsync" => DRM_MODE_FLAG_PVSYNC,
                "-vsync" => DRM_MODE_FLAG_NVSYNC,
                _ => return None,
            };
        }
        let [hdisplay, hsync_start, hsync_end, htotal, vdisplay, vsync_start, vsync_end, vtotal] = t;
        let mut mode = ModeInfo { clock, hsync_start, hsync_end, htotal, vsync_start, vsync_end, vtotal, flags, ..ModeInfo::sized(hdisplay, vdisplay, DRM_MODE_TYPE_USERDEF) };
        mode.vrefresh = mode.hz().round() as u32;
        for (to, from) in mode.name.iter_mut().zip(format!("{hdisplay}x{vdisplay}").bytes()) {
            *to = from as c_char;
        }
        Some(mode)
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
    /// The connector's number among those of its kind (`connector_type_id`).
    pub index: u32,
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

fn is_panel(kind: u32) -> bool {
    // Some built-in panels report no connector type.
    matches!(kind, DRM_MODE_CONNECTOR_DSI | DRM_MODE_CONNECTOR_DPI | DRM_MODE_CONNECTOR_LVDS
        | DRM_MODE_CONNECTOR_EDP | DRM_MODE_CONNECTOR_UNKNOWN)
}

/// Prefer the built-in panel, then any connected display with a mode. Keep the current CRTC if possible.
pub fn discover(p: &mut dyn Probe) -> Result<Route, String> {
    let (connectors, crtcs) = p.resources()?;
    // Reading cached connector state does not ask the panel to enumerate modes. Force a probe only
    // for the panel (or one fallback output), even on kernels listing several connectors.
    let mut found: Vec<_> = if connectors.len() > 1 {
        connectors.iter().filter_map(|id| p.current(*id)).collect()
    } else {
        Vec::new()
    };
    let id = found.iter().find(|c| is_panel(c.kind) && c.connected)
        .or_else(|| found.iter().find(|c| is_panel(c.kind)))
        .or_else(|| found.iter().find(|c| c.connected))
        .map(|c| c.id).or_else(|| connectors.first().copied()).ok_or("no connector")?;
    found.retain(|c| c.id != id);
    if let Some(c) = p.connector(id) {
        found.insert(0, c);
    }
    let pick = found.iter().filter(|c| c.connected && !c.modes.is_empty())
        .min_by_key(|c| !is_panel(c.kind))
        .ok_or_else(|| format!("no connected connector with a mode among {}", found.len()))?;
    let mode = preferred_mode(&pick.modes);
    let crtc = pick_crtc(p, pick, &crtcs, &[]).ok_or_else(|| format!("no CRTC for connector {}", pick.id))?;
    Ok(Route { connector: pick.id, crtc, mode })
}

/// The output `--output` asks for. Without it `discover` decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The built-in panel.
    Panel,
    /// A screen on HDMI or DisplayPort.
    Tv,
}

impl Output {
    pub fn parse(v: &str) -> Option<Output> {
        match v {
            "panel" => Some(Output::Panel),
            "tv" => Some(Output::Tv),
            _ => None,
        }
    }

    fn has(self, kind: u32) -> bool {
        match self {
            Output::Panel => is_panel(kind),
            Output::Tv => is_tv(kind),
        }
    }
}

static WANTED: OnceLock<Output> = OnceLock::new();
static ON_SHOW: Mutex<Option<String>> = Mutex::new(None);

/// `--output`: which output `Kms::open` takes in this process.
pub fn want_output(output: Output) {
    let _ = WANTED.set(output);
}

/// The kernel's name of the connector this process scans out on, once `want_output` asked for one and for as long as the display is
/// open. None: the caller's own name for its screen.
pub fn output_on_show() -> Option<String> {
    ON_SHOW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_on_show(name: Option<String>) {
    *ON_SHOW.lock().unwrap_or_else(|e| e.into_inner()) = name;
}

fn is_tv(kind: u32) -> bool {
    matches!(kind, DRM_MODE_CONNECTOR_DISPLAYPORT | DRM_MODE_CONNECTOR_HDMIA | DRM_MODE_CONNECTOR_HDMIB)
}

/// The name of a panel's or a TV's connector as the kernel and sway write it (`HDMI-A-1`, `DPI-1`).
fn connector_name(kind: u32, index: u32) -> String {
    let kind = match kind {
        DRM_MODE_CONNECTOR_LVDS => "LVDS",
        DRM_MODE_CONNECTOR_DISPLAYPORT => "DP",
        DRM_MODE_CONNECTOR_HDMIA => "HDMI-A",
        DRM_MODE_CONNECTOR_HDMIB => "HDMI-B",
        DRM_MODE_CONNECTOR_EDP => "eDP",
        DRM_MODE_CONNECTOR_DSI => "DSI",
        DRM_MODE_CONNECTOR_DPI => "DPI",
        _ => "Unknown",
    };
    format!("{kind}-{index}")
}

/// The TV's mode by the rules of `display_out::tv_mode`: 1280x720 at about 60 Hz whatever the TV prefers, and its CEA timing when the
/// list is the kernel's stand-in for an unread EDID, or empty. Interlaced and doubled modes stay out.
fn tv_mode(modes: &[ModeInfo]) -> Option<ModeInfo> {
    let modes: Vec<&ModeInfo> = modes.iter().filter(|m| m.flags & (DRM_MODE_FLAG_INTERLACE | DRM_MODE_FLAG_DBLSCAN) == 0).collect();
    let listed: Vec<display_out::Mode> = modes.iter().map(|m| m.listed()).collect();
    let unlisted = (display_out::Mode { w: 1280, h: 720, mhz: 60_000 }, true);
    let (mode, cea) = display_out::tv_mode(&listed, TV_LINES).unwrap_or(unlisted);
    if cea {
        return ModeInfo::from_modeline(display_out::cea_modeline(mode)?);
    }
    modes.into_iter().find(|m| m.listed() == mode).copied()
}

/// What `Kms` takes over: the route, the connector's name, and which connectors every CRTC it changes drove before.
#[derive(Clone, Debug)]
struct Plan {
    route: Route,
    name: String,
    /// The panel's own CRTC, dark while the TV shows the picture.
    panel_off: Option<u32>,
    /// The CRTCs to put back, with the connectors they drove.
    before: Vec<(u32, Vec<u32>)>,
    /// The route's CRTC goes dark at the end unless it is among those put back (a TV that was dark before).
    dark_after: bool,
}

/// The route for `want`, or `discover`'s without one.
fn plan(p: &mut dyn Probe, want: Option<Output>) -> Result<Plan, String> {
    let Some(want) = want else {
        let route = discover(p)?;
        return Ok(Plan { route, name: String::new(), panel_off: None, before: vec![(route.crtc, vec![route.connector])], dark_after: false });
    };
    let (connectors, crtcs) = p.resources()?;
    // The cached state of every connector; only the wanted kind is asked anew, the connected ones first.
    let known: Vec<Connector> = connectors.iter().filter_map(|id| p.current(*id).or_else(|| p.connector(*id))).collect();
    let mut wanted: Vec<&Connector> = known.iter().filter(|c| want.has(c.kind)).collect();
    wanted.sort_by_key(|c| !c.connected);
    let pick = wanted.iter().filter_map(|c| p.connector(c.id))
        .find(|c| c.connected && (want == Output::Tv || !c.modes.is_empty()))
        .ok_or_else(|| format!("no connected {want:?} among {} connectors", connectors.len()))?;
    let name = connector_name(pick.kind, pick.index);
    let no_crtc = || format!("no CRTC for connector {name}");
    if want == Output::Panel {
        let crtc = pick_crtc(p, &pick, &crtcs, &[]).ok_or_else(no_crtc)?;
        let route = Route { connector: pick.id, crtc, mode: preferred_mode(&pick.modes) };
        return Ok(Plan { route, name, panel_off: None, before: vec![(crtc, vec![pick.id])], dark_after: false });
    }
    let mode = tv_mode(&pick.modes).ok_or_else(|| format!("no mode for {name}"))?;
    let lit: Vec<(u32, &Connector)> = known.iter().filter(|c| c.encoder != 0)
        .filter_map(|c| p.encoder(c.encoder).filter(|(crtc, _)| *crtc != 0).map(|(crtc, _)| (crtc, c))).collect();
    // A CRTC nobody uses leaves the panel lit until the TV has its picture.
    let busy: Vec<u32> = lit.iter().map(|(crtc, _)| *crtc).collect();
    let crtc = pick_crtc(p, &pick, &crtcs, &busy).or_else(|| pick_crtc(p, &pick, &crtcs, &[])).ok_or_else(no_crtc)?;
    let panel_off = lit.iter().find(|(on, c)| is_panel(c.kind) && *on != crtc).map(|(on, _)| *on);
    let before = [Some(crtc), panel_off].into_iter().flatten()
        .map(|on| (on, lit.iter().filter(|(l, _)| *l == on).map(|(_, c)| c.id).collect())).collect();
    Ok(Plan { route: Route { connector: pick.id, crtc, mode }, name, panel_off, before, dark_after: true })
}

fn preferred_mode(modes: &[ModeInfo]) -> ModeInfo {
    *modes.iter().find(|m| m.kind & DRM_MODE_TYPE_PREFERRED != 0).unwrap_or(&modes[0])
}

/// The CRTC that drives `c` already, else the first one it can use that is not `busy`.
fn pick_crtc(p: &mut dyn Probe, c: &Connector, crtcs: &[u32], busy: &[u32]) -> Option<u32> {
    if c.encoder != 0 {
        if let Some((crtc, _)) = p.encoder(c.encoder).filter(|(crtc, _)| *crtc != 0) {
            return Some(crtc);
        }
    }
    for e in &c.encoders {
        let Some((_, possible)) = p.encoder(*e) else { continue };
        if let Some(crtc) = crtcs.iter().enumerate().find(|(i, crtc)| *i < 32 && possible & (1 << i) != 0 && !busy.contains(crtc)).map(|(_, c)| *c) {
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

// ---- Taking the display over and giving it back ----

/// A picture on a CRTC: the framebuffer, where it starts, the connectors and the mode.
#[derive(Clone, Debug)]
struct Picture {
    fb: u32,
    at: (u32, u32),
    connectors: Vec<u32>,
    mode: ModeInfo,
}

/// `drmModeGetCrtc` and `drmModeSetCrtc`; a test's records the calls.
trait Crtcs {
    /// What the CRTC shows (no connectors named); None when it is dark or has no framebuffer.
    fn read(&mut self, crtc: u32) -> Option<Picture>;
    /// The picture on the CRTC, or None to switch it off; the errno on failure.
    fn set(&mut self, crtc: u32, picture: Option<&Picture>) -> Result<(), i32>;
}

/// The plan with the CRTCs as they were before us.
struct Takeover {
    plan: Plan,
    saved: Vec<(u32, Picture)>,
}

impl Takeover {
    fn new(plan: Plan, c: &mut dyn Crtcs) -> Takeover {
        let saved = plan.before.iter().filter_map(|(crtc, connectors)| Some((*crtc, Picture { connectors: connectors.clone(), ..c.read(*crtc)? }))).collect();
        Takeover { plan, saved }
    }

    /// `fb` on the route. The panel goes dark only once the TV has taken the mode, and again with every later modeset: a sleep or
    /// another program may have lit it.
    fn show(&self, c: &mut dyn Crtcs, fb: u32) -> Result<(), i32> {
        let Route { connector, crtc, mode } = self.plan.route;
        c.set(crtc, Some(&Picture { fb, at: (0, 0), connectors: vec![connector], mode }))?;
        if let Some(panel) = self.plan.panel_off {
            if let Err(e) = c.set(panel, None) {
                eprintln!("brick-gbm: panel CRTC {panel} stays on: errno {e}");
            }
        }
        Ok(())
    }

    /// Every CRTC as it was before us. One that showed no framebuffer keeps our last picture rather than going dark, except a TV's:
    /// that one goes off, and before the panel comes back.
    fn restore(&self, c: &mut dyn Crtcs) {
        let crtc = self.plan.route.crtc;
        if self.plan.dark_after && !self.saved.iter().any(|(saved, _)| *saved == crtc) {
            let _ = c.set(crtc, None);
        }
        for (crtc, picture) in &self.saved {
            if let Err(e) = c.set(*crtc, Some(picture)) {
                eprintln!("brick-gbm: CRTC {crtc} not put back: errno {e}");
            }
        }
    }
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
    /// A rejected flip gets one modeset until a confirmed flip or a fresh display session.
    recovery_used: bool,
    pub released: bool,
    /// The framebuffer the last `present` put on the screen; None while it reached none.
    pub on_screen: Option<u32>,
}

impl<B: Copy + PartialEq + std::fmt::Debug> Default for Flips<B> {
    fn default() -> Self {
        Flips { shown: None, pending: None, needs_modeset: true, recovery_used: false, released: false, on_screen: None }
    }
}

impl<B: Copy + PartialEq + std::fmt::Debug> Flips<B> {
    /// After `eglSwapBuffers`: the new buffer on the screen, the one before released. The first frame (and the first after
    /// `reclaim`) sets the mode; later ones flip, and a flip the kernel refuses as busy or invalid (after a resume, or after another
    /// program had the display) sets the mode once instead. While another program has the display the buffer goes straight back.
    pub fn present<S: Scanout<Bo = B>>(&mut self, s: &mut S) -> Result<(), String> {
        self.on_screen = None;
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
                Ok(()) => {
                    self.recovery_used = false;
                    Ok(())
                }
                // Once submitted, either buffer may be scanned out until the event arrives. Stop
                // presenting and retain both until restore instead of recycling a live buffer.
                Err(e @ (libc::ETIMEDOUT | libc::ECANCELED)) => {
                    self.pending = Some(next);
                    return Err(format!("page flip unconfirmed: {}", std::io::Error::from_raw_os_error(e)));
                }
                Err(e @ (libc::EBUSY | libc::EINVAL)) => {
                    if self.recovery_used {
                        Err(format!("drmModePageFlip: errno {e} after drmModeSetCrtc recovery"))
                    } else {
                        self.recovery_used = true;
                        s.set_crtc(fb).map_err(|e2| format!("drmModePageFlip: errno {e}, then drmModeSetCrtc: errno {e2}"))
                    }
                }
                Err(e) => Err(format!("drmModePageFlip: errno {e}")),
            }
        };
        if let Err(e) = shown {
            s.release(next);
            return Err(e);
        }
        self.needs_modeset = false;
        self.on_screen = Some(fb);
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
        self.resume();
    }

    /// Suspend can reset the CRTC. Keep the current buffer locked and respect a port's master role.
    pub fn resume(&mut self) {
        self.needs_modeset = true;
        self.recovery_used = false;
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
    /// Buffers of our own (`DmaBo`). A library without one of these still opens every window; the error names what is missing.
    alloc: Result<GbmAlloc, String>,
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
            alloc: GbmAlloc::load(&lib),
            name,
            _lib: lib,
        })
    }
}

/// What `DmaBo` needs of the GBM library, loaded beside `Gbm` and never required by it.
struct GbmAlloc {
    bo_create: unsafe extern "C" fn(GbmPtr, u32, u32, u32, u32) -> GbmPtr,
    bo_destroy: unsafe extern "C" fn(GbmPtr),
    bo_get_fd: unsafe extern "C" fn(GbmPtr) -> c_int,
    bo_get_stride: unsafe extern "C" fn(GbmPtr) -> u32,
    bo_get_modifier: Option<unsafe extern "C" fn(GbmPtr) -> u64>,
    bo_get_offset: Option<unsafe extern "C" fn(GbmPtr, c_int) -> u32>,
}

impl GbmAlloc {
    fn load(lib: &Library) -> Result<GbmAlloc, String> {
        Ok(GbmAlloc {
            bo_create: sym!(lib, "gbm_bo_create", unsafe extern "C" fn(GbmPtr, u32, u32, u32, u32) -> GbmPtr),
            bo_destroy: sym!(lib, "gbm_bo_destroy", unsafe extern "C" fn(GbmPtr)),
            bo_get_fd: sym!(lib, "gbm_bo_get_fd", unsafe extern "C" fn(GbmPtr) -> c_int),
            bo_get_stride: sym!(lib, "gbm_bo_get_stride", unsafe extern "C" fn(GbmPtr) -> u32),
            // SAFETY: libgbm's own signatures for these names.
            bo_get_modifier: unsafe { lib.get(b"gbm_bo_get_modifier\0") }.ok().map(|s| *s),
            bo_get_offset: unsafe { lib.get(b"gbm_bo_get_offset\0") }.ok().map(|s| *s),
        })
    }
}

/// Memory for one picture, `GBM_FORMAT_ABGR8888` and linear, that the GPU draws into and another process can show. Only the
/// descriptor is kept: it holds the memory, and closing it gives it back.
#[derive(Debug)]
pub struct DmaBo {
    pub fd: OwnedFd,
    pub stride: u32,
    pub offset: u32,
    pub size: (u32, u32),
    /// The layout GBM named (always `DRM_FORMAT_MOD_LINEAR`), or None from a library that can't say: linear was asked for.
    pub modifier: Option<u64>,
}

impl DmaBo {
    /// # Safety
    /// `device` is a live GBM device of the library `gbm` was loaded from.
    unsafe fn new(gbm: &GbmAlloc, device: GbmPtr, (w, h): (u32, u32)) -> Result<DmaBo, String> {
        struct Bo<'a>(&'a GbmAlloc, GbmPtr);
        impl Drop for Bo<'_> {
            fn drop(&mut self) {
                // SAFETY: made below, destroyed once.
                unsafe { (self.0.bo_destroy)(self.1) }
            }
        }
        let bo = (gbm.bo_create)(device, w, h, GBM_FORMAT_ABGR8888, GBM_BO_USE_RENDERING | GBM_BO_USE_LINEAR);
        if bo.is_null() {
            return Err(format!("gbm_bo_create {w}x{h}: {}", std::io::Error::last_os_error()));
        }
        let bo = Bo(gbm, bo);
        let modifier = gbm.bo_get_modifier.map(|get| get(bo.1));
        if let Some(m) = modifier.filter(|m| *m != DRM_FORMAT_MOD_LINEAR) {
            return Err(format!("GBM gave a buffer that is not linear (modifier 0x{m:x})"));
        }
        let fd = (gbm.bo_get_fd)(bo.1);
        if fd < 0 {
            return Err(format!("gbm_bo_get_fd: {}", std::io::Error::last_os_error()));
        }
        let fd = OwnedFd::from_raw_fd(fd);
        Ok(DmaBo { fd, stride: (gbm.bo_get_stride)(bo.1), offset: gbm.bo_get_offset.map_or(0, |get| get(bo.1, 0)), size: (w, h), modifier })
    }
}

fn open_node(path: &str) -> Result<File, String> {
    File::options().read(true).write(true).open(path).map_err(|e| format!("{path}: {e}"))
}

fn drm_nodes(prefix: &str) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir("/dev/dri").map_err(|e| format!("/dev/dri: {e}"))?;
    let mut nodes: Vec<_> = entries.flatten().filter_map(|entry| {
        let path = entry.path();
        let path = path.to_str()?;
        let index = path.strip_prefix(prefix)?.parse::<u32>().ok()?;
        Some((index, path.to_owned()))
    }).collect();
    nodes.sort_unstable();
    Ok(nodes.into_iter().map(|(_, path)| path).collect())
}

fn select_card<P: Probe>(
    card: Option<String>,
    list: impl FnOnce() -> Result<Vec<String>, String>,
    mut open: impl FnMut(&str) -> Result<P, String>,
) -> Result<(String, P), String> {
    if let Some(path) = card {
        let probe = open(&path)?;
        return Ok((path, probe));
    }
    for path in list()? {
        let Ok(mut probe) = open(&path) else { continue };
        if let Ok((connectors, crtcs)) = probe.resources() {
            if !connectors.is_empty() && !crtcs.is_empty() {
                return Ok((path, probe));
            }
        }
    }
    Err("/dev/dri/card*: no accessible card with connectors and CRTCs".into())
}

fn open_card(drm: &Drm) -> Result<(String, KernelProbe<'_>), String> {
    select_card(std::env::var("BRICK_DRM_CARD").ok(), || drm_nodes("/dev/dri/card"), |path| {
        Ok(KernelProbe { drm, node: open_node(path)? })
    })
}

fn open_render() -> Result<File, String> {
    if let Ok(path) = std::env::var("BRICK_DRM_RENDER") {
        return open_node(&path);
    }
    drm_nodes("/dev/dri/renderD")?.iter().find_map(|path| open_node(path).ok())
        .ok_or_else(|| "/dev/dri/renderD*: no accessible render node".into())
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
    node: File,
}

impl KernelProbe<'_> {
    fn read_connector(&self, id: u32, get: unsafe extern "C" fn(c_int, u32) -> *mut DrmConnector) -> Option<Connector> {
        // SAFETY: both connector queries return a libdrm allocation copied before free.
        unsafe {
            let c = get(self.node.as_raw_fd(), id);
            if c.is_null() {
                return None;
            }
            let out = Connector {
                id: (*c).connector_id,
                kind: (*c).connector_type,
                index: (*c).connector_type_id,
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
            let r = (self.drm.get_resources)(self.node.as_raw_fd());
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
            let e = (self.drm.get_encoder)(self.node.as_raw_fd(), id);
            if e.is_null() {
                return None;
            }
            let out = ((*e).crtc_id, (*e).possible_crtcs);
            (self.drm.free_encoder)(e);
            Some(out)
        }
    }
}

struct KernelCrtcs<'a> {
    drm: &'a Drm,
    fd: c_int,
}

impl Crtcs for KernelCrtcs<'_> {
    fn read(&mut self, crtc: u32) -> Option<Picture> {
        // SAFETY: libdrm's call on our fd; the result is copied and freed with libdrm's own free.
        unsafe {
            let c = (self.drm.get_crtc)(self.fd, crtc);
            if c.is_null() {
                return None;
            }
            let was = ((*c).mode_valid != 0 && (*c).buffer_id != 0)
                .then(|| Picture { fb: (*c).buffer_id, at: ((*c).x, (*c).y), connectors: Vec::new(), mode: (*c).mode });
            (self.drm.free_crtc)(c);
            was
        }
    }

    fn set(&mut self, crtc: u32, picture: Option<&Picture>) -> Result<(), i32> {
        // SAFETY: the connectors and the mode live through the call; without a picture everything is null, which switches the CRTC off.
        let ret = unsafe {
            match picture {
                Some(p) => (self.drm.set_crtc)(self.fd, crtc, p.fb, p.at.0, p.at.1, p.connectors.as_ptr(), p.connectors.len() as c_int, &p.mode),
                None => (self.drm.set_crtc)(self.fd, crtc, 0, 0, 0, std::ptr::null(), 0, std::ptr::null()),
            }
        };
        if ret != 0 { Err(errno_of(ret)) } else { Ok(()) }
    }
}

/// The display through DRM/KMS: the route asked once, a GBM device and window surface on it, and the page flips.
pub struct Kms {
    fd: c_int,
    pub route: Route,
    /// What is changed on the CRTCs, and put back on drop.
    takeover: Takeover,
    device: GbmPtr,
    surface: GbmPtr,
    format: u32,
    flips: Flips<GbmPtr>,
    /// Page-flip events counted by `flip_done`, at a fixed address for the kernel's user data.
    flips_done: Box<u64>,
    flips_sent: u64,
    /// Modesets said in the log.
    modesets: u8,
    pub(crate) flip_stop: Option<&'static AtomicBool>,
    gbm: Gbm,
    drm: Drm,
}

impl Kms {
    /// Use `BRICK_DRM_CARD` or the first card with display resources. Keep its file open through scan-out.
    /// The window surface comes with `make_surface`, once EGL has a config for one of `formats`.
    pub fn open(screen: (i32, i32), say: &mut dyn FnMut(String)) -> Result<Kms, String> {
        let drm = Drm::load()?;
        let gbm = Gbm::load()?;
        say(format!("GBM from {}", gbm.name));
        let (card, mut probe) = open_card(&drm)?;
        let fd = probe.node.as_raw_fd();
        // SAFETY: libdrm's call on our fd. The first opener of the card is master already; this asks again after a handover.
        if unsafe { (drm.set_master)(fd) } != 0 {
            say(format!("drmSetMaster: {} (another program may hold the display)", std::io::Error::last_os_error()));
        }
        let want = WANTED.get().copied();
        let plan = plan(&mut probe, want)?;
        let route = plan.route;
        // A TV has its own size, whatever way round the panel's framebuffer is.
        let note = if want == Some(Output::Tv) { None } else { check_mode(route.mode.size(), screen)? };
        say(format!("DRM {card}: connector {} on CRTC {}, mode {:?}", route.connector, route.crtc, route.mode));
        if want.is_some() {
            say(format!("output {}, panel CRTC to switch off: {:?}", plan.name, plan.panel_off));
        }
        if let Some(n) = note {
            say(n);
        }
        let takeover = Takeover::new(plan, &mut KernelCrtcs { drm: &drm, fd });
        // SAFETY: our fd; the device is destroyed on drop, before the fd closes.
        let device = unsafe { (gbm.create_device)(fd) };
        if device.is_null() {
            return Err("gbm_create_device failed".into());
        }
        set_on_show(want.map(|_| takeover.plan.name.clone()));
        let fd = probe.node.into_raw_fd();
        Ok(Kms { fd, route, takeover, device, surface: std::ptr::null_mut(), format: 0, flips: Flips::default(), flips_done: Box::new(0), flips_sent: 0, modesets: 0, flip_stop: None, gbm, drm })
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

    /// The CRTC and the framebuffer the last swap put on the screen (`Flips::on_screen`).
    pub fn on_screen(&self) -> Option<(u32, u32)> {
        self.flips.on_screen.map(|fb| (self.route.crtc, fb))
    }

    pub(crate) fn resume(&mut self) {
        self.flips.resume();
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

    /// Puts back the CRTCs as they were before us (`Takeover::restore`) and gives the shown buffer back. Before EGL's surface goes.
    pub fn restore(&mut self) {
        if !self.flips.released {
            self.takeover.restore(&mut KernelCrtcs { drm: &self.drm, fd: self.fd });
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
        let begun = Instant::now();
        let set = self.takeover.show(&mut KernelCrtcs { drm: &self.drm, fd: self.fd }, fb);
        // The start's own and the first few after it: a screen that refuses flips would fill the log.
        if self.modesets < 4 {
            self.modesets += 1;
            let how = if set.is_ok() { "took" } else { "failed after" };
            eprintln!("brick-gbm: drmModeSetCrtc {how} {:.1} ms (CRTC {}, buffer {fb}){}", begun.elapsed().as_secs_f64() * 1000.0, self.route.crtc, crate::startup::boot_stamp());
        }
        set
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
            let mut left = until.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err(libc::ETIMEDOUT); }
            if let Some(stop) = self.flip_stop {
                if stop.load(Ordering::Relaxed) { return Err(libc::ECANCELED); }
                // A signal delivered to a driver thread won't interrupt this thread's poll.
                left = left.min(Duration::from_millis(50));
            }
            let mut pfd = libc::pollfd { fd: self.fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd for our fd.
            let n = unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as c_int) };
            if n == 0 || (n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted) {
                continue;
            }
            if n < 0 || pfd.revents & libc::POLLIN == 0 {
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
            libc::close(self.fd);
        }
        set_on_show(None);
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
        let fd = match open_render() {
            Ok(node) => node.into_raw_fd(),
            Err(e) => {
                let drm = Drm::load()?;
                let (card, probe) = open_card(&drm)?;
                say(format!("{e}; using {card} without the display"));
                let fd = probe.node.into_raw_fd();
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

    /// Memory for a picture of `size` on this device (`DmaBo`).
    pub fn alloc(&self, size: (u32, u32)) -> Result<DmaBo, String> {
        let gbm = self.gbm.alloc.as_ref().map_err(Clone::clone)?;
        // SAFETY: the device is alive and of this library.
        unsafe { DmaBo::new(gbm, self.device, size) }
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
                Connector { id: 30, kind: 11, index: 1, connected: false, encoder: 0, encoders: vec![29], modes: vec![mode(1920, 1080, true)] },
                Connector { id: 147, kind: DRM_MODE_CONNECTOR_DSI, index: 1, connected: true, encoder: 0, encoders: vec![146], modes: vec![mode(1024, 600, false), mode(1280, 720, true)] },
            ],
            crtcs: vec![100, 101],
            encoders: HashMap::from([(146, (0, 0b10)), (29, (0, 0b01))]),
            ..Default::default()
        }
    }

    #[test]
    fn card_selection_skips_nodes_without_display_resources_unless_overridden() {
        let list = || Ok(vec!["card0".into(), "card1".into(), "card2".into()]);
        for missing_connectors in [true, false] {
            let open = |path: &str| {
                let mut k = smart_pro_s();
                if path == "card0" {
                    if missing_connectors {
                        k.connectors.clear();
                    } else {
                        k.crtcs.clear();
                    }
                }
                Ok(k)
            };
            let (card, mut k) = select_card(None, list, open).unwrap();
            assert_eq!(card, "card1");
            assert_eq!(discover(&mut k).unwrap().connector, 147);
            let (card, _) = select_card(Some("card0".into()), || panic!("unexpected scan"), open).unwrap();
            assert_eq!(card, "card0");
        }
        let (card, _) = select_card(None, list, |path| match path {
            "card0" => Err("inaccessible".into()),
            "card1" => Ok(FakeKernel::default()),
            _ => Ok(smart_pro_s()),
        }).unwrap();
        assert_eq!(card, "card2");
        assert!(select_card(None, list, |_| Ok(FakeKernel::default())).is_err());
    }

    #[test]
    fn internal_panels_win_over_a_connected_external_display_listed_first() {
        for external in [11, 10] {
            for panel in [0, 7, 14, 16, 17] {
                let mut k = smart_pro_s();
                k.connectors[0].kind = external;
                k.connectors[0].connected = true;
                k.connectors[1].kind = panel;
                let r = discover(&mut k).unwrap();
                assert_eq!((r.connector, r.crtc), (147, 101), "panel type {panel}");
                assert_eq!(k.connector_queries, HashMap::from([(147, 1)]));

                k.connectors[1].connected = false;
                assert_eq!(discover(&mut k).unwrap().connector, 30);
            }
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

    fn timed(w: u16, h: u16, hz: u32, kind: u32) -> ModeInfo {
        ModeInfo { vrefresh: hz, ..ModeInfo::sized(w, h, kind) }
    }

    /// A handheld whose lit 640x480 panel and dark TV each have a CRTC. The TV prefers 4K.
    fn docked() -> FakeKernel {
        FakeKernel {
            connectors: vec![
                Connector { id: 51, kind: DRM_MODE_CONNECTOR_DPI, index: 1, connected: true, encoder: 52, encoders: vec![52], modes: vec![mode(640, 480, true)] },
                Connector { id: 61, kind: DRM_MODE_CONNECTOR_HDMIA, index: 1, connected: true, encoder: 0, encoders: vec![62], modes: vec![
                    timed(3840, 2160, 60, DRM_MODE_TYPE_PREFERRED),
                    timed(1920, 1080, 60, 0),
                    timed(1280, 720, 50, 0),
                    timed(1280, 720, 60, 0),
                ] },
            ],
            crtcs: vec![49, 59],
            encoders: HashMap::from([(52, (49, 0b01)), (62, (0, 0b10))]),
            ..Default::default()
        }
    }

    #[test]
    fn the_tv_gets_720p60_on_its_own_crtc_whatever_it_prefers() {
        let mut k = docked();
        let tv = plan(&mut k, Some(Output::Tv)).unwrap();
        assert_eq!((tv.route.connector, tv.route.crtc, tv.route.mode.size(), tv.route.mode.vrefresh), (61, 59, (1280, 720), 60));
        assert_eq!((tv.name.as_str(), tv.panel_off), ("HDMI-A-1", Some(49)));
        assert_eq!(k.connector_queries, HashMap::from([(61, 1)]), "the panel is not asked anew");

        // The kernel has not noticed the plug yet: the TV is asked, and answers only when it is there.
        k.connectors[1].connected = false;
        assert!(plan(&mut k, Some(Output::Tv)).is_err(), "no TV: the panel does not stand in for it");

        // The TV's encoder can use the panel's CRTC too: the free one is taken.
        let mut k = docked();
        k.encoders.insert(62, (0, 0b11));
        assert_eq!(plan(&mut k, Some(Output::Tv)).unwrap().route.crtc, 59);
    }

    #[test]
    fn the_panel_asked_for_by_name_is_the_one_taken_without_asking() {
        for kind in [0, 7, 14, 16, 17] {
            let mut k = docked();
            k.connectors[0].kind = kind;
            k.connectors.reverse();
            let auto = plan(&mut k, None).unwrap();
            let panel = plan(&mut k, Some(Output::Panel)).unwrap();
            for p in [&auto, &panel] {
                assert_eq!((p.route.connector, p.route.crtc, p.route.mode.size()), (51, 49, (640, 480)), "panel type {kind}");
                assert_eq!((p.panel_off, p.dark_after), (None, false));
            }
            assert_eq!(k.connector_queries, HashMap::from([(51, 2)]), "once each time, never the TV");
        }
        let mut k = docked();
        k.connectors[0].connected = false;
        assert!(plan(&mut k, Some(Output::Panel)).is_err(), "the TV does not stand in for the panel");
        assert_eq!(plan(&mut k, None).unwrap().route.connector, 61);
    }

    #[test]
    fn a_tv_without_a_readable_edid_gets_the_cea_timing_of_720p() {
        let unread = vec![timed(1024, 768, 60, DRM_MODE_TYPE_PREFERRED), timed(848, 480, 60, 0), timed(640, 480, 60, 0)];
        for modes in [Vec::new(), unread] {
            let mut k = docked();
            k.connectors[1].modes = modes;
            let m = plan(&mut k, Some(Output::Tv)).unwrap().route.mode;
            assert_eq!((m.clock, m.vrefresh, m.kind), (74_250, 60, DRM_MODE_TYPE_USERDEF));
            assert_eq!((m.hdisplay, m.hsync_start, m.hsync_end, m.htotal, m.hskew), (1280, 1390, 1430, 1650, 0));
            assert_eq!((m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal, m.vscan), (720, 725, 730, 750, 0));
            assert_eq!(m.flags, DRM_MODE_FLAG_PHSYNC | DRM_MODE_FLAG_PVSYNC);
            assert_eq!(m.hz(), 60.0);
            // SAFETY: the name is NUL-terminated within its 32 bytes.
            assert_eq!(unsafe { CStr::from_ptr(m.name.as_ptr()) }, c"1280x720");
        }
        assert!(ModeInfo::from_modeline("74.25 1280 1390").is_none());
    }

    #[test]
    fn a_tv_without_720p_keeps_a_progressive_mode_from_its_list() {
        let mut interlaced = timed(1920, 1080, 60, DRM_MODE_TYPE_PREFERRED);
        interlaced.flags = DRM_MODE_FLAG_INTERLACE;
        let picked = tv_mode(&[interlaced, timed(1366, 768, 60, 0)]).unwrap();
        assert_eq!(picked.size(), (1366, 768));
        let mut ntsc = timed(1280, 720, 60, 0);
        (ntsc.clock, ntsc.htotal, ntsc.vtotal) = (74_176, 1650, 750);
        assert_eq!(tv_mode(&[ntsc, timed(1920, 1080, 60, 0)]).unwrap().clock, 74_176);
    }

    #[test]
    fn connector_names_are_what_the_tv_rules_know() {
        for (kind, name) in [(10, "DP-1"), (11, "HDMI-A-1"), (12, "HDMI-B-1"), (7, "LVDS-1"), (14, "eDP-1"), (16, "DSI-1"), (17, "DPI-1"), (0, "Unknown-1")] {
            assert_eq!(connector_name(kind, 1), name);
            assert_eq!(is_tv(kind), display_out::is_external(name), "{name}");
            assert_eq!(is_panel(kind), display_out::is_panel(name) || kind == 0, "{name}");
        }
    }

    /// CRTCs by id with what they show.
    #[derive(Default)]
    struct FakeCrtcs {
        on: HashMap<u32, Picture>,
        calls: Vec<String>,
        refuse: Option<u32>,
    }

    impl Crtcs for FakeCrtcs {
        fn read(&mut self, crtc: u32) -> Option<Picture> {
            self.on.get(&crtc).cloned()
        }
        fn set(&mut self, crtc: u32, picture: Option<&Picture>) -> Result<(), i32> {
            self.calls.push(picture.map_or(format!("{crtc} off"), |p| format!("{crtc} fb {} on {:?} {:?}", p.fb, p.connectors, p.mode)));
            if self.refuse == Some(crtc) {
                return Err(libc::EINVAL);
            }
            match picture {
                Some(p) => self.on.insert(crtc, p.clone()),
                None => self.on.remove(&crtc),
            };
            Ok(())
        }
    }

    fn console(crtc: u32) -> FakeCrtcs {
        FakeCrtcs { on: HashMap::from([(crtc, Picture { fb: 7, at: (0, 0), connectors: Vec::new(), mode: mode(640, 480, true) })]), ..Default::default() }
    }

    #[test]
    fn the_panel_goes_dark_after_the_tv_is_lit_and_comes_back_at_the_end() {
        let mut c = console(49);
        let t = Takeover::new(plan(&mut docked(), Some(Output::Tv)).unwrap(), &mut c);
        let on = ["59 fb 41 on [61] 1280x720@60.00", "49 off"];
        t.show(&mut c, 41).unwrap();
        assert_eq!(c.calls, on);
        t.show(&mut c, 41).unwrap();
        assert_eq!(c.calls[2..], on, "every modeset (a wake, a port that ended) keeps the panel dark");
        t.restore(&mut c);
        assert_eq!(c.calls[4..], ["59 off", "49 fb 7 on [51] 640x480@60.00"]);
    }

    #[test]
    fn a_tv_that_refuses_the_mode_leaves_the_panel_lit() {
        let mut c = console(49);
        c.refuse = Some(59);
        let t = Takeover::new(plan(&mut docked(), Some(Output::Tv)).unwrap(), &mut c);
        assert_eq!(t.show(&mut c, 41), Err(libc::EINVAL));
        assert!(!c.calls.contains(&"49 off".to_string()), "{:?}", c.calls);
    }

    #[test]
    fn one_crtc_for_both_goes_back_to_the_panel_not_to_the_tv() {
        let mut k = docked();
        k.crtcs = vec![49];
        k.encoders.insert(62, (0, 0b01));
        let mut c = console(49);
        let t = Takeover::new(plan(&mut k, Some(Output::Tv)).unwrap(), &mut c);
        t.show(&mut c, 41).unwrap();
        t.restore(&mut c);
        assert_eq!(c.calls, ["49 fb 41 on [61] 1280x720@60.00", "49 fb 7 on [51] 640x480@60.00"]);
    }

    #[test]
    fn without_an_output_the_crtc_goes_back_as_before_and_a_dark_one_keeps_the_last_picture() {
        for (mut c, back) in [(console(49), 1), (FakeCrtcs::default(), 0)] {
            let t = Takeover::new(plan(&mut docked(), None).unwrap(), &mut c);
            t.show(&mut c, 41).unwrap();
            t.restore(&mut c);
            assert_eq!(c.calls[0], "49 fb 41 on [51] 640x480@60.00");
            assert_eq!(c.calls[1..], ["49 fb 7 on [51] 640x480@60.00"][..back]);
        }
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
        for errno in [libc::EBUSY, libc::EINVAL] {
            let mut s = FakeScanout::new();
            let mut f = Flips::default();
            f.present(&mut s).unwrap();
            s.flip_errno = Some(errno);
            f.present(&mut s).unwrap();
            assert_eq!(s.calls[s.calls.len() - 3..], ["flip 42", "setcrtc 42", "release 1"], "errno {errno}");
            assert_eq!((s.on_screen, f.on_screen), (Some(42), Some(42)));
            // Another program has the display: the frame reached no screen.
            f.release_display();
            f.present(&mut s).unwrap();
            assert_eq!(f.on_screen, None);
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
        assert_eq!((s.on_screen, f.on_screen), (Some(41), None), "this frame reached no screen");
    }

    #[test]
    fn wake_recovers_one_refused_flip_until_a_flip_is_confirmed() {
        for errno in [libc::EBUSY, libc::EINVAL] {
            let mut s = FakeScanout::new();
            let mut f = Flips::default();
            f.present(&mut s).unwrap();
            f.resume();
            f.present(&mut s).unwrap();
            assert_eq!(&s.calls[2..], ["addfb 2", "setcrtc 42", "release 1"]);
            s.flip_errno = Some(errno);
            f.present(&mut s).unwrap();
            assert_eq!(&s.calls[5..], ["addfb 3", "flip 43", "setcrtc 43", "release 2"]);

            s.flip_errno = Some(errno);
            let error = f.present(&mut s).unwrap_err();
            assert!(error.contains(&format!("errno {errno}")), "{error}");
            assert_eq!(&s.calls[9..], ["flip 41", "release 1"]);
            assert_eq!(s.locked, [3]);
            assert_eq!(s.on_screen, Some(43));

            f.present(&mut s).unwrap();
            s.flip_errno = Some(errno);
            s.crtc_errno = Some(libc::EIO);
            let error = f.present(&mut s).unwrap_err();
            assert!(error.contains(&format!("drmModePageFlip: errno {errno}")), "{error}");
            assert!(error.contains(&format!("drmModeSetCrtc: errno {}", libc::EIO)), "{error}");
            assert_eq!(&s.calls[11..], ["flip 42", "release 3", "flip 41", "setcrtc 41", "release 1"]);
            assert_eq!(s.locked, [2]);
            assert_eq!(s.on_screen, Some(42));
        }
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
        f.resume();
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

    /// A library whose buffers have a layout, or no descriptor, that can't be shown: an error, and every buffer goes back once.
    #[test]
    fn a_picture_buffer_keeps_only_its_descriptor_on_every_way_out() {
        use std::cell::Cell;
        thread_local! {
            static LIVE: Cell<i32> = const { Cell::new(0) };
            static ASKED: Cell<[u32; 4]> = const { Cell::new([0; 4]) };
        }
        unsafe extern "C" fn create(device: GbmPtr, w: u32, h: u32, format: u32, usage: u32) -> GbmPtr {
            ASKED.set([w, h, format, usage]);
            LIVE.set(LIVE.get() + 1);
            device
        }
        unsafe extern "C" fn none(_: GbmPtr, _: u32, _: u32, _: u32, _: u32) -> GbmPtr {
            std::ptr::null_mut()
        }
        unsafe extern "C" fn destroy(_: GbmPtr) {
            LIVE.set(LIVE.get() - 1);
        }
        unsafe extern "C" fn fd(_: GbmPtr) -> c_int {
            libc::memfd_create(c"picture".as_ptr(), libc::MFD_CLOEXEC)
        }
        unsafe extern "C" fn no_fd(_: GbmPtr) -> c_int {
            -1
        }
        unsafe extern "C" fn stride(_: GbmPtr) -> u32 {
            2816
        }
        unsafe extern "C" fn linear(_: GbmPtr) -> u64 {
            0
        }
        unsafe extern "C" fn tiled(_: GbmPtr) -> u64 {
            0x0800_0000_0000_0001
        }
        unsafe extern "C" fn offset(_: GbmPtr, plane: c_int) -> u32 {
            64 + plane as u32
        }
        let full = || GbmAlloc { bo_create: create, bo_destroy: destroy, bo_get_fd: fd, bo_get_stride: stride, bo_get_modifier: Some(linear), bo_get_offset: Some(offset) };
        let mut token = 0u8;
        let device: GbmPtr = (&mut token as *mut u8).cast();
        // SAFETY: the functions above only count.
        let new = |gbm: GbmAlloc| unsafe { DmaBo::new(&gbm, device, (640, 480)) };

        let bo = new(full()).unwrap();
        assert_eq!((bo.stride, bo.offset, bo.size, bo.modifier), (2816, 64, (640, 480), Some(0)));
        assert_eq!(ASKED.get(), [640, 480, u32::from_le_bytes(*b"AB24"), 4 | 16], "RGBA8 in memory, to render into, linear");
        assert_eq!(LIVE.get(), 0, "the buffer object is gone, its memory lives with the descriptor");
        // SAFETY: a query on our own descriptor.
        assert!(unsafe { libc::fcntl(bo.fd.as_raw_fd(), libc::F_GETFD) } >= 0);

        let old = new(GbmAlloc { bo_get_modifier: None, bo_get_offset: None, ..full() }).unwrap();
        assert_eq!((old.offset, old.modifier), (0, None), "an older library: linear was asked for");
        assert!(new(GbmAlloc { bo_get_modifier: Some(tiled), ..full() }).unwrap_err().contains("not linear"));
        assert!(new(GbmAlloc { bo_get_fd: no_fd, ..full() }).unwrap_err().contains("gbm_bo_get_fd"));
        assert!(new(GbmAlloc { bo_create: none, ..full() }).unwrap_err().contains("gbm_bo_create 640x480"));
        assert_eq!(LIVE.get(), 0, "nothing left behind by the refusals");
    }
}
