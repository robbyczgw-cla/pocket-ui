//! pocket-fb: the smallest "compositor" for a screen that is only a framebuffer (the TrimUI Brick under Knulli,
//! docs/TRIMUI-BRICK.md). pocket-ui and pocket-core stay what they are on ROCKNIX, Wayland clients that talk to sway; this
//! answers both in sway's place and copies the focused window's wl_shm buffer to /dev/fb0.
//!
//!   pocket-fb --wayland <socket> --ipc <socket> [--fb /dev/fb0] [--mode 1024x768x32] [--no-vsync] [--bgr] [--gl] [--gl-window null|gbm] [--gl-trust] [--dmabuf] [--output panel|tv] [--turn cw|ccw]
//!   pocket-fb --picture <file.png> [--hold 5] [--fb /dev/fb0] [--mode ...] [--bgr]   one picture, nothing else (the first
//!   test of a screen: format, colours, copy time), then the screen as it was
//!
//! `--mode` is for a plain file instead of a framebuffer device (the host test). One window shows at a time: the last one
//! mapped or focused over the IPC socket. Windows out of sight keep their last buffer and get no frame callbacks, as under
//! sway's fullscreen. There is no seat: pocket-ui and pocket-core read their buttons from evdev themselves.
//! `--gl`: the focused window's picture goes through the GPU and a real page flip (`brick_gl`, docs/TRIMUI-BRICK.md "The GPU") instead of
//! the copy. If that can't start, or the visible page doesn't hold what was drawn, or a swap fails later: a line in the log and the copy.
//! `--gl-window gbm` (the Smart Pro S): the GPU's picture goes to the panel through DRM/KMS page flips (`brick_gbm`), not fb0, so it
//! comes with `--gl-trust`; a native port gets the display's master role while it runs (`pocket_port begin`/`end`).
//! `--output panel|tv` (with `--gl-window gbm`): the built-in panel, or a screen on HDMI or DisplayPort at 1280x720 with the panel
//! off. The IPC then names the connector as the kernel does (`DPI-1`, `HDMI-A-1`); without the switch the screen is `FB-0`.
//! `--dmabuf` (with `--gl`): the game that owns the picture (`pocket_picture`) may hand it over in the GPU's own memory
//! (`zwp_linux_dmabuf_v1`, version 3, linear 32-bit pixels), so a 3D core's frame is never read back. Nobody else is offered it.
//! `--turn cw|ccw`: a portrait panel used lying down (dArkOS's MiniLoong Pocket 1, 720x960): the clients see the landscape
//! screen (960x720) and every picture goes onto the panel turned a quarter clockwise (`cw`) or anticlockwise (`ccw`), as
//! fbcon's `rotate:1` / `rotate:3` turn the console. The CPU copy only: `--gl` is left off with it.
//! Only behind the `brick` feature; no handheld of the ROCKNIX image builds this.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pocket_ui::brick_gbm::{ModeInfo, Output, DRM_FORMAT_MOD_LINEAR, GBM_FORMAT_ABGR8888, GBM_FORMAT_XBGR8888};
use pocket_ui::brick_gl::{DmabufApi, DmabufDesc, Look, Presenter};
use pocket_ui::brick_picture;
use pocket_ui::damage::Rows;
use pocket_ui::motion::Transition;
pub use pocket_ui::sway_ipc_server::{parse_command, split_commands};
use pocket_ui::sway_ipc_server::{listen_atomic, peer_pid, serve_conn, ConnState, Criteria, IpcConn, IpcHandler};
use pocket_ui::wm_contract::{
    outputs_json, parse_pocket_grab, tree_json_with_default_output, version_json, workspaces_json, ModeRecord,
    OutputRecord, RectRecord, VersionRecord, WindowRecord, WorkspaceRecord,
};

const GLOBALS: [(u32, &str, u32); 3] = [(1, "wl_compositor", 4), (2, "wl_shm", 1), (3, "xdg_wm_base", 2)];
/// Beside `GLOBALS`, only for the game whose picture the GPU draws (`Env::dmabuf`).
const DMABUF_GLOBAL: (u32, &str, u32) = (4, "zwp_linux_dmabuf_v1", 3);
/// What a game may hand over, linear only, as fourccs.
const DMABUF_FORMATS: [u32; 2] = [GBM_FORMAT_XBGR8888, GBM_FORMAT_ABGR8888];
/// `zwp_linux_buffer_params_v1.flags`: the first row is the picture's bottom one.
const DMABUF_Y_INVERT: u32 = 1;
const MAX_GPU_SIDE: u32 = 4096;
/// GPU buffers one client may have alive, and half-described ones beside them.
const MAX_GPU_BUFFERS: usize = 16;
/// Pictures handed over that the GPU is still drawing: one more, and the oldest goes back unseen.
const MAX_QUEUED: usize = 3;
/// The first id a server gives an object it makes itself.
const FIRST_SERVER_ID: u32 = 0xff00_0000;
/// The descriptors a Wayland library sends with one message at most.
const MAX_FDS: usize = 28;
/// Descriptors a client may have sent ahead of the requests that take them. More would use up this process's own, and then another
/// client's get lost.
const MAX_UNCLAIMED_FDS: usize = 4 * MAX_FDS;
const WL_SHM_ARGB8888: u32 = 0;
const WL_SHM_XRGB8888: u32 = 1;

static STOP: AtomicBool = AtomicBool::new(false);
/// `--sockets-first`: seconds the GPU's start may take before pocket-fb ends (SIGALRM) and the start script uses the CPU copy.
const GL_START_LIMIT_SECS: libc::c_uint = 10;

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn startup_step(message: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    eprintln!("pocket-fb: startup {}.{:03}: {message}", now.as_secs(), now.subsec_millis());
}

// ---- The framebuffer ----

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Bitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

/// Linux's `fb_var_screeninfo`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct VarInfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: Bitfield,
    green: Bitfield,
    blue: Bitfield,
    transp: Bitfield,
    rest: [u32; 20],
}

/// The start of Linux's `fb_fix_screeninfo` up to `line_length`, plus what follows.
#[repr(C)]
#[derive(Clone, Copy)]
struct FixInfo {
    id: [u8; 16],
    smem_start: u64,
    smem_len: u32,
    kind: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    rest: [u8; 32],
}

const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;
const FBIOGET_FSCREENINFO: libc::c_ulong = 0x4602;
const FBIOBLANK: libc::c_ulong = 0x4611;
const FBIOPAN_DISPLAY: libc::c_ulong = 0x4606;
const FBIOPUT_VSCREENINFO: libc::c_ulong = 0x4601;
/// `FB_ACTIVATE_NOW | FB_ACTIVATE_FORCE`: set the mode again even when nothing in it changed.
const FB_ACTIVATE_NOW_FORCE: u32 = 0x80;
const FBIO_WAITFORVSYNC: libc::c_ulong = 0x4004_4620;
const FB_BLANK_UNBLANK: libc::c_ulong = 0;
const FB_BLANK_POWERDOWN: libc::c_ulong = 4;

/// How a pixel lies in the framebuffer. Alpha is set to opaque: the display engine blends fb0's alpha (Knulli's
/// `setalpha` at boot is about that), and the clients leave wl_shm's X byte at whatever it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 32 bits; R, G, B at these bit offsets and the alpha mask.
    Bits32 { r: u32, g: u32, b: u32, alpha: u32 },
    /// RGB565.
    Rgb565,
}

impl Format {
    fn from_var(v: &VarInfo) -> Option<Format> {
        match v.bits_per_pixel {
            32 => Some(Format::Bits32 {
                r: v.red.offset,
                g: v.green.offset,
                b: v.blue.offset,
                alpha: if v.transp.length > 0 { ((1u64 << v.transp.length) as u32).wrapping_sub(1) << v.transp.offset } else { 0 },
            }),
            16 => Some(Format::Rgb565),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Format::Bits32 { .. } => 4,
            Format::Rgb565 => 2,
        }
    }
}

/// How the pictures lie on the panel (`--turn`): as they are, or a quarter turn for a portrait panel used lying down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    None,
    /// A quarter turn clockwise (fbcon `rotate:1`): the picture's top edge is the panel's right edge.
    Cw,
    /// A quarter turn anticlockwise (fbcon `rotate:3`): the picture's top edge is the panel's left edge.
    Ccw,
}

impl Turn {
    pub fn parse(v: &str) -> Option<Turn> {
        match v.trim() {
            "none" | "0" => Some(Turn::None),
            "cw" | "90" | "1" => Some(Turn::Cw),
            "ccw" | "270" | "3" => Some(Turn::Ccw),
            _ => None,
        }
    }

    /// The screen the clients see on a panel of `cols` x `rows`.
    fn screen(self, (cols, rows): (u32, u32)) -> (u32, u32) {
        if self == Turn::None { (cols, rows) } else { (rows, cols) }
    }

    /// Where the picture's pixel (x, y) on a `w` x `h` screen (the clients' size) lies on the panel: (column, row).
    pub fn to_panel(self, (x, y): (usize, usize), (w, h): (usize, usize)) -> (usize, usize) {
        match self {
            Turn::None => (x, y),
            Turn::Cw => (h - 1 - y, x),
            Turn::Ccw => (y, w - 1 - x),
        }
    }

    /// The panel rectangle a `columns` x `rows` picture (top left of the `w` x `h` screen) covers: (first row, rows, first
    /// column, columns), in the panel's own rows and columns.
    pub fn panel_rect(self, (columns, rows): (usize, usize), (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
        match self {
            Turn::None => (0, rows, 0, columns),
            Turn::Cw => (0, columns, h - rows, rows),
            Turn::Ccw => (w - columns, columns, 0, rows),
        }
    }
}

/// The visible page as RGB. The caller keeps every pixel inside the mapped framebuffer.
unsafe fn native_rgb(map: *const u8, width: usize, height: usize, visible: usize, stride: usize, format: Format) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let at = visible + y * stride + x * format.bytes();
            // Uncached framebuffer reads are expensive: one complete pixel per
            // volatile access, retaining byte reads for unaligned rows or maps.
            // SAFETY: the caller checked the complete visible page; each wider
            // read is checked for its own pointer alignment before dereferencing.
            let pixel = unsafe { map.add(at) };
            let word = match format {
                Format::Bits32 { .. } if pixel.cast::<u32>().is_aligned() => u32::from_le(unsafe { pixel.cast::<u32>().read_volatile() }),
                Format::Rgb565 if pixel.cast::<u16>().is_aligned() => u16::from_le(unsafe { pixel.cast::<u16>().read_volatile() }) as u32,
                _ => {
                    let mut bytes = [0u8; 4];
                    for (i, byte) in bytes.iter_mut().enumerate().take(format.bytes()) { *byte = unsafe { pixel.add(i).read_volatile() }; }
                    u32::from_le_bytes(bytes)
                }
            };
            let pixel = match format {
                Format::Bits32 { r, g, b, .. } => [(word >> r) as u8, (word >> g) as u8, (word >> b) as u8],
                Format::Rgb565 => [(((word >> 11) & 31) * 255 / 31) as u8, (((word >> 5) & 63) * 255 / 63) as u8, ((word & 31) * 255 / 31) as u8],
            };
            rgb.extend_from_slice(&pixel);
        }
    }
    rgb
}

/// The panel's RGB (`cols` pixels a row) as the clients' `screen` sees it: `Turn::to_panel` backwards (a native port's screenshot).
fn untwist(turn: Turn, rgb: &[u8], (w, h): (usize, usize), cols: usize) -> Vec<u8> {
    if turn == Turn::None {
        return rgb.to_vec();
    }
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let (c, r) = turn.to_panel((x, y), (w, h));
            let at = (r * cols + c) * 3;
            out.extend_from_slice(rgb.get(at..at + 3).unwrap_or(&[0; 3]));
        }
    }
    out
}

/// A client's picture (`columns` x `rows` of the `screen` the clients see, top left, `stride` bytes a row) turned onto the panel
/// page `out` (`out_stride` bytes a row). Panel row by panel row, so the writes into the framebuffer's (write-combined) memory
/// stay in order; each row is gathered from one column of the picture into `scratch` first. No allocation after the first frame.
#[allow(clippy::too_many_arguments)]
pub fn turn_into(turn: Turn, fmt: Format, pixels: &[u8], stride: usize, (columns, rows): (usize, usize), screen: (usize, usize), out_stride: usize, scratch: &mut Vec<u8>, out: &mut [u8]) {
    let bpp = fmt.bytes();
    scratch.resize(rows * 4, 0);
    let at = |x: usize, y: usize| y * stride + x * 4;
    for i in 0..columns {
        // Anticlockwise the picture's last column is the panel's first row: taken in that order the writes go up the page.
        let x = if turn == Turn::Ccw { columns - 1 - i } else { i };
        // The picture's column x is one panel row; its pixels run from the panel column `first` on.
        let (first, row) = match turn {
            Turn::None => return,
            // (x, y) → (h-1-y, x): panel row x, the picture's bottom pixel first.
            Turn::Cw => {
                for (j, d) in scratch.chunks_exact_mut(4).enumerate() {
                    let s = at(x, rows - 1 - j);
                    d.copy_from_slice(&pixels[s..s + 4]);
                }
                (screen.1 - rows, x)
            }
            // (x, y) → (y, w-1-x): panel row w-1-x, the picture's top pixel first.
            Turn::Ccw => {
                for (j, d) in scratch.chunks_exact_mut(4).enumerate() {
                    let s = at(x, j);
                    d.copy_from_slice(&pixels[s..s + 4]);
                }
                (0, screen.0 - 1 - x)
            }
        };
        let o = row * out_stride + first * bpp;
        convert_row(fmt, scratch, &mut out[o..o + rows * bpp]);
    }
}

/// One row from XRGB8888 (`src`, native-endian u32 as bytes) to the framebuffer's format. No allocation, on the frame path.
pub fn convert_row(fmt: Format, src: &[u8], dst: &mut [u8]) {
    match fmt {
        // The usual layout: only alpha to set, which the compiler turns into NEON.
        Format::Bits32 { r: 16, g: 8, b: 0, alpha } => {
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let v = u32::from_le_bytes([s[0], s[1], s[2], s[3]]) | alpha;
                d.copy_from_slice(&v.to_le_bytes());
            }
        }
        Format::Bits32 { r, g, b, alpha } => {
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let v = (u32::from(s[2]) << r) | (u32::from(s[1]) << g) | (u32::from(s[0]) << b) | alpha;
                d.copy_from_slice(&v.to_le_bytes());
            }
        }
        Format::Rgb565 => {
            for (d, s) in dst.chunks_exact_mut(2).zip(src.chunks_exact(4)) {
                let v = ((u16::from(s[2]) & 0xf8) << 8) | ((u16::from(s[1]) & 0xfc) << 3) | (u16::from(s[0]) >> 3);
                d.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

struct Fb {
    file: std::fs::File,
    map: *mut u8,
    map_len: usize,
    /// The screen the clients see (the panel's own size unless `turn`).
    width: u32,
    height: u32,
    /// The panel's own columns and rows (fbdev's xres, yres).
    cols: u32,
    rows: u32,
    turn: Turn,
    /// One panel row in XRGB8888 while a turned picture is gathered (`show`), kept from frame to frame.
    turn_row: Vec<u8>,
    stride: usize,
    /// Where the visible page starts: a pan left by whoever had the screen before us stays as it is.
    visible: usize,
    format: Format,
    vsync: bool,
    /// RK3326 fbdev: stage a frame in ordinary RAM, then write it at the visible offset.
    write_buffer: Option<Vec<u8>>,
    wrote_frame: bool,
    /// The screen as we found it, put back on exit.
    saved: Vec<u8>,
    blanked: bool,
    /// A plain file instead of a framebuffer device (`--mode`).
    plain_file: bool,
    /// The kernel's screen as we found it: the page that showed goes back on show at the end (the GPU's flips move it).
    found: Option<VarInfo>,
}

/// Bytes a row and where the visible page starts, as the CPU copy writes the kernel's framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scanout {
    stride: usize,
    visible: usize,
}

/// The framebuffer's real geometry from what the kernel reports, or why the CPU copy cannot use it. The sunxi driver of
/// BaseOS (Linux 4.9, H700) has no `fb_set_par`: after fb0 is resized from the panel (640x480) to HDMI (1280x720) its
/// `line_length` stays the panel's 2560 bytes, while the memory (two 1280x720 pages) and the display engine's layer use
/// 1280 pixels a row. A line length shorter than one visible row is that stale value: the row is then the virtual width.
/// Every page must lie inside `smem_len`, so a write never leaves the mapping (no panic on a row past its end).
fn scanout(var: &VarInfo, line_length: u32, smem_len: u32, bytes: usize) -> Result<Scanout, String> {
    let (xres, yres) = (var.xres as usize, var.yres as usize);
    if xres == 0 || yres == 0 {
        return Err(format!("the screen is {xres}x{yres}"));
    }
    if var.bits_per_pixel as usize != bytes * 8 {
        return Err(format!("{} bits per pixel, the copy writes {}", var.bits_per_pixel, bytes * 8));
    }
    let row = xres * bytes;
    let mem = smem_len as usize;
    let place = |stride: usize| -> Option<Scanout> {
        let visible = (var.yoffset as usize).checked_mul(stride)?.checked_add((var.xoffset as usize).checked_mul(bytes)?)?;
        let end = visible.checked_add(stride.checked_mul(yres)?)?;
        (end <= mem && var.xoffset as usize * bytes + row <= stride).then_some(Scanout { stride, visible })
    };
    let kernel = line_length as usize;
    if kernel >= row {
        return place(kernel).ok_or_else(|| format!("{yres} rows of {kernel} bytes at offset {}x{} do not fit {mem} bytes", var.xoffset, var.yoffset));
    }
    let real = (var.xres_virtual as usize).max(xres) * bytes;
    place(real).ok_or_else(|| format!("line length {kernel} is shorter than a row ({row}), and {yres} rows of {real} bytes at offset {}x{} do not fit {mem} bytes", var.xoffset, var.yoffset))
}

impl Fb {
    #[allow(clippy::too_many_arguments)]
    fn open(path: &str, mode: Option<(u32, u32, u32)>, vsync: bool, bgr: bool, trace_startup: bool, positioned: bool, turn: Turn, save_fb: bool) -> Result<Fb, String> {
        if trace_startup { startup_step("opening framebuffer"); }
        let file = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("{path}: {e}"))?;
        let fd = file.as_raw_fd();
        let (width, height, stride, visible, format, map_len, vsync) = match mode {
            Some((w, h, bits)) => {
                let format = if bits == 16 { Format::Rgb565 } else { Format::Bits32 { r: 16, g: 8, b: 0, alpha: 0xff00_0000 } };
                let stride = w as usize * format.bytes();
                (w, h, stride, 0, format, stride * h as usize, false)
            }
            None => {
                let mut var = VarInfo::default();
                // SAFETY: both ioctls only write into the struct given, which is at least as large as the kernel's.
                let mut fix = FixInfo { id: [0; 16], smem_start: 0, smem_len: 0, kind: 0, type_aux: 0, visual: 0, xpanstep: 0, ypanstep: 0, ywrapstep: 0, line_length: 0, rest: [0; 32] };
                if trace_startup { startup_step("reading variable framebuffer info"); }
                if unsafe { libc::ioctl(fd, FBIOGET_VSCREENINFO as _, &mut var as *mut VarInfo) } != 0 {
                    return Err(format!("{path}: FBIOGET_VSCREENINFO: {}", std::io::Error::last_os_error()));
                }
                if trace_startup { startup_step("FBIOGET_VSCREENINFO returned"); }
                if trace_startup { startup_step("reading fixed framebuffer info"); }
                if unsafe { libc::ioctl(fd, FBIOGET_FSCREENINFO as _, &mut fix as *mut FixInfo) } != 0 {
                    return Err(format!("{path}: FBIOGET_FSCREENINFO: {}", std::io::Error::last_os_error()));
                }
                if trace_startup { startup_step("FBIOGET_FSCREENINFO returned"); }
                let format = Format::from_var(&var).ok_or_else(|| format!("{path}: {} bits per pixel", var.bits_per_pixel))?;
                eprintln!(
                    "pocket-fb: {}x{} virtual {}x{} offset {} {} bits r{} g{} b{} a{}/{} line {} mem {}",
                    var.xres, var.yres, var.xres_virtual, var.yres_virtual, var.yoffset, var.bits_per_pixel, var.red.offset, var.green.offset, var.blue.offset, var.transp.offset, var.transp.length, fix.line_length, fix.smem_len
                );
                let scan = scanout(&var, fix.line_length, fix.smem_len, format.bytes()).map_err(|e| format!("{path}: unusable screen geometry: {e}"))?;
                if scan.stride != fix.line_length as usize {
                    eprintln!("pocket-fb: the kernel's line length {} is shorter than a {}-pixel row: using the scanout stride {} ({}x{} pages in {} bytes)", fix.line_length, var.xres, scan.stride, var.xres_virtual.max(var.xres), var.yres_virtual.max(var.yres), fix.smem_len);
                }
                (var.xres, var.yres, scan.stride, scan.visible, format, fix.smem_len as usize, vsync)
            }
        };
        let format = match (bgr, format) {
            (true, Format::Bits32 { r, g, b, alpha }) => Format::Bits32 { r: b, g, b: r, alpha },
            (_, f) => f,
        };
        let need = visible + stride * height as usize;
        if map_len < need {
            return Err(format!("{path}: {map_len} bytes, the visible page needs {need}"));
        }
        let (cols, rows) = (width, height);
        let (width, height) = turn.screen((cols, rows));
        if turn != Turn::None {
            eprintln!("pocket-fb: panel {cols}x{rows} turned {turn:?}: the screen is {width}x{height}");
        }
        if positioned {
            // Rockchip 4.4 can block in the GEM mmap path. fb_write uses the driver's kernel mapping instead.
            startup_step("using positioned framebuffer writes without mapping or mode changes");
            return Ok(Fb {
                file, map: std::ptr::null_mut(), map_len, width, height, cols, rows, turn, turn_row: Vec::new(), stride, visible, format,
                vsync: false, write_buffer: Some(vec![0; need - visible]), wrote_frame: false,
                saved: Vec::new(), blanked: false, plain_file: mode.is_some(), found: None,
            });
        }
        if trace_startup { startup_step("mapping framebuffer"); }
        // SAFETY: a shared mapping of the whole framebuffer; `map` is only used within `map_len`, unmapped in Drop.
        let map = unsafe { libc::mmap(std::ptr::null_mut(), map_len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
        if map == libc::MAP_FAILED {
            return Err(format!("{path}: mmap: {}", std::io::Error::last_os_error()));
        }
        let map = map.cast::<u8>();
        if trace_startup { startup_step("framebuffer mmap returned"); }
        // `--no-save-fb` (BaseOS: nothing to hand the screen back to): no read of uncached framebuffer memory, nothing put back.
        let saved = if save_fb {
            if trace_startup { startup_step("copying framebuffer contents"); }
            // SAFETY: `need <= map_len`, checked above.
            unsafe { std::slice::from_raw_parts(map.add(visible), need - visible) }.to_vec()
        } else {
            Vec::new()
        };
        if trace_startup { startup_step("framebuffer snapshot ready"); }
        let found = if mode.is_some() {
            None
        } else {
            if trace_startup { startup_step("reading framebuffer mode for handover"); }
            let found = Self::read_pan(fd);
            if trace_startup { startup_step("framebuffer mode read returned"); }
            found
        };
        Ok(Fb { file, map, map_len, width, height, cols, rows, turn, turn_row: Vec::new(), stride, visible, format, vsync, write_buffer: None, wrote_frame: false, saved, blanked: false, plain_file: mode.is_some(), found })
    }

    /// The page that showed when we came shows again (after the GPU, whose flips leave the pan where the last one was).
    fn restore_pan(&mut self) {
        if self.write_buffer.is_some() {
            return;
        }
        if let Some(var) = self.found.as_mut() {
            // SAFETY: FBIOPAN_DISPLAY reads the struct given, which is the kernel's own from FBIOGET_VSCREENINFO.
            if unsafe { libc::ioctl(self.file.as_raw_fd(), FBIOPAN_DISPLAY as _, var as *mut VarInfo) } != 0 {
                eprintln!("pocket-fb: the page we found ({}) couldn't be put back: {}", var.yoffset, std::io::Error::last_os_error());
            }
        }
        self.follow_pan();
    }

    /// Where the visible page is now: the GPU's flips move it.
    fn follow_pan(&mut self) {
        if self.plain_file || self.write_buffer.is_some() {
            return;
        }
        self.set_visible_pan(Self::read_pan(self.file.as_raw_fd()));
    }

    fn read_pan(fd: RawFd) -> Option<VarInfo> {
        let mut var = VarInfo::default();
        // SAFETY: the ioctl only writes into the struct given.
        (unsafe { libc::ioctl(fd, FBIOGET_VSCREENINFO as _, &mut var as *mut VarInfo) } == 0).then_some(var)
    }

    fn set_visible_pan(&mut self, var: Option<VarInfo>) {
        let Some(var) = var else { return };
        let visible = var.yoffset as usize * self.stride + var.xoffset as usize * self.format.bytes();
        if visible + self.stride * self.rows as usize <= self.map_len {
            self.visible = visible;
        }
    }

    /// Captures the currently visible framebuffer page (`(byte_offset, bytes)`) so a native port's
    /// swapchain page overwritten by a CPU-copied overlay (such as the pause menu) can be restored verbatim.
    fn snapshot_visible(&self) -> Option<(usize, Vec<u8>)> {
        let page_len = self.stride.checked_mul(self.rows as usize)?;
        if page_len == 0 {
            return None;
        }
        let end = self.visible.checked_add(page_len)?;
        if end > self.map_len {
            return None;
        }
        if let Some(buf) = self.write_buffer.as_ref() {
            let mut snap = vec![0u8; page_len];
            if self.file.read_exact_at(&mut snap, self.visible as u64).is_ok() {
                return Some((self.visible, snap));
            }
            return (buf.len() == page_len).then(|| (self.visible, buf.clone()));
        }
        if self.map.is_null() {
            return None;
        }
        let mut snap = vec![0u8; page_len];
        // SAFETY: `visible + page_len <= map_len` and `!self.map.is_null()` were checked above.
        unsafe { std::ptr::copy_nonoverlapping(self.map.add(self.visible), snap.as_mut_ptr(), page_len) };
        Some((self.visible, snap))
    }

    /// Writes a previously snapshotted page back to its exact framebuffer byte offset.
    fn restore_page(&mut self, offset: usize, bytes: &[u8]) -> bool {
        let Some(page_len) = self.stride.checked_mul(self.rows as usize) else {
            return false;
        };
        if page_len == 0 || bytes.len() != page_len {
            return false;
        }
        if offset.checked_add(bytes.len()).is_none_or(|end| end > self.map_len) {
            return false;
        }
        if let Some(buf) = self.write_buffer.as_mut() {
            if buf.len() == bytes.len() {
                buf.copy_from_slice(bytes);
            }
            return self.file.write_all_at(bytes, offset as u64).is_ok();
        }
        if self.map.is_null() {
            return false;
        }
        // SAFETY: `offset + bytes.len() <= map_len` and `!self.map.is_null()` were checked above.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.map.add(offset), bytes.len()) };
        true
    }

    /// The pixel in the middle of the visible page as (r, g, b); None for a format this doesn't read.
    fn middle_pixel(&mut self) -> Option<(u8, u8, u8)> {
        self.follow_pan();
        let Format::Bits32 { r, g, b, .. } = self.format else { return None };
        let at = self.visible + self.stride * (self.rows as usize / 2) + (self.cols as usize / 2) * 4;
        // SAFETY: inside the visible page, which `follow_pan` and `open` keep inside the mapping. Volatile: the GPU writes there.
        let v = unsafe { self.map.add(at).cast::<u32>().read_volatile() };
        Some(((v >> r) as u8, (v >> g) as u8, (v >> b) as u8))
    }

    fn wait_vsync(&mut self) {
        if !self.vsync {
            return;
        }
        let mut crtc: u32 = 0;
        // SAFETY: the ioctl reads one u32.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), FBIO_WAITFORVSYNC as _, &mut crtc as *mut u32) } != 0 {
            eprintln!("pocket-fb: no vsync from this framebuffer: {}", std::io::Error::last_os_error());
            self.vsync = false;
        }
    }

    /// A client's XRGB8888 picture, top left, to the visible page. What is larger than the screen is cut; `height` rows.
    /// False: the picture did not reach the framebuffer.
    fn show(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize) -> bool {
        if self.blanked {
            return false;
        }
        self.wait_vsync();
        let rows = height.min(self.height) as usize;
        let columns = width.min(self.width) as usize;
        let row_bytes = columns * self.format.bytes();
        // `scanout` keeps a row inside the stride; a geometry that slipped past it drops the frame, never the bridge.
        if self.turn == Turn::None && row_bytes > self.stride {
            return false;
        }
        let out = match self.write_buffer.as_mut() {
            Some(buffer) => &mut buffer[..],
            // SAFETY: Fb::open and set_visible_pan keep the complete visible page within the mapping.
            None => unsafe { std::slice::from_raw_parts_mut(self.map.add(self.visible), self.stride * self.rows as usize) },
        };
        if self.turn != Turn::None {
            if pixels.len() < stride * rows.saturating_sub(1) + columns * 4 { return false; }
            turn_into(self.turn, self.format, pixels, stride, (columns, rows), (self.width as usize, self.height as usize), self.stride, &mut self.turn_row, out);
        } else {
            for y in 0..rows {
                let Some(src) = pixels.get(y * stride..y * stride + columns * 4) else { return false };
                convert_row(self.format, src, &mut out[y * self.stride..y * self.stride + row_bytes]);
            }
        }
        if let Some(buffer) = self.write_buffer.as_ref().filter(|_| rows != 0 && row_bytes != 0) {
            if !self.wrote_frame { startup_step("writing first framebuffer frame with pwrite"); }
            // Only the panel rectangle the picture covers (turned, its columns are panel rows): what lies outside it stays.
            let bpp = self.format.bytes();
            let (row0, rows, col0, cols) = self.turn.panel_rect((columns, rows), (self.width as usize, self.height as usize));
            let (first, row_bytes) = (col0 * bpp, cols * bpp);
            let result = if first == 0 && row_bytes == self.stride {
                self.file.write_all_at(&buffer[row0 * self.stride..(row0 + rows) * self.stride], (self.visible + row0 * self.stride) as u64)
            } else {
                (row0..row0 + rows).try_for_each(|y| {
                    let offset = y * self.stride + first;
                    self.file.write_all_at(&buffer[offset..offset + row_bytes], (self.visible + offset) as u64)
                })
            };
            if let Err(e) = result {
                startup_step(&format!("framebuffer pwrite failed: {e}"));
                STOP.store(true, Ordering::Relaxed);
                return false;
            } else if !self.wrote_frame {
                startup_step("first framebuffer pwrite returned");
                self.wrote_frame = true;
            }
        }
        true
    }

    /// Put fbdev back on the panel after EmulationStation releases KMS, on hosts using the mapped backend.
    fn take(&mut self) {
        let Some(mut var) = self.found else { return };
        startup_step("unblanking framebuffer (FBIOBLANK)");
        self.blank(false);
        let fd = self.file.as_raw_fd();
        var.rest[1] = FB_ACTIVATE_NOW_FORCE;
        startup_step("setting framebuffer mode (FBIOPUT_VSCREENINFO)");
        // SAFETY: both ioctls use the kernel's framebuffer geometry in var.
        let put = unsafe { libc::ioctl(fd, FBIOPUT_VSCREENINFO as _, &mut var as *mut VarInfo) };
        let put = if put == 0 { "ok".to_string() } else { std::io::Error::last_os_error().to_string() };
        startup_step(&format!("FBIOPUT_VSCREENINFO returned: {put}"));
        var.rest[1] = 0;
        startup_step("panning framebuffer (FBIOPAN_DISPLAY)");
        let pan = unsafe { libc::ioctl(fd, FBIOPAN_DISPLAY as _, &mut var as *mut VarInfo) };
        let pan = if pan == 0 { "ok".to_string() } else { std::io::Error::last_os_error().to_string() };
        eprintln!("pocket-fb: take the screen: mode set {put}, pan {pan}");
        startup_step("reading framebuffer pan");
        self.follow_pan();
        startup_step("framebuffer handover returned");
    }

    fn blank(&mut self, off: bool) {
        self.blanked = off;
        if self.write_buffer.is_some() {
            return;
        }
        let level = if off { FB_BLANK_POWERDOWN } else { FB_BLANK_UNBLANK };
        // SAFETY: FBIOBLANK takes the level by value. A file instead of a device answers with an error, which is fine.
        let _ = unsafe { libc::ioctl(self.file.as_raw_fd(), FBIOBLANK as _, level) };
    }
}

impl Drop for Fb {
    fn drop(&mut self) {
        if self.write_buffer.is_some() { return; }
        if self.blanked {
            self.blank(false);
        }
        // SAFETY: `saved` was read from this very range (or is empty: `--no-save-fb`); the mapping lives until the munmap below.
        unsafe {
            if !self.saved.is_empty() && self.visible + self.saved.len() <= self.map_len {
                std::ptr::copy_nonoverlapping(self.saved.as_ptr(), self.map.add(self.visible), self.saved.len());
            }
            libc::munmap(self.map.cast(), self.map_len);
        }
    }
}

// ---- The Wayland side ----

#[derive(Clone)]
enum Obj {
    Display,
    /// `gpu`: whether `DMABUF_GLOBAL` was announced here (`Some`), and still is.
    Registry { gpu: Option<bool> },
    Compositor,
    Shm,
    Pool { pool: usize },
    Buffer(Buffer),
    Dmabuf,
    /// A GPU buffer being described (`Client::params`, under the same id).
    Params,
    GpuBuffer(Rc<DmaBuf>),
    Surface(u32),
    Region,
    Callback,
    WmBase,
    Positioner,
    XdgSurface { surface: u32 },
    Toplevel { surface: u32 },
}

#[derive(Clone, Copy)]
struct Buffer {
    pool: usize,
    offset: usize,
    width: u32,
    height: u32,
    stride: usize,
}

/// A `wl_buffer` that holds no picture: a GPU buffer that was refused after the client had its id.
const NO_PICTURE: Buffer = Buffer { pool: usize::MAX, offset: 0, width: 0, height: 0, stride: 0 };

/// `zwp_linux_buffer_params_v1`: a GPU buffer as far as the client has described it.
#[derive(Default)]
struct Params {
    plane: Option<Plane>,
    /// The planes named, one bit each. Only the first is of use here.
    named: u8,
    used: bool,
}

struct Plane {
    fd: OwnedFd,
    offset: u32,
    stride: u32,
    modifier: u64,
}

/// A client's picture in the GPU's memory. The descriptor is its own and closes with the last reference: the client's object, a
/// surface that shows it or waits for it. Nothing else may hold one.
struct DmaBuf {
    /// Never used twice: the key of its texture (`Server::imports`).
    serial: u64,
    fd: OwnedFd,
    offset: u32,
    stride: u32,
    fourcc: u32,
    size: (u32, u32),
    y_invert: bool,
    owner: Rc<GpuBuffers>,
}

/// One client's GPU buffers: those alive hold a reference each.
#[derive(Default)]
struct GpuBuffers {
    /// A refusal was said in the log: once per client, whatever it sends.
    refused: Cell<bool>,
}

impl GpuBuffers {
    fn refuse(&self, why: &str) {
        if !self.refused.replace(true) {
            eprintln!("pocket-fb: a GPU picture was refused: {why}");
        }
    }
}

impl DmaBuf {
    /// The buffer `plane` and a `create` request describe, or why this bridge doesn't take it. The driver sees only what passes.
    fn new(plane: Plane, size: (u32, u32), fourcc: u32, flags: u32, owner: &Rc<GpuBuffers>) -> Result<DmaBuf, String> {
        let (w, h) = size;
        let Plane { fd, offset, stride, modifier } = plane;
        if !(1..=MAX_GPU_SIDE).contains(&w) || !(1..=MAX_GPU_SIDE).contains(&h) {
            return Err(format!("{w}x{h}"));
        }
        if !DMABUF_FORMATS.contains(&fourcc) || modifier != DRM_FORMAT_MOD_LINEAR || flags & !DMABUF_Y_INVERT != 0 {
            return Err(format!("format 0x{fourcc:x}, modifier 0x{modifier:x}, flags {flags}"));
        }
        if stride < w * 4 || stride % 4 != 0 {
            return Err(format!("{stride} bytes per row for {w} pixels"));
        }
        let end = u64::from(offset) + u64::from(stride) * u64::from(h);
        // SAFETY: a seek on our own descriptor; the kernel's answer for a dma-buf is its size, for a pipe an error.
        let len = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) };
        if end > i32::MAX as u64 || (len >= 0 && end > len as u64) {
            return Err(format!("{h} rows of {stride} bytes at {offset} in {len} bytes"));
        }
        if Rc::strong_count(owner) > MAX_GPU_BUFFERS {
            return Err(format!("more than {MAX_GPU_BUFFERS} at once"));
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(DmaBuf { serial: NEXT.fetch_add(1, Ordering::Relaxed), fd, offset, stride, fourcc, size, y_invert: flags & DMABUF_Y_INVERT != 0, owner: owner.clone() })
    }

    /// Whether the GPU is through with drawing it: the kernel's fence on the memory. An error counts too, or the loop would spin on it.
    fn finished(&self) -> bool {
        let mut p = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one live pollfd; no waiting.
        unsafe { libc::poll(&mut p, 1, 0) > 0 }
    }
}

/// A GPU buffer's texture, made at most once. The buffer is not kept alive by it.
struct Import {
    /// None: the driver refused it.
    texture: Option<glow::Texture>,
    buffer: Weak<DmaBuf>,
}

type Imports = HashMap<u64, Import>;

/// The buffer's texture, made now if it is the first time. None, said in the log, when the driver doesn't take it.
fn import(gl: &Presenter, api: &DmabufApi, imports: &mut Imports, b: &Rc<DmaBuf>) -> Option<glow::Texture> {
    if let Some(known) = imports.get(&b.serial) {
        return known.texture;
    }
    let desc = DmabufDesc { fd: b.fd.as_fd(), fourcc: b.fourcc, size: b.size, stride: b.stride, offset: b.offset, modifier: DRM_FORMAT_MOD_LINEAR };
    // SAFETY: the presenter's context is current on this thread, the only one that draws, and `api` was loaded from it.
    let texture = unsafe { api.texture(&gl.egl, &desc) }.map_err(|e| b.owner.refuse(&e)).ok();
    imports.insert(b.serial, Import { texture, buffer: Rc::downgrade(b) });
    texture
}

/// The renderer draws the buffer from here on, without a copy. False: it doesn't, the driver refused it.
fn bind_buffer(gl: &Presenter, api: Option<&DmabufApi>, imports: &mut Imports, layer: &mut brick_picture::Layer, b: &Rc<DmaBuf>) -> bool {
    let Some(texture) = api.and_then(|api| import(gl, api, imports, b)) else { return false };
    layer.bind_texture(texture, b.size.0, b.size.1, b.size, b.y_invert);
    true
}

/// `--dmabuf`, where the GPU can do it: said once in the log either way.
fn load_dmabuf(wanted: bool, gl: Option<&Presenter>) -> Option<DmabufApi> {
    if !wanted {
        return None;
    }
    match gl.map_or_else(|| Err("no GPU path".to_string()), |gl| DmabufApi::load(&gl.egl)) {
        Ok(api) => {
            eprintln!("pocket-fb: games may hand over GPU pictures");
            Some(api)
        }
        Err(e) => {
            eprintln!("pocket-fb: --dmabuf off: {e}");
            None
        }
    }
}

struct Pool {
    fd: OwnedFd,
    map: *mut u8,
    len: usize,
}

impl Pool {
    fn map(fd: &OwnedFd, len: usize) -> Option<*mut u8> {
        // SAFETY: a read-only shared mapping of the client's pool; every read checks against `len` (`Pool::bytes`).
        let map = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        (map != libc::MAP_FAILED).then_some(map.cast())
    }

    fn bytes(&self, b: &Buffer) -> Option<&[u8]> {
        let end = b.offset.checked_add(b.stride.checked_mul(b.height as usize)?)?;
        // SAFETY: inside the mapping. The client can write to it while we read, which only ever tears a picture.
        (end <= self.len).then(|| unsafe { std::slice::from_raw_parts(self.map.add(b.offset), end - b.offset) })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: mapped by `Pool::map` with this length.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

/// A window (an xdg_toplevel's surface), or a surface without a role yet.
struct Surface {
    pending: Option<Option<u32>>,
    /// The buffer on show or next up, a client's wl_buffer id.
    current: Option<u32>,
    frames: Vec<u32>,
    toplevel: Option<u32>,
    xdg_surface: Option<u32>,
    app_id: String,
    configured: bool,
    /// Configured but no picture yet: it takes the screen with its first one, as under sway (a window without a buffer isn't
    /// mapped). pocket-core opens its window at once and draws only after the launch animation's hold; taking the screen at the
    /// configure froze that animation, whose frame callbacks stopped (seen on the Brick, 2026-11-03).
    waiting_map: bool,
    /// The sway container id, as in GET_TREE and `[con_id=N]`.
    con: i64,
    /// This surface among all surfaces ever made (`next_surface`): what the GPU's texture holds (`brick_gl::Presenter::upload_rows`).
    id: u64,
    /// Rows said changed (`damage`, `damage_buffer`) since the last commit, and whether anything was said at all.
    asked: Rows,
    said: bool,
    /// Rows changed since this surface's picture last went into the GPU's texture. A picture nobody said anything about is all new.
    changed: Rows,
    /// `current` when it is a GPU buffer.
    gpu: Option<Rc<DmaBuf>>,
    /// GPU buffers handed over that the GPU may still draw, oldest first (`Client::latch`), with their ids.
    queued: VecDeque<(u32, Rc<DmaBuf>)>,
}

impl Surface {
    fn holds(&self, b: &Rc<DmaBuf>) -> bool {
        self.gpu.iter().chain(self.queued.iter().map(|(_, q)| q)).any(|x| Rc::ptr_eq(x, b))
    }

    /// The GPU buffer on show, taken off with its id.
    fn take_gpu(&mut self) -> Option<(u32, Rc<DmaBuf>)> {
        self.gpu.take().and_then(|b| Some((self.current.take()?, b)))
    }
}

impl Default for Surface {
    fn default() -> Surface {
        Surface {
            pending: None,
            current: None,
            frames: Vec::new(),
            toplevel: None,
            xdg_surface: None,
            app_id: String::new(),
            configured: false,
            waiting_map: false,
            con: 0,
            id: next_surface(),
            asked: Rows::none(),
            said: false,
            changed: Rows::All,
            gpu: None,
            queued: VecDeque::new(),
        }
    }
}

fn next_surface() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The rows of a `damage` or `damage_buffer` request (x, y, width, height; pocket-fb's surfaces are at scale 1, so both are the same).
fn damaged_rows(body: &[u8]) -> Option<(u32, u32)> {
    let (y, h) = (word(body, 4)? as i32, word(body, 12)? as i32);
    let top = y.max(0) as u32;
    let end = (i64::from(y) + i64::from(h.max(0))).clamp(0, i64::from(u32::MAX)) as u32;
    Some((top, end))
}

struct Client {
    stream: UnixStream,
    /// Cached peer PID from `SO_PEERCRED` at accept time (avoids per-frame getsockopt syscalls
    /// and remains available in `drop_dead` after the client disconnects).
    pid: Option<i32>,
    objects: HashMap<u32, Obj>,
    pools: Vec<Option<Pool>>,
    surfaces: HashMap<u32, Surface>,
    input: Vec<u8>,
    fds: Vec<OwnedFd>,
    output: Vec<u8>,
    serial: u32,
    dead: bool,
    /// By the id of their `Obj::Params`.
    params: HashMap<u32, Params>,
    gpu_buffers: Rc<GpuBuffers>,
    /// The next id for an object made here: each one more than the last, as the libraries insist.
    next_server_id: u32,
}

fn word(body: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?))
}

fn wl_string(body: &[u8], at: usize) -> Option<String> {
    let n = word(body, at)? as usize;
    let s = body.get(at + 4..(at + 4 + n).checked_sub(1)?)?;
    Some(String::from_utf8_lossy(s).into_owned())
}

impl Client {
    fn new(stream: UnixStream) -> Client {
        stream.set_nonblocking(true).ok();
        let pid = peer_pid(&stream);
        Client { stream, pid, objects: HashMap::from([(1, Obj::Display)]), pools: Vec::new(), surfaces: HashMap::new(), input: Vec::new(), fds: Vec::new(), output: Vec::new(), serial: 0, dead: false, params: HashMap::new(), gpu_buffers: Rc::default(), next_server_id: FIRST_SERVER_ID }
    }

    fn send(&mut self, obj: u32, opcode: u16, payload: &[u8]) {
        self.output.extend_from_slice(&obj.to_le_bytes());
        self.output.extend_from_slice(&opcode.to_le_bytes());
        self.output.extend_from_slice(&((8 + payload.len()) as u16).to_le_bytes());
        self.output.extend_from_slice(payload);
    }

    /// Forgets an object the client destroyed. Its id is free again, unless it was ours.
    fn delete(&mut self, id: u32) {
        self.objects.remove(&id);
        if id < FIRST_SERVER_ID {
            self.send(1, 1, &id.to_le_bytes());
        }
    }

    /// The answer to `create`: a `wl_buffer` for `buffer`, or that there is none. None when the ids are used up.
    fn created(&mut self, params: u32, buffer: Option<Rc<DmaBuf>>) -> Option<()> {
        match buffer {
            Some(b) => {
                let id = self.next_server_id;
                self.next_server_id = id.checked_add(1)?;
                self.objects.insert(id, Obj::GpuBuffer(b));
                self.send(params, 0, &id.to_le_bytes());
            }
            None => self.send(params, 1, &[]),
        }
        Some(())
    }

    /// GPU buffers a surface let go of are the client's again: one release each, unless a surface still has it or its id went to
    /// something else meanwhile.
    fn give_back(&mut self, gone: &[(u32, Rc<DmaBuf>)]) {
        for (i, (id, b)) in gone.iter().enumerate() {
            let said = gone[..i].iter().any(|(_, other)| Rc::ptr_eq(other, b));
            let held = self.surfaces.values().any(|s| s.holds(b));
            let its_own = matches!(self.objects.get(id), Some(Obj::GpuBuffer(o)) if Rc::ptr_eq(o, b));
            if !said && !held && its_own {
                self.send(*id, 0, &[]);
            }
        }
    }

    /// The newest finished picture waiting on `surface` becomes the one on show; it and those before it leave the queue, and what is
    /// no longer needed goes back to the client. False when the GPU is still busy with the oldest.
    fn latch(&mut self, surface: u32) -> bool {
        let Some(s) = self.surfaces.get_mut(&surface) else { return false };
        let ready = s.queued.iter().take_while(|(_, b)| b.finished()).count();
        let mut gone: Vec<_> = s.queued.drain(..ready).collect();
        let Some((id, newest)) = gone.pop() else { return false };
        gone.extend(s.take_gpu());
        let memory = s.current.replace(id);
        s.gpu = Some(newest);
        if let Some(old) = memory.filter(|old| matches!(self.objects.get(old), Some(Obj::Buffer(_)))) {
            self.send(old, 0, &[]);
        }
        self.give_back(&gone);
        true
    }

    fn flush(&mut self) {
        while !self.output.is_empty() {
            match self.stream.write(&self.output) {
                Ok(0) => break,
                Ok(n) => {
                    self.output.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => {
                    self.dead = true;
                    break;
                }
            }
        }
    }

    /// Reads what is there, the file descriptors that come along (wl_shm.create_pool) included.
    fn receive(&mut self) {
        let mut data = [0u8; 16384];
        // SAFETY: only arithmetic on the length.
        const ROOM: usize = unsafe { libc::CMSG_SPACE((MAX_FDS * 4) as _) } as usize;
        let mut control = [0u64; ROOM.div_ceil(8)];
        loop {
            let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
            // SAFETY: a zeroed msghdr is valid; the pointers set stay valid across the call.
            let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = std::mem::size_of_val(&control) as _;
            // SAFETY: as above.
            let n = unsafe { libc::recvmsg(self.stream.as_raw_fd(), &mut msg, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != ErrorKind::WouldBlock && e.kind() != ErrorKind::Interrupted {
                    self.dead = true;
                }
                return;
            }
            if n == 0 {
                self.dead = true;
                return;
            }
            // SAFETY: walking the control messages recvmsg just filled in, with the libc macros.
            unsafe {
                let mut c = libc::CMSG_FIRSTHDR(&msg);
                while !c.is_null() {
                    if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                        let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                        let fds = libc::CMSG_DATA(c).cast::<RawFd>();
                        for i in 0..count {
                            self.fds.push(OwnedFd::from_raw_fd(fds.add(i).read_unaligned()));
                        }
                    }
                    c = libc::CMSG_NXTHDR(&msg, c);
                }
            }
            // More descriptors than a message may bring, or than this process can have: some are lost, and every request after
            // them would get another one's.
            if msg.msg_flags & libc::MSG_CTRUNC != 0 {
                self.dead = true;
                return;
            }
            self.input.extend_from_slice(&data[..n as usize]);
        }
    }
}

/// The start's two log lines about pictures: the first of a client's that reached the screen, and the first that is not
/// black. Pictures are looked at only until both are said.
#[derive(Default)]
struct FirstPicture {
    any: bool,
    bright: bool,
}

impl FirstPicture {
    fn wanted(&self) -> bool {
        !self.any || !self.bright
    }

    /// Whether the picture is not black, as far as anyone still asks. One in the GPU's own memory is not read back for it.
    fn look(&self, source: &Source) -> bool {
        match source {
            Source::Memory(pixels, b) if !self.bright => not_black(pixels, b.width as usize, b.height as usize, b.stride),
            _ => false,
        }
    }

    /// The picture is on the screen (after the swap or the copy that worked): the lines it is the first for. `stamp` is
    /// asked once for all of them, and not at all for a picture that is the first for nothing.
    fn shown(&mut self, bright: bool, way: &str, at: &str, stamp: impl FnOnce() -> String) -> Vec<String> {
        let mut lines = Vec::new();
        if !std::mem::replace(&mut self.any, true) {
            lines.push(format!("pocket-fb: first client picture on the screen ({way}, {at})"));
        }
        if bright && !std::mem::replace(&mut self.bright, true) {
            lines.push(format!("pocket-fb: first bright client picture ({way}, {at})"));
        }
        if !lines.is_empty() {
            let stamp = stamp();
            lines.iter_mut().for_each(|line| line.push_str(&stamp));
        }
        lines
    }
}

/// Whether any of 16x12 points spread over an XRGB8888 picture is not black.
fn not_black(pixels: &[u8], w: usize, h: usize, stride: usize) -> bool {
    (0..12).any(|j| (0..16).any(|i| {
        let at = (2 * j + 1) * h / 24 * stride + (2 * i + 1) * w / 32 * 4;
        pixels.get(at..at + 3).is_some_and(|p| p.iter().any(|v| *v != 0))
    }))
}

/// The picture a surface has on show.
enum Source<'a> {
    /// Shared memory: XRGB8888, blue in the first byte, top row first.
    Memory(&'a [u8], Buffer),
    Gpu(Rc<DmaBuf>),
}

impl Source<'_> {
    /// The picture as one number: the same for the same pixels. A GPU buffer isn't read, so all its pictures are one.
    fn number(&self) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut all = std::collections::hash_map::DefaultHasher::new();
        match self {
            Source::Memory(pixels, _) => pixels.hash(&mut all),
            Source::Gpu(b) => b.serial.hash(&mut all),
        }
        all.finish()
    }
}

impl Client {
    /// The pictures in all its buffers, also those that wait for their turn.
    fn buffered(&self) -> Vec<u64> {
        let source = |o: &Obj| match o {
            Obj::Buffer(b) => Some(Source::Memory(self.pools.get(b.pool)?.as_ref()?.bytes(b)?, *b)),
            Obj::GpuBuffer(b) => Some(Source::Gpu(b.clone())),
            _ => None,
        };
        self.objects.values().filter_map(source).map(|s| s.number()).collect()
    }

    fn source(&self, surface: u32) -> Option<Source<'_>> {
        let s = self.surfaces.get(&surface)?;
        if let Some(b) = &s.gpu {
            return Some(Source::Gpu(b.clone()));
        }
        let Some(Obj::Buffer(b)) = self.objects.get(&s.current?) else { return None };
        Some(Source::Memory(self.pools.get(b.pool)?.as_ref()?.bytes(b)?, *b))
    }
}

/// What a client's requests changed on the screen, for the main loop.
#[derive(Default)]
struct Effects {
    /// A surface was mapped: it takes the screen.
    mapped: Option<u32>,
    /// A surface committed a new picture.
    committed: Vec<u32>,
    /// A surface got a GPU buffer (`Surface::queued`).
    queued: Vec<u32>,
    /// A GPU buffer for the driver to look at, for these params: answered before the next request.
    import: Option<(u32, Rc<DmaBuf>)>,
}

/// What `request` has to know of the server.
struct Env {
    screen: (u32, u32),
    /// This client is offered `DMABUF_GLOBAL`.
    dmabuf: bool,
}

struct Server {
    fb: Fb,
    clients: HashMap<u64, Client>,
    /// Client and surface on the screen.
    focus: Option<(u64, u32)>,
    next_con: i64,
    next_client: u64,
    frames: u64,
    copy: Duration,
    worst: Duration,
    /// Of `copy` on the GPU's way: the picture into its texture, and the draw with the swap (which waits for a free page).
    upload: Duration,
    present: Duration,
    /// Pictures into the texture, and their rows (only the changed ones, `damage`).
    uploads: u64,
    uploaded_rows: u64,
    /// `POCKET_FB_SLOW_PAINT_MS` (the tests): each picture takes this much longer to show, as a slow screen would.
    slow_paint: Duration,
    /// The GPU's way to the screen (`--gl`); without it, the copy.
    gl: Option<Presenter>,
    /// Parameters (`window`, `gl_trust`) to re-open GL after a native port finishes (`suspend_gl`/`resume_gl`).
    gl_config: Option<(String, bool)>,
    /// GL was torn down for a native port (`pocket_port begin`) and must be re-opened on `pocket_port end` / `drop_dead`.
    gl_suspended: bool,
    /// `--gl-window pbuffer` on a computer: what was drawn also goes to the file, so a test can see it.
    gl_to_file: bool,
    pace: Pace,
    /// What the GPU draws by itself between the clients' pictures.
    anim: Option<Anim>,
    /// A page transition pocket-ui announced (`pocket_transition`): it starts with the window's next picture.
    next_page: Option<(Transition, u32)>,
    /// The window changed: the next picture crossfades from the one on show.
    cross_next: bool,
    /// Shaders and screen frames (`brick_picture`): the renderer of pocket-core, on the GPU's context. None without `--gl` or when it
    /// didn't compile; then `pocket_shaders` and `pocket_picture` answer no and games keep the CPU copy.
    picture: Option<brick_picture::Layer>,
    /// `picture` is still to be made (after the first frame or at the first `pocket_shaders`/`pocket_picture`): the GPU is
    /// up and nothing tried to compile the renderer yet.
    picture_pending: bool,
    /// The process that sent `pocket_picture`: its window is drawn by `picture`, the others by the plain presenter.
    picture_pid: Option<i32>,
    /// The picture on show was drawn by `picture`: a change of window then cuts instead of crossfading from a stale texture.
    shown_by_picture: bool,
    /// The peer of the IPC request being served.
    ipc_pid: Option<i32>,
    /// Over the game on the Brick (`pocket_overlay`): pocket-core's overlay (the FPS line, toasts, the volume bar) drawn over a game the
    /// renderer draws; its own GL context, made with the first texts. None: nothing over the game.
    hud: Option<(glow::Context, pocket_ui::overlay::Overlay, pocket_ui::overlay::Hud)>,
    /// Over a film (`pocket_overlay sub=` and `seek=`): its subtitle and the bar, made with the first of them.
    media: Option<(glow::Context, pocket_ui::pocket_media_host::overlay::Layer)>,
    /// SDL on stock TrimUI draws directly to the display, outside Wayland.
    native_port: Option<(i32, u64, i64)>,
    /// Visible `/dev/fb0` page captured once before CPU-copying the pause menu over a native port,
    /// restored on `raise(NATIVE_PORT)` so swapchain flips never strobe back to stale menu pixels.
    native_port_saved: Option<(usize, Vec<u8>)>,
    /// `pocket_tint`: the Soft look (`Look::multipliers`) of each sender's windows by its process id, drawn here instead of on its CPU.
    /// A sender says it only when it changes, so it stays until the last client of that process is gone.
    tints: HashMap<i32, [u32; 3]>,
    /// The CPU copy's buffers, kept from picture to picture (`CpuCopy`).
    cpu: CpuCopy,
    /// `--dmabuf`, for when GL comes back after a native port.
    dmabuf_wanted: bool,
    /// The GPU takes games' own buffers. Never without `gl`: the functions are its library's.
    dmabuf: Option<DmabufApi>,
    /// The textures of the clients' GPU buffers, by `DmaBuf::serial`.
    imports: Imports,
    /// Said in the log: a GPU picture nobody told us how to draw.
    said_unasked: bool,
    first_picture: FirstPicture,
    /// `pocket_quiet on`: the system goes to sleep and switches the panel off under us. Nothing is drawn or flipped until
    /// `pocket_quiet off`, or until `quiet_over` says that nobody will send it any more.
    quiet: Option<Quiet>,
    /// The game's GPU picture is drawn again then, for what changed over it, unless a new one came first (`restyle`).
    restyle_at: Option<Instant>,
    /// `pocket_private`: pocket-ui shows a secret, and nobody gets its window as a picture.
    private: Option<Private>,
}

/// A window with a secret on it (`Server::private_command`). It holds for every window of that process.
struct Private {
    pid: i32,
    start: u64,
    /// The sender counts up with every `on`. An answer that comes late never ends a newer one.
    generation: u64,
    /// What was on show before the first secret (`Server::on_show`): anybody could have it then.
    clean: HashSet<u64>,
    /// `off` was said: every picture the process had then, on show or in a buffer. Each may have the secret on it, so the
    /// first other one is the first without it.
    leaving: Option<HashSet<u64>>,
}

/// How long a new picture may take to bring a changed overlay or look along: longer than a game with 20 pictures a second needs, or
/// the extra drawing would cost a running one a refresh.
const RESTYLE_AFTER: Duration = Duration::from_millis(60);

struct Quiet {
    /// Who asked (process id and start time, so that a reused id doesn't count).
    asker: Option<(i32, u64)>,
    /// How long it has been quiet with the system awake. Not a time on the clock: on some H700 kernels that runs on through the
    /// sleep, and a quiet that is over at the first look after the wake would draw on a panel that is still off.
    awake: pocket_ui::proc::AwakeTime,
    /// What came meanwhile and uses the GPU or the panel (`waits_for_the_wake`), with who sent it: done at its end, in order.
    later: Vec<(Option<i32>, Option<Criteria>, String)>,
}

/// The longest quiet with the system awake: longer than pocket-ui gives its suspend command and the recovery after it
/// (`sleep`: 60 s and 10 s), so it only ends one whose `off` got lost.
const QUIET_LIMIT: Duration = Duration::from_secs(90);
/// As much as a quiet keeps for later; what comes after that is refused.
const QUIET_KEEPS: usize = 64;

/// In the quiet: `Some(true)` for what is kept for its end, `Some(false)` for what is refused (its sender wants the picture now),
/// None for what neither draws nor touches the GPU or the panel.
fn waits_for_the_wake(verb: &str) -> Option<bool> {
    match verb {
        "pocket_port" | "pocket_overlay" | "pocket_picture" | "output" | "focus" => Some(true),
        "pocket_shaders" | "pocket_picture_shot" | "pocket_picture_preview" | "pocket_transition" | "pocket_grab" => Some(false),
        _ => None,
    }
}

const NATIVE_PORT: (u64, u32) = (u64::MAX, 0);

fn live_start(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.get(stat.rfind(')')? + 2..)?.split_whitespace();
    if matches!(fields.next()?, "Z" | "X") { return None; }
    fields.nth(18)?.parse().ok()
}

/// How long the GPU crossfades from one window to another (the pause menu over a game, a game starting or ending).
const CROSSFADE: Duration = Duration::from_millis(150);

enum Moving {
    /// A page of pocket-ui slides and fades in, as `motion::Transition` does it on the CPU, the page colour given.
    Page(Transition, u32),
    Cross(Instant),
}

/// One animation of the GPU's, and how evenly its frames came (for the log: one line each).
struct Anim {
    moving: Moving,
    started: Instant,
    last: Instant,
    frames: u32,
    worst: Duration,
}

impl Anim {
    fn new(moving: Moving) -> Anim {
        let now = Instant::now();
        Anim { moving, started: now, last: now, frames: 0, worst: Duration::ZERO }
    }

    /// A new animation in `slot`; the one it replaces gets its line in the log.
    fn start(slot: &mut Option<Anim>, moving: Moving) {
        if let Some(old) = slot.take() {
            old.report("cut short by the next");
        }
        *slot = Some(Anim::new(moving));
    }

    fn report(&self, how: &str) {
        eprintln!("pocket-fb: gpu {}: {} frames in {:.0} ms, worst gap {:.2} ms, {how}", self.name(), self.frames, self.started.elapsed().as_secs_f64() * 1000.0, self.worst.as_secs_f64() * 1000.0);
    }

    /// The look at `now`; None once over.
    fn look(&self, now: Instant) -> Option<Look> {
        match &self.moving {
            Moving::Page(t, bg) => t.look(now).map(|(dx, dy, fade)| Look { shift: (dx, dy), fade, bg: *bg, mixing: 1.0 }),
            Moving::Cross(at) => {
                let p = (now - *at).as_secs_f32() / CROSSFADE.as_secs_f32();
                // Ease out, as the CPU's fades.
                (p < 1.0).then(|| Look { mixing: 1.0 - (1.0 - p) * (1.0 - p), ..Look::STILL })
            }
        }
    }

    fn name(&self) -> String {
        match &self.moving {
            Moving::Page(t, _) => format!("page {:?}", t.enter).to_lowercase(),
            Moving::Cross(_) => "window crossfade".into(),
        }
    }
}

/// How evenly pictures reached the screen while something moved: the gaps between frames under `MOVING`. A frame's whole cost,
/// whichever way it went, and the number to compare the copy and the GPU by. No allocation, on the frame path.
#[derive(Default)]
struct Pace {
    last: Option<Instant>,
    gaps: u64,
    total: Duration,
    /// Later than one refresh and a bit: a refresh was missed.
    late: u64,
    worst: Duration,
}

const MOVING: Duration = Duration::from_millis(100);
const LATE: Duration = Duration::from_millis(20);

impl Pace {
    fn frame(&mut self) {
        let now = Instant::now();
        if let Some(gap) = self.last.map(|l| now - l).filter(|g| *g < MOVING) {
            self.gaps += 1;
            self.total += gap;
            self.late += u64::from(gap > LATE);
            self.worst = self.worst.max(gap);
        }
        self.last = Some(now);
    }
}

impl Server {
    /// Handles every whole message in the client's buffer.
    fn handle(&mut self, key: u64) {
        let screen = self.screen();
        let Some(client) = self.clients.get_mut(&key) else { return };
        let env = Env { screen, dmabuf: self.gl.is_some() && self.dmabuf.is_some() && self.picture_pid.is_some() && self.picture_pid == client.pid };
        let mut fx = Effects::default();
        let mut at = 0;
        while let Some(head) = client.input.get(at..at + 8) {
            let id = u32::from_le_bytes(head[..4].try_into().unwrap());
            let opcode = u16::from_le_bytes(head[4..6].try_into().unwrap());
            let size = u16::from_le_bytes(head[6..8].try_into().unwrap()) as usize;
            if size < 8 {
                client.dead = true;
                break;
            }
            if client.input.len() < at + size {
                break;
            }
            // `create` asks the driver at once, and in the quiet nothing may: the client is read on from here at its end.
            if self.quiet.is_some() && opcode == 2 && matches!(client.objects.get(&id), Some(Obj::Params)) {
                break;
            }
            let body = client.input[at + 8..at + size].to_vec();
            at += size;
            let mut read = request(client, &env, &mut self.next_con, &mut fx, id, opcode, &body);
            if let Some((params, buffer)) = fx.import.take() {
                // Now, so the client knows before its first picture whether the GPU takes it, and hears it before any later answer.
                let taken = match (&self.gl, &self.dmabuf) {
                    (Some(gl), Some(api)) => import(gl, api, &mut self.imports, &buffer).is_some(),
                    _ => false,
                };
                read = client.created(params, taken.then_some(buffer));
            }
            if read.is_none() {
                eprintln!("pocket-fb: a client sent a request that doesn't read: object {id} opcode {opcode}");
                client.dead = true;
                break;
            }
        }
        client.input.drain(..at);
        if client.fds.len() > MAX_UNCLAIMED_FDS {
            eprintln!("pocket-fb: a client sent {} descriptors that no request takes", client.fds.len());
            client.dead = true;
        }
        // The answers go out before the screen work below, above all the release of the picture this commit replaced:
        // softbuffer waits for that release before it paints the next frame. Sent after the upload and the swap (~10 ms on
        // the Brick), pocket-ui's painting and ours ran one after the other, 13.7 + 9.7 ms a frame: two refreshes or three.
        // Sent now, pocket-ui paints the next frame into the released buffer while this one goes to the screen.
        client.flush();
        if fx.mapped.is_some() || !fx.committed.is_empty() {
            self.private_over(key);
        }
        if let Some(surface) = fx.mapped {
            self.raise(key, surface);
        }
        for surface in fx.committed {
            if self.focus == Some((key, surface)) {
                self.paint();
                self.send_frames(key, surface);
            }
        }
        for surface in fx.queued {
            self.latch_ready(key, surface);
        }
        if let Some(c) = self.clients.get_mut(&key) {
            c.flush();
        }
    }

    /// The newest GPU picture of the surface that is finished comes on the screen, if its window has it. An unfinished one never does:
    /// the page flip would wait for it, with the pause menu and the IPC behind it. The buffers go back before the drawing, on a dark
    /// screen and for a window out of sight as well: a game that gets none back stops.
    fn latch_ready(&mut self, key: u64, surface: u32) {
        let Some(c) = self.clients.get_mut(&key) else { return };
        if !c.latch(surface) {
            return;
        }
        c.flush();
        if c.surfaces.get_mut(&surface).is_some_and(|s| std::mem::take(&mut s.waiting_map)) {
            self.raise(key, surface);
        } else if self.focus == Some((key, surface)) {
            self.paint();
            self.send_frames(key, surface);
        }
    }

    /// The surfaces with a GPU picture waiting.
    fn waiting(&self) -> Vec<(u64, u32)> {
        self.clients.iter().flat_map(|(k, c)| c.surfaces.iter().filter(|(_, s)| !s.queued.is_empty()).map(|(id, _)| (*k, *id))).collect()
    }

    /// The descriptors to wake up for: the oldest waiting picture of each surface. A later one that is done first can't be shown
    /// before it, and would keep the loop awake.
    fn unfinished(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.clients.values().flat_map(|c| c.surfaces.values()).filter_map(|s| s.queued.front()).map(|(_, b)| b.fd.as_raw_fd())
    }

    /// Deletes the textures of buffers nobody has any more. In the quiet they wait for its end.
    fn sweep_imports(&mut self) {
        if self.quiet.is_none() {
            self.drop_imports(|i| i.buffer.strong_count() == 0);
        }
    }

    /// The Soft look of a process's windows (`pocket_tint`).
    fn tint_of(&self, pid: Option<i32>) -> [u32; 3] {
        pid.and_then(|p| self.tints.get(&p).copied()).unwrap_or(pocket_ui::brick_gl::NO_GAIN)
    }

    fn drop_imports(&mut self, which: impl Fn(&Import) -> bool) {
        let (gl, picture) = (&self.gl, &mut self.picture);
        self.imports.retain(|_, i| {
            if !which(i) {
                return true;
            }
            if let (Some(texture), Some(gl)) = (i.texture, gl) {
                use glow::HasContext as _;
                if let Some(layer) = picture.as_mut() {
                    layer.renderer().forget_texture(texture);
                }
                // SAFETY: the context is current on this thread and the texture is ours, made in `import`.
                unsafe { gl.egl.gl.delete_texture(texture) };
            }
            false
        });
    }

    /// The size of the screen the clients draw for: the mode on scan-out, else the framebuffer's. The one size for the clients'
    /// windows, the outputs and what the GPU draws; fb0 keeps the panel's size while a TV shows the picture.
    fn screen(&self) -> (u32, u32) {
        self.gl.as_ref().and_then(|gl| gl.egl.scanout_size()).map_or((self.fb.width, self.fb.height), |(w, h)| (w as u32, h as u32))
    }

    /// The screen's name over IPC: the connector `--output` chose while it scans out, else `FB-0`.
    fn output_name(&self) -> String {
        pocket_ui::brick_gbm::output_on_show().unwrap_or_else(|| "FB-0".into())
    }

    /// `--gl-window pbuffer` or a plain file: what the GPU drew goes to the file.
    fn drawn_to_file(&mut self) {
        let (w, h) = self.screen();
        if let Some(gl) = &self.gl {
            let drawn = gl.read_xrgb();
            self.fb.show(&drawn, w, h, w as usize * 4);
        }
    }

    /// Puts a window on the screen: its last picture, and the frame callbacks it was kept waiting for.
    fn raise(&mut self, key: u64, surface: u32) {
        if (key, surface) == NATIVE_PORT {
            if let Some((offset, bytes)) = self.native_port_saved.take() {
                self.fb.restore_page(offset, &bytes);
            }
            self.focus = Some(NATIVE_PORT);
            self.anim = None;
            self.next_page = None;
            self.cross_next = false;
            return;
        }
        // A window without a picture yet (focused over IPC before it drew) takes the screen with its first one.
        if let Some(sf) = self.clients.get_mut(&key).and_then(|c| c.surfaces.get_mut(&surface)) {
            if sf.current.is_none() {
                sf.waiting_map = true;
                return;
            }
        }
        // Another window: on the GPU its first picture crossfades from the one on show. Not from a native port (a PortMaster game,
        // pocket-core's direct way): it drew on the screen itself, our texture still holds what was on show before it.
        self.cross_next = self.gl.is_some() && !self.shown_by_picture && self.focus.is_some_and(|f| f != (key, surface) && f != NATIVE_PORT);
        self.focus = Some((key, surface));
        self.paint();
        self.send_frames(key, surface);
    }

    fn send_frames(&mut self, key: u64, surface: u32) {
        let Some(c) = self.clients.get_mut(&key) else { return };
        let Some(s) = c.surfaces.get_mut(&surface) else { return };
        let frames = std::mem::take(&mut s.frames);
        let now = monotonic_ms();
        for cb in frames {
            c.send(cb, 0, &now.to_le_bytes());
            c.send(1, 1, &cb.to_le_bytes());
            c.objects.remove(&cb);
        }
        c.flush();
    }

    /// Nothing reaches the screen after this returns: the GPU has finished what it was given and its last flip is through.
    fn quiet_on(&mut self) {
        self.anim = None;
        self.next_page = None;
        self.cross_next = false;
        if let Some(gl) = &self.gl {
            use glow::HasContext as _;
            // SAFETY: the context is current on this thread, the only one that draws.
            unsafe { gl.egl.gl.finish() };
            // KMS presents synchronously wait for their own flip event on the DRM card.
            if gl.egl.scanout_mode().is_none() {
                self.fb.wait_vsync();
            }
        }
        let asker = self.ipc_pid.and_then(|pid| Some((pid, live_start(pid)?)));
        // Asked again while it is quiet: what waits goes on waiting.
        let later = self.quiet.take().map_or_else(Vec::new, |q| q.later);
        self.quiet = Some(Quiet { asker, awake: pocket_ui::proc::AwakeTime::new(Instant::now()), later });
    }

    /// Draws again: what waited, then the picture of now (what the windows changed meanwhile is still marked as changed).
    fn quiet_off(&mut self) {
        let Some(quiet) = self.quiet.take() else { return };
        // A queued focus or unblank can draw before the final repaint below.
        if let Some(gl) = &mut self.gl {
            gl.resume_scanout();
        }
        let asked_by = self.ipc_pid;
        for (pid, criteria, action) in quiet.later {
            self.ipc_pid = pid;
            self.run_action(criteria.as_ref(), &action);
        }
        self.ipc_pid = asked_by;
        // The clients that asked for a GPU buffer meanwhile (`handle`).
        let waiting: Vec<u64> = self.clients.iter().filter(|(_, c)| !c.dead && !c.input.is_empty()).map(|(k, _)| *k).collect();
        for key in waiting {
            self.handle(key);
        }
        self.paint();
    }

    /// A quiet whose asker ended, or whose `off` never came: a pocket-ui that starts again must not find a frozen screen.
    /// Asked at every turn of the loop, at least once a second.
    fn quiet_over(&mut self, now: Instant) -> bool {
        self.quiet.as_mut().is_some_and(|q| q.awake.look(now) >= QUIET_LIMIT || q.asker.is_some_and(|(pid, start)| live_start(pid) != Some(start)))
    }

    fn stopping_scanout(&self) -> bool {
        STOP.load(Ordering::Relaxed) && self.gl.as_ref().is_some_and(|gl| gl.egl.scanout_mode().is_some())
    }

    fn paint(&mut self) {
        if self.quiet.is_some() || self.stopping_scanout() {
            return;
        }
        self.restyle_at = None;
        let Some((key, surface)) = self.focus else { return };
        // The rows this window changed since its picture last went into the texture: taken now, put back when it didn't.
        let Some((whose, changed)) = self.clients.get_mut(&key).and_then(|c| c.surfaces.get_mut(&surface)).map(|s| (s.id, std::mem::take(&mut s.changed))) else { return };
        let mut into_texture = false;
        self.paint_rows(key, surface, whose, &changed, &mut into_texture);
        if !into_texture {
            if let Some(s) = self.clients.get_mut(&key).and_then(|c| c.surfaces.get_mut(&surface)) {
                s.changed.union(&changed);
            }
        }
    }

    /// What is over the game, or its colours, changed. A game that stands still hands no GPU picture over again, so nothing else would
    /// bring the change on the screen; pictures in shared memory come with every refresh.
    fn restyle(&mut self) {
        let gpu = |(key, surface): (u64, u32)| self.clients.get(&key).and_then(|c| c.surfaces.get(&surface)).is_some_and(|s| s.gpu.is_some());
        if self.focus.is_some_and(gpu) && self.focus_uses_picture() {
            self.restyle_at.get_or_insert_with(|| Instant::now() + RESTYLE_AFTER);
        }
    }

    fn restyle_if_due(&mut self) {
        if self.restyle_at.is_some_and(|at| Instant::now() >= at) {
            self.restyle_at = None;
            self.paint();
        }
    }

    fn paint_rows(&mut self, key: u64, surface: u32, whose: u64, changed: &Rows, into_texture: &mut bool) {
        let (screen_w, screen_h) = self.screen();
        let mut to_file = false;
        let Some(c) = self.clients.get(&key) else { return };
        let Some(source) = c.source(surface) else { return };
        let t = Instant::now();
        std::thread::sleep(self.slow_paint);
        let mut lost = None;
        let gain = self.tint_of(c.pid);
        let bright = self.first_picture.look(&source);
        let mut seen = None;
        let by_picture = self.focus_uses_picture() && self.picture.as_ref().is_some_and(brick_picture::Layer::active);
        if let Source::Gpu(b) = &source {
            // Only the renderer reads these: the plain presenter takes blue for red and the first row for the top one.
            let (Some(gl), Some(layer), true) = (&self.gl, &mut self.picture, by_picture) else {
                if self.gl.is_some() && !std::mem::replace(&mut self.said_unasked, true) {
                    eprintln!("pocket-fb: a GPU picture without its pocket_picture; the last picture stays");
                }
                return;
            };
            if self.fb.blanked || !bind_buffer(gl, self.dmabuf.as_ref(), &mut self.imports, layer, b) {
                return;
            }
        }
        match self.gl.as_mut() {
            // A game with shaders or a frame: pocket-core's renderer draws its picture at the picture's own size, on the screen.
            Some(gl) if !self.fb.blanked && by_picture => {
                self.cross_next = false;
                self.next_page = None;
                self.anim = None;
                self.shown_by_picture = true;
                let layer = self.picture.as_mut().expect("checked above");
                let tint = self.hud.as_ref().map_or([1.0; 3], |(_, _, hud)| hud.tint);
                let drawn = match &source {
                    // pocket-core multiplied its Soft look into these already.
                    Source::Memory(pixels, b) => {
                        layer.set_tint(tint);
                        layer.draw(pixels, b.width, b.height, b.stride, (screen_w, screen_h))
                    }
                    Source::Gpu(_) => {
                        layer.set_tint(with_gain(tint, gain));
                        layer.draw_on((screen_w, screen_h))
                    }
                };
                if let (Ok(()), Some((hgl, overlay, hud))) = (&drawn, self.hud.as_mut()) {
                    overlay.draw_without_tint(hgl, hud, screen_w, screen_h);
                }
                if let (Ok(()), Some((mgl, media))) = (&drawn, self.media.as_mut()) {
                    media.draw(mgl, screen_w, screen_h);
                }
                let shown = drawn.and_then(|()| gl.egl.swap());
                if let Err(e) = shown {
                    lost = Some(e);
                } else {
                    to_file = self.gl_to_file;
                    seen = self.first_picture.wanted().then(|| gl.egl.on_screen()).flatten().map(|at| ("gl", at));
                }
            }
            Some(gl) if !self.fb.blanked => {
                let Source::Memory(pixels, b) = source else { return };
                self.shown_by_picture = false;
                if std::mem::take(&mut self.cross_next) {
                    gl.keep_previous();
                    Anim::start(&mut self.anim, Moving::Cross(Instant::now()));
                }
                if let Some((mut t, bg)) = self.next_page.take() {
                    t.at = Instant::now();
                    Anim::start(&mut self.anim, Moving::Page(t, bg));
                }
                // While the GPU animates, the loop draws (`animate`); a picture only replaces what it moves.
                let up = Instant::now();
                let uploaded = gl.upload_rows(pixels, b.width, b.height, b.stride, Some(whose), changed);
                *into_texture = uploaded.is_ok();
                gl.set_gain(gain);
                let drawn = Instant::now();
                self.upload += drawn - up;
                self.uploads += 1;
                self.uploaded_rows += *uploaded.as_ref().unwrap_or(&0) as u64;
                let uploaded = uploaded.map(|_| ());
                let shown = uploaded.and_then(|()| if self.anim.is_some() { Ok(()) } else { gl.compose(Look::STILL).and_then(|()| gl.egl.swap()) });
                self.present += drawn.elapsed();
                if let Err(e) = shown {
                    lost = Some(e);
                } else {
                    to_file = self.gl_to_file && self.anim.is_none();
                    // While the GPU animates, `animate` swaps: a picture then counts from its next own swap.
                    if self.anim.is_none() && self.first_picture.wanted() {
                        seen = gl.egl.on_screen().map(|at| ("gl", at));
                    }
                }
            }
            Some(_) => {}
            None => {
                let Source::Memory(pixels, b) = source else { return };
                if self.native_port.is_some() {
                    self.fb.follow_pan();
                    if self.native_port_saved.is_none() && !self.fb.blanked {
                        self.native_port_saved = self.fb.snapshot_visible();
                    }
                }
                if self.cpu.show(&mut self.fb, pixels, b.width, b.height, b.stride, gain) && self.first_picture.wanted() {
                    seen = Some(("copy", format!("offset {}", self.fb.visible)));
                }
            }
        }
        if let Some(e) = lost {
            self.lose_gl(&e);
            return;
        }
        if to_file {
            self.drawn_to_file();
        }
        if let Some((way, at)) = seen {
            for line in self.first_picture.shown(bright, way, &at, pocket_ui::startup::boot_stamp) {
                eprintln!("{line}");
            }
        }
        let took = t.elapsed();
        self.frames += 1;
        self.copy += took;
        self.worst = self.worst.max(took);
        self.pace.frame();
    }

    /// Compiles the renderer for shaders and frames once, on the GPU's context (`picture_pending`).
    fn ensure_picture(&mut self) {
        if self.quiet.is_some() || self.stopping_scanout() || !std::mem::take(&mut self.picture_pending) {
            return;
        }
        let Some(gl) = self.gl.as_ref() else { return };
        self.picture = match brick_picture::Layer::new(gl.egl.another_gl()) {
            Ok(layer) => Some(layer),
            Err(e) => {
                eprintln!("pocket-fb: shaders and frames off, the renderer didn't compile: {e}");
                None
            }
        };
    }

    /// A GPU that failed: the copy from here on, on the page we found.
    fn lose_gl(&mut self, why: &str) {
        // An interrupted flip keeps both buffers until normal teardown. No fallback frame on exit.
        if self.stopping_scanout() {
            return;
        }
        eprintln!("pocket-fb: GL failed: {why}; back to the CPU copy");
        self.clear_gl_state(false);
        self.gl_config = None;
        after_scanout(self.gl.take(), || {
            self.fb.restore_pan();
            self.paint();
        });
    }

    /// Tears down the EGL window surface and GPU state before a native port takes over `/dev/fb0` and `/dev/mali0`.
    /// While suspended, any UI surface (such as the pause menu) paints via CPU copy following the port's fbdev pan.
    fn suspend_gl(&mut self) {
        if self.gl.is_none() {
            return;
        }
        self.clear_gl_state(true);
        self.gl = None;
        self.fb.restore_pan();
        eprintln!("pocket-fb: GL suspended for native port");
    }

    fn clear_gl_state(&mut self, suspended: bool) {
        // The buffers themselves live on; whoever shows one after `resume_gl` imports it again.
        self.drop_imports(|_| true);
        if self.dmabuf.take().is_some() {
            for c in self.clients.values_mut() {
                let mut told = Vec::new();
                for (id, o) in &mut c.objects {
                    if let Obj::Registry { gpu: Some(offered @ true) } = o {
                        *offered = false;
                        told.push(*id);
                    }
                }
                for id in told {
                    c.send(id, 1, &DMABUF_GLOBAL.0.to_le_bytes());
                }
                c.flush();
            }
        }
        self.anim = None;
        self.next_page = None;
        self.cross_next = false;
        self.picture_pending = false;
        self.picture = None;
        self.picture_pid = None;
        self.shown_by_picture = false;
        self.hud = None;
        self.media = None;
        self.gl_to_file = false;
        self.gl_suspended = suspended;
    }

    /// Restores fbdev pan and re-opens the EGL context after a native port exits or crashes.
    /// Falls back cleanly to CPU copy if GL fails to re-initialise.
    fn resume_gl(&mut self) {
        if !std::mem::take(&mut self.gl_suspended) {
            return;
        }
        self.fb.restore_pan();
        let Some((window, trust)) = self.gl_config.clone() else {
            return;
        };
        self.gl = start_gl(&mut self.fb, &window, trust);
        self.gl_to_file = self.fb.plain_file && self.gl.is_some();
        self.picture_pending = self.gl.is_some();
        self.dmabuf = load_dmabuf(self.dmabuf_wanted, self.gl.as_ref());
        if self.gl.is_some() {
            eprintln!("pocket-fb: GL resumed after native port");
        } else {
            eprintln!("pocket-fb: GL resume failed after native port; staying on CPU copy");
        }
    }

    fn end_native_port(&mut self) {
        self.native_port = None;
        self.native_port_saved = None;
        let was_focused = self.focus == Some(NATIVE_PORT);
        if self.gl_suspended {
            self.resume_gl();
        } else if let Some(gl) = &self.gl {
            gl.egl.reclaim_display();
        }
        if was_focused {
            self.focus = None;
            self.fall_back();
        } else if self.focus.is_some() {
            self.paint();
        }
    }

    /// Whether the currently focused surface belongs to the game owning `pocket_picture`.
    fn focus_uses_picture(&self) -> bool {
        let Some((key, surface)) = self.focus else { return false };
        let Some(c) = self.clients.get(&key) else { return false };
        self.picture_pid.is_some()
            && self.picture_pid == c.pid
            && c.surfaces.get(&surface).is_some_and(|s| s.app_id != "pocket-ui")
    }

    /// One frame of the GPU's own animation, if one runs: waits for the flip, so the loop goes at the screen's rate meanwhile.
    fn animate(&mut self) {
        if self.stopping_scanout() { return; }
        let Some(a) = self.anim.as_mut() else { return };
        let Some(gl) = self.gl.as_mut() else {
            self.anim = None;
            return;
        };
        if self.fb.blanked || self.quiet.is_some() {
            self.anim = None;
            return;
        }
        let now = Instant::now();
        let look = a.look(now);
        let gap = now - a.last;
        if a.frames > 0 {
            a.worst = a.worst.max(gap);
        }
        a.frames += 1;
        a.last = now;
        if let Err(e) = gl.compose(look.unwrap_or(Look::STILL)).and_then(|()| gl.egl.swap()) {
            self.lose_gl(&e);
            return;
        }
        self.pace.frame();
        if look.is_none() {
            a.report("done");
            self.anim = None;
        }
        if self.gl_to_file {
            self.drawn_to_file();
        }
    }

    /// The window to show when `focus` is gone: pocket-ui's when it has one (a game or a native port that ended goes back to the
    /// shelf, not to a game window's last picture), else any.
    fn fall_back(&mut self) {
        let windows = || self.clients.iter().flat_map(|(k, c)| c.surfaces.iter().filter(|(_, s)| s.configured).map(move |(id, s)| (*k, *id, s.app_id.as_str())));
        let next = windows().find(|w| w.2 == "pocket-ui").or_else(|| windows().next()).map(|(k, s, _)| (k, s));
        match next {
            Some((k, s)) => self.raise(k, s),
            None => self.focus = None,
        }
    }

    fn drop_dead(&mut self) {
        if self.quiet_over(Instant::now()) {
            eprintln!("pocket-fb: the sleep that asked for quiet is over without a word; drawing again");
            self.quiet_off();
        }
        // Not in the quiet: what follows a port that ended opens the GPU again.
        if self.quiet.is_none() && self.native_port.is_some_and(|(pid, start, _)| live_start(pid) != Some(start)) {
            self.end_native_port();
        }
        let dead: Vec<u64> = self.clients.iter().filter(|(_, c)| c.dead).map(|(k, _)| *k).collect();
        for key in dead {
            if let Some(c) = self.clients.remove(&key) {
                // The game that asked for shaders is gone: nothing draws its pictures any more.
                if self.picture_pid.is_some() && self.picture_pid == c.pid {
                    self.picture_pid = None;
                    if let Some(layer) = self.picture.as_mut() {
                        layer.clear();
                    }
                    self.nothing_over_the_picture();
                }
                if let Some(pid) = c.pid.filter(|p| self.clients.values().all(|other| other.pid != Some(*p))) {
                    self.tints.remove(&pid);
                }
            }
            if self.focus.is_some_and(|(k, _)| k == key) {
                self.focus = None;
                self.fall_back();
            }
        }
        // The process that had a secret on show is gone, and its pictures with it.
        if self.private.as_ref().is_some_and(|p| self.clients.values().all(|c| c.pid != Some(p.pid)) && live_start(p.pid) != Some(p.start)) {
            self.private = None;
        }
        self.sweep_imports();
    }

    fn windows(&self) -> Vec<(u64, u32, i64, String)> {
        let mut all: Vec<_> = self.clients.iter().flat_map(|(k, c)| c.surfaces.iter().filter(|(_, s)| s.toplevel.is_some()).map(|(id, s)| (*k, *id, s.con, s.app_id.clone()))).collect();
        if let Some((_, _, con)) = self.native_port { all.push((NATIVE_PORT.0, NATIVE_PORT.1, con, "pocket-native-port".into())); }
        all.sort_by_key(|w| w.2);
        all
    }

    fn window_pid(&self, k: u64, s: u32) -> Option<i32> {
        if (k, s) == NATIVE_PORT {
            self.native_port.map(|p| p.0)
        } else {
            self.clients.get(&k).and_then(|c| c.pid)
        }
    }

    /// sway's GET_TREE, as much of it as `control::focused_in` and `standalone` read.
    fn tree_value(&self) -> serde_json::Value {
        let output = self.output_name();
        let records: Vec<WindowRecord> = self
            .windows()
            .into_iter()
            .map(|(k, s, con, app)| WindowRecord {
                id: con,
                app_id: Some(app.clone()),
                class: None,
                name: app,
                pid: self.window_pid(k, s),
                focused: self.focus == Some((k, s)),
                visible: self.focus == Some((k, s)),
                floating: false,
                output: Some(output.clone()),
            })
            .collect();
        tree_json_with_default_output(&output, &records)
    }

    fn outputs_value(&self, mode: Option<ModeInfo>, live_panel: impl FnOnce() -> Option<u32>) -> serde_json::Value {
        let refresh = mode.map(|m| (m.hz() * 1000.0).round() as u32)
            .filter(|rate| *rate > 0)
            .or_else(live_panel)
            .unwrap_or(60000);
        let (width, height) = self.screen();
        outputs_json(&[OutputRecord {
            name: self.output_name(),
            make: String::new(),
            model: String::new(),
            active: !self.fb.blanked,
            power: !self.fb.blanked,
            transform: "normal".into(),
            scale: 1.0,
            rect: RectRecord { x: 0, y: 0, width, height },
            current_mode: Some(ModeRecord { width, height, refresh }),
            modes: Vec::new(),
        }])
    }

    /// One line of sway commands: `;` between commands, `,` between actions on the same windows. What only arranges windows
    /// on a screen of one (fullscreen, `for_window`: a new window takes the screen anyway) succeeds and does nothing.
    /// The focused window's picture as a PNG in `path` (a temporary file, then a rename). False without a picture or when the file can't be written.
    /// The pictures here are wl_shm's ARGB8888 / XRGB8888: little-endian words, so the bytes are blue, green, red, unused. A game's GPU
    /// buffer is read back into the same, at its own size and as the game drew it.
    fn grab(&mut self, path: &str) -> bool {
        if self.is_private() {
            return false;
        }
        if self.focus == Some(NATIVE_PORT) {
            if self.fb.write_buffer.is_some() { return false; }
            self.fb.follow_pan();
            // SAFETY: Fb::open/follow_pan check the complete visible page.
            let rgb = unsafe { native_rgb(self.fb.map, self.fb.cols as usize, self.fb.rows as usize, self.fb.visible, self.fb.stride, self.fb.format) };
            let rgb = untwist(self.fb.turn, &rgb, (self.fb.width as usize, self.fb.height as usize), self.fb.cols as usize);
            return pocket_ui::screenshot::encode_rgb(self.fb.width, self.fb.height, &rgb)
                .is_some_and(|png| !path.is_empty() && pocket_ui::fsutil::write_atomic(std::path::Path::new(path), &png).is_ok());
        }
        let Some((key, surface)) = self.focus else { return false };
        let Some(source) = self.clients.get(&key).and_then(|c| c.source(surface)) else { return false };
        let read;
        let (pixels, (w, h), stride) = match source {
            Source::Memory(pixels, b) => (pixels, (b.width, b.height), b.stride),
            Source::Gpu(b) => {
                let (Some(gl), Some(layer)) = (&self.gl, &mut self.picture) else { return false };
                if !bind_buffer(gl, self.dmabuf.as_ref(), &mut self.imports, layer, &b) {
                    return false;
                }
                let Some(frame) = layer.read_picture() else { return false };
                read = frame;
                (&read.data[..], (read.width, read.height), read.pitch)
            }
        };
        let Some(rgb) = pocket_ui::screenshot::xrgb_to_rgb(pixels, w, h, stride) else { return false };
        let Some(png) = pocket_ui::screenshot::encode_rgb(w, h, &rgb) else { return false };
        !path.is_empty() && pocket_ui::fsutil::write_atomic(std::path::Path::new(path), &png).is_ok()
    }

    /// Whether the picture on show may have a secret on it. A native port draws on the very page of the screen a window was
    /// copied to, so there it counts whoever has the focus.
    fn is_private(&self) -> bool {
        self.private.as_ref().is_some_and(|p| match self.focus {
            None | Some(NATIVE_PORT) => true,
            Some((key, _)) => self.clients.get(&key).is_none_or(|c| c.pid.is_none() || c.pid == Some(p.pid)),
        })
    }

    /// `pocket_private on|off <generation>`: pocket-ui is about to show a secret, or has taken it off its page. True once no
    /// picture of its windows leaves here any more. `off` alone frees nothing, because the picture with the secret is still
    /// the one on show: that takes a new one (`private_over`). Only for the process of a pocket-ui window, and an `on`
    /// that is not newer than the last is refused, which also tells the sender that this bridge knows the command.
    fn private_command(&mut self, words: &str) -> bool {
        let mut words = words.split_whitespace();
        let (Some(verb), Some(generation), None) = (words.next(), words.next().and_then(|g| g.parse::<u64>().ok()), words.next()) else { return false };
        let Some(pid) = self.ipc_pid else { return false };
        match verb {
            "on" => {
                let its_window = self.clients.values().any(|c| c.pid == Some(pid) && c.surfaces.values().any(|s| s.app_id == "pocket-ui"));
                let Some(start) = live_start(pid).filter(|_| its_window) else { return false };
                if self.private.as_ref().is_some_and(|p| (p.pid, p.start) != (pid, start) || p.generation >= generation) {
                    return false;
                }
                // A secret from before may still be on show.
                let clean = self.private.take().map_or_else(|| self.on_show(pid), |p| p.clean);
                self.private = Some(Private { pid, start, generation, clean, leaving: None });
                true
            }
            "off" => {
                if !self.private.as_ref().is_some_and(|p| p.pid == pid && p.generation == generation) {
                    return false;
                }
                // Pictures it sent before this word may still wait in its socket, and those have the secret on them.
                let keys: Vec<u64> = self.clients.iter().filter(|(_, c)| c.pid == Some(pid)).map(|(k, _)| *k).collect();
                for key in keys {
                    if let Some(c) = self.clients.get_mut(&key) {
                        c.receive();
                    }
                    self.handle(key);
                }
                if self.private.as_ref().is_some_and(|p| p.leaving.is_none()) {
                    let mut had = self.on_show(pid);
                    had.extend(self.clients.values().filter(|c| c.pid == Some(pid)).flat_map(Client::buffered));
                    if let Some(p) = &mut self.private {
                        p.leaving = Some(had);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// The pictures pocket-ui's own windows of `pid` have on show.
    fn on_show(&self, pid: i32) -> HashSet<u64> {
        let clients = self.clients.values().filter(|c| c.pid == Some(pid));
        clients.flat_map(|c| c.surfaces.iter().filter(|(_, s)| s.app_id == "pocket-ui").filter_map(|(id, _)| c.source(*id))).map(|s| s.number()).collect()
    }

    /// A window of client `key` has a new picture. The secret is gone with `off` said and nothing on show that the process
    /// had then: a buffer from before may come again, and not only the last one had the secret on it.
    fn private_over(&mut self, key: u64) {
        let Some(p) = self.private.as_ref().filter(|p| self.clients.get(&key).is_some_and(|c| c.pid == Some(p.pid))) else { return };
        let Some(had) = &p.leaving else { return };
        let shown = self.on_show(p.pid);
        if !shown.is_empty() && shown.iter().all(|n| p.clean.contains(n) || !had.contains(n)) {
            self.private = None;
        }
    }

    /// Whether a native port has the GPU, or one that waits for the wake may have it then. Who really does is known only there: a port
    /// may have ended by itself meanwhile, and the next one takes over.
    fn port_may_have_gpu(&self) -> bool {
        let is_port = |action: &str| action.split_whitespace().next() == Some("pocket_port");
        self.gl_suspended || self.quiet.iter().flat_map(|q| &q.later).any(|(_, _, action)| is_port(action))
    }

    fn run_action(&mut self, criteria: Option<&Criteria>, action: &str) -> bool {
        let verb = action.split_whitespace().next().unwrap_or("");
        // A picture's settings kept for a wake with a port on the GPU would be lost there, after a yes. `off` loses nothing.
        let no_gpu_then = verb == "pocket_picture" && action.split_whitespace().nth(1) != Some("off") && self.port_may_have_gpu();
        if let (Some(quiet), Some(keep)) = (self.quiet.as_mut(), waits_for_the_wake(verb)) {
            let keep = keep && !no_gpu_then && quiet.later.len() < QUIET_KEEPS;
            if keep {
                quiet.later.push((self.ipc_pid, criteria.cloned(), action.to_string()));
            }
            return keep;
        }
        if verb == "pocket_shaders" || verb.starts_with("pocket_picture") {
            self.ensure_picture();
        }
        match (verb, criteria) {
            // The GPU's own animations (`brick_gpu` in pocket-ui): only with `--gl`, so a "no" keeps pocket-ui on the CPU.
            ("pocket_gpu", None) => self.gl.is_some(),
            ("pocket_quiet", None) => match action.split_whitespace().nth(1) {
                Some("on") => {
                    self.quiet_on();
                    true
                }
                Some("off") => {
                    self.quiet_off();
                    true
                }
                _ => false,
            },
            ("pocket_port", None) => self.native_command(action.trim_start_matches("pocket_port").trim()),
            // Shaders and screen frames (`brick_picture`): yes only with a GPU and a renderer that compiled.
            ("pocket_shaders", None) => self.gl.is_some() && self.picture.is_some(),
            // `pocket_tint <r> <g> <b>`: the sender's Soft look as `Look::multipliers` (65536 = unchanged), drawn by the GPU from its next
            // picture on (a GPU picture that stays: `restyle`), or in the CPU copy. pocket-ui then leaves it out of its own frames.
            ("pocket_tint", None) => {
                let m: Vec<u32> = action.split_whitespace().skip(1).filter_map(|w| w.parse().ok()).filter(|m| *m <= 65536).collect();
                match (&m[..], self.ipc_pid) {
                    (&[r, g, b], Some(pid)) => {
                        // Those that ended without ever having a window.
                        let clients = &self.clients;
                        self.tints.retain(|p, _| clients.values().any(|c| c.pid == Some(*p)) || live_start(*p).is_some());
                        self.tints.insert(pid, [r, g, b]);
                        self.restyle();
                        true
                    }
                    _ => false,
                }
            }
            ("pocket_picture_shot", None) => self.picture_shot(action.trim_start_matches("pocket_picture_shot").trim()),
            ("pocket_overlay", None) => self.overlay_command(action.trim_start_matches("pocket_overlay").trim()),
            ("pocket_picture_preview", None) => self.picture_preview(action.trim_start_matches("pocket_picture_preview").trim()),
            ("pocket_picture", None) => self.picture_command(action.trim_start_matches("pocket_picture").trim()),
            ("pocket_transition", None) => match pocket_ui::brick_gpu::read(action.trim_start_matches("pocket_transition")) {
                Some((enter, top, bg, cozy, moves)) if self.gl.is_some() && !self.fb.blanked => {
                    pocket_ui::motion::set_cozy(cozy);
                    pocket_ui::motion::set_level(if moves { pocket_ui::motion::Motion::Full } else { pocket_ui::motion::Motion::Reduced });
                    self.next_page = Transition::new(enter, Instant::now(), top).map(|t| (t, bg));
                    self.next_page.is_some()
                }
                _ => false,
            },
            ("pocket_private", None) => self.private_command(action.trim_start_matches("pocket_private").trim()),
            // The screen as a PNG for the `grim` stand-in (docs/TRIMUI-BRICK-MORE.md): `pocket_grab [-o <OUT>] <file>`.
            ("pocket_grab", None) => {
                let rest = action.trim_start_matches("pocket_grab").trim();
                parse_pocket_grab(rest).is_some_and(|(_, path)| self.grab(&path))
            }
            ("output", _) => {
                if action.ends_with("power off") {
                    self.fb.blank(true);
                    self.anim = None;
                    self.next_page = None;
                    self.cross_next = false;
                } else if action.ends_with("power on") {
                    self.fb.blank(false);
                    self.paint();
                }
                true
            }
            ("focus", Some(c)) => match self.matching(c).last().cloned() {
                Some((k, s, ..)) => {
                    self.raise(k, s);
                    true
                }
                None => false,
            },
            ("kill", Some(c)) => {
                let found = self.matching(c);
                for (k, s, ..) in &found {
                    if (*k, *s) == NATIVE_PORT {
                        if let Some((pid, start, _)) = self.native_port.filter(|(pid, start, _)| live_start(*pid) == Some(*start)) {
                            let _ = start;
                            // SAFETY: the registered launch's PID and start time still agree.
                            unsafe { libc::kill(pid, libc::SIGTERM); }
                        }
                        continue;
                    }
                    let Some(client) = self.clients.get_mut(k) else { continue };
                    if let Some(top) = client.surfaces.get(s).and_then(|x| x.toplevel) {
                        client.send(top, 1, &[]);
                        client.flush();
                    }
                }
                !found.is_empty()
            }
            _ => criteria.is_none_or(|c| !self.matching(c).is_empty() || matches!(c, Criteria::ClassAny | Criteria::ClassExact(_))),
        }
    }

    /// The renderer holds the picture the game shows, for a drawing of it that is not on the screen: with the pause menu over the game
    /// it may still sample a GPU buffer that went back since. True when there is nothing to do, false when the driver refuses.
    fn bind_game(&mut self) -> bool {
        let Some(c) = self.clients.values().find(|c| self.picture_pid.is_some() && c.pid == self.picture_pid && c.surfaces.values().any(|s| s.gpu.is_some())) else { return true };
        let Some(b) = c.surfaces.values().filter(|s| s.gpu.is_some()).max_by_key(|s| s.con).and_then(|s| s.gpu.as_ref()) else { return true };
        let gain = self.tint_of(c.pid);
        let (Some(gl), Some(layer)) = (&self.gl, &mut self.picture) else { return true };
        if !bind_buffer(gl, self.dmabuf.as_ref(), &mut self.imports, layer, b) {
            return false;
        }
        layer.set_tint(with_gain(self.hud.as_ref().map_or([1.0; 3], |(_, _, hud)| hud.tint), gain));
        true
    }

    /// `pocket_picture_shot <seq> <w> <h>`: the pause menu's background drawn by the renderer (shaders, frame) from the last picture, written
    /// as pocket-core's menu shot, so a Picture choice in the menu shows behind it at once, as on ROCKNIX.
    fn picture_shot(&mut self, words: &str) -> bool {
        let mut words = words.split_whitespace();
        let mut num = || words.next().and_then(|w| w.parse::<u32>().ok());
        let (Some(seq), Some(w), Some(h)) = (num(), num(), num()) else { return false };
        // A fourth word is another file (the tests); pocket-core's is preview::SHOT_FILE.
        let file = words.next().map_or_else(|| std::path::PathBuf::from(pocket_ui::preview::SHOT_FILE), std::path::PathBuf::from);
        if self.gl.is_none() || w == 0 || h == 0 || !self.bind_game() {
            return false;
        }
        let Some(layer) = self.picture.as_mut().filter(|l| l.active()) else { return false };
        let t = Instant::now();
        let Some(rgba) = layer.shot(w, h) else { return false };
        let shot = pocket_ui::preview::shot_from_screen(&rgba, w, h);
        // The game's rectangle first, the picture last, as pocket-core's own shot (Zoom crops to the game).
        if let Err(e) = pocket_ui::preview::write_shot(&file, seq, shot, layer.game_rect(w, h)) {
            eprintln!("pocket-fb: menu shot {seq}: {e}");
            return false;
        }
        eprintln!("pocket-fb: menu shot {seq}: {w}x{h} by the renderer in {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
        true
    }

    /// `pocket_picture_preview <seq> <screen w> <screen h> <w> <h>`: the Picture page's live preview (`preview::from_screen`: the centre at
    /// 1:1 and the whole screen) drawn by the renderer from the last picture with the settings just sent, written as `preview::FILE`. On
    /// ROCKNIX pocket-core draws it with its own GL; on the Brick pocket-core has none, so without this the page's preview stayed empty.
    fn picture_preview(&mut self, words: &str) -> bool {
        let mut words = words.split_whitespace();
        let mut num = || words.next().and_then(|w| w.parse::<u32>().ok());
        let (Some(seq), Some(sw), Some(sh), Some(w), Some(h)) = (num(), num(), num(), num(), num()) else { return false };
        // A sixth word is another file (the tests).
        let file = words.next().map_or_else(|| std::path::PathBuf::from(pocket_ui::preview::FILE), std::path::PathBuf::from);
        if self.gl.is_none() || sw == 0 || sh == 0 || w == 0 || h == 0 || !self.bind_game() {
            return false;
        }
        let Some(layer) = self.picture.as_mut().filter(|l| l.active()) else { return false };
        let t = Instant::now();
        let Some(rgba) = layer.shot(sw, sh) else { return false };
        let (crop, overview) = pocket_ui::preview::from_screen(&rgba, sw, sh, w, h);
        if let Err(e) = pocket_ui::preview::write(&file, seq, &[&crop, &overview]) {
            eprintln!("pocket-fb: preview {seq}: {e}");
            return false;
        }
        eprintln!("pocket-fb: preview {seq}: {}x{} + {}x{} by the renderer in {:.1} ms", crop.w, crop.h, overview.w, overview.h, t.elapsed().as_secs_f32() * 1000.0);
        true
    }

    /// `pocket_overlay key=hex ...` (`brick_picture::overlay_command`): what pocket-core lays over the game now, drawn over it from its next
    /// picture on, or over the one that stays (`restyle`). The first one makes the overlay on the GPU's context. False without the GPU path
    /// or when a word does not read. `pocket_overlay ?key ...` only asks whether those keys are drawn here.
    fn overlay_command(&mut self, words: &str) -> bool {
        let Some(gl) = self.gl.as_ref() else { return false };
        if let Some(draws) = brick_picture::answer_overlay(words) {
            return draws;
        }
        let (Some(texts), Some(media)) = (brick_picture::read_overlay(words), brick_picture::read_media(words)) else { return false };
        if self.media.is_none() && media != Default::default() {
            let mgl = gl.egl.another_gl();
            match pocket_ui::pocket_media_host::overlay::Layer::new(&mgl) {
                Ok(layer) => self.media = Some((mgl, layer)),
                Err(e) => {
                    eprintln!("pocket-fb: over the film off, the overlay didn't compile: {e}");
                    return false;
                }
            }
        }
        if let Some((_, layer)) = self.media.as_mut() {
            layer.show(media);
        }
        if self.hud.is_none() {
            let hgl = gl.egl.another_gl();
            match pocket_ui::overlay::Overlay::new(&hgl) {
                Ok(overlay) => self.hud = Some((hgl, overlay, pocket_ui::overlay::Hud::default())),
                Err(e) => {
                    eprintln!("pocket-fb: over the game off, the overlay didn't compile: {e}");
                    return false;
                }
            }
        }
        if let Some((_, _, hud)) = self.hud.as_mut() {
            hud.show_texts(texts);
        }
        self.restyle();
        true
    }

    /// The game or film the texts belong to is gone, or another one draws now.
    fn nothing_over_the_picture(&mut self) {
        if let Some((_, _, hud)) = self.hud.as_mut() {
            hud.show_texts(Default::default());
        }
        if let Some((_, media)) = self.media.as_mut() {
            media.show(Default::default());
        }
    }

    /// `pocket_picture off`, or the settings of the sender's pictures. True when the sender's window is drawn with them from now on.
    fn picture_command(&mut self, words: &str) -> bool {
        let (Some(layer), Some(_)) = (self.picture.as_mut(), self.gl.as_ref()) else { return false };
        if words == "off" {
            if self.picture_pid == self.ipc_pid {
                layer.clear();
                self.picture_pid = None;
            }
            return true;
        }
        let Some(request) = brick_picture::Request::read(words) else { return false };
        // Another game: nothing of the last one's overlay over it.
        if self.picture_pid != self.ipc_pid {
            self.nothing_over_the_picture();
        }
        let (Some(layer), Some(_)) = (self.picture.as_mut(), self.gl.as_ref()) else { return false };
        eprintln!("pocket-fb: picture for {}: {}", request.system, request.values.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "));
        layer.set(request);
        self.picture_pid = self.ipc_pid;
        // Redraw immediately only when the focused surface belongs to this picture game
        // (avoids stalling pocket-ui with a VSync swap during launch or pause-menu edits).
        if self.focus_uses_picture() && !self.fb.blanked {
            self.paint();
        }
        true
    }

    fn matching(&self, criteria: &Criteria) -> Vec<(u64, u32, i64, String)> {
        self.windows()
            .into_iter()
            .filter(|(k, s, con, app)| criteria.matches(*con, self.window_pid(*k, *s), Some(app.as_str()), None))
            .collect()
    }

    fn native_command(&mut self, command: &str) -> bool {
        let mut words = command.split_whitespace();
        let (Some(verb), Some(pid)) = (words.next(), words.next().and_then(|p| p.parse::<i32>().ok()).filter(|p| *p > 1)) else { return false };
        if words.next().is_some() { return false; }
        match verb {
            "begin" if self.native_port.is_none() => {
                let Some(start) = live_start(pid) else { return false };
                self.next_con += 1;
                self.native_port = Some((pid, start, self.next_con));
                self.native_port_saved = None;
                if self.gl_config.as_ref().is_some_and(|(w, _)| w == "gbm") {
                    // Through DRM (`--gl-window gbm`) the port needs the display's master role: ours goes until the port ends.
                    if let Some(gl) = &self.gl {
                        gl.egl.release_display();
                    }
                } else {
                    self.suspend_gl();
                }
                self.raise(NATIVE_PORT.0, NATIVE_PORT.1);
                true
            }
            "end" if self.native_port.is_some_and(|p| p.0 == pid) => {
                self.end_native_port();
                true
            }
            _ => false,
        }
    }
}

impl IpcHandler for Server {
    fn version(&self) -> serde_json::Value {
        version_json(&VersionRecord {
            major: 1,
            minor: 0,
            patch: 0,
            human_readable: ["pocket-fb", env!("CARGO_PKG_VERSION")].join(" "),
        })
    }

    fn workspaces(&self) -> serde_json::Value {
        workspaces_json(&[WorkspaceRecord {
            name: "1".into(),
            focused: true,
            output: self.output_name(),
        }])
    }

    fn outputs(&self) -> serde_json::Value {
        let mode = self.gl.as_ref().and_then(|gl| gl.egl.scanout_mode());
        self.outputs_value(mode, pocket_ui::baseos::read_live_panel_mhz)
    }

    fn tree(&self) -> serde_json::Value {
        self.tree_value()
    }

    fn run_action(&mut self, criteria: Option<&Criteria>, action: &str, peer_pid: Option<i32>) -> bool {
        self.ipc_pid = peer_pid;
        Server::run_action(self, criteria, action)
    }

    /// What the quiet refuses is no word about the GPU: it draws again after the wake. Nor is a picture refused while a native port has
    /// the GPU: `resume_gl` opens it again when the port ends.
    fn refused_for_now(&self, action: &str) -> bool {
        let verb = action.split_whitespace().next().unwrap_or("");
        (self.quiet.is_some() && waits_for_the_wake(verb).is_some())
            || (self.gl_suspended && (verb == "pocket_shaders" || verb.starts_with("pocket_picture")))
    }
}

/// The renderer's tint with a sender's Soft look (`pocket_tint`) on top.
fn with_gain(tint: [f32; 3], gain: [u32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| tint[i] * gain[i] as f32 / 65536.0)
}

/// Dropping the presenter closes the KMS card. Only then can fb0 become visible again.
fn after_scanout<T>(presenter: T, repaint: impl FnOnce()) {
    drop(presenter);
    repaint();
}

fn poll_timeout_ms(animating: bool, blanked: bool) -> libc::c_int {
    if animating && !blanked { 0 } else { 1000 }
}

/// `timeout`, cut to when a `restyle` is due.
fn wake_by(at: Option<Instant>, timeout: libc::c_int) -> libc::c_int {
    at.map_or(timeout, |at| timeout.min(at.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as libc::c_int))
}

/// Evaluates Sway window criteria against a Wayland surface (`class` never matches without XWayland).
pub fn criteria_match(criteria: &str, con: i64, app: &str) -> bool {
    Criteria::parse(criteria).is_some_and(|c| c.matches(con, None, Some(app), None))
}

/// The CPU copy (dArkOS, a Brick without the GPU path), with its buffers kept from picture to picture: the screen-sized
/// picture and the tinted copy were three fresh heap buffers on every frame (a copy of the game's picture, the screen in
/// 0RGB and again as bytes: 6–9 MB a frame on the Brick's 1024x768, each one new pages for the kernel to hand out).
#[derive(Default)]
struct CpuCopy {
    /// The screen in 0RGB, as `soft_screen` places the game's picture in it.
    px: Vec<u32>,
    /// The picture with the Soft look multiplied in (`tinted`).
    tint: Vec<u8>,
}

impl CpuCopy {
    /// A picture smaller than the screen is a game's own (it handed it over at its size for the shaders, and the GPU is
    /// gone): placed as `soft_screen` places it, so it shows right either way.
    fn show(&mut self, fb: &mut Fb, pixels: &[u8], width: u32, height: u32, stride: usize, gain: [u32; 3]) -> bool {
        let pixels = tinted(pixels, gain, &mut self.tint);
        let (sw, sh) = (fb.width, fb.height);
        if (width >= sw && height >= sh) || width == 0 || height == 0 || stride < width as usize * 4 || pixels.len() < stride * (height as usize - 1) + width as usize * 4 {
            return fb.show(pixels, width, height, stride);
        }
        self.px.resize(sw as usize * sh as usize, 0);
        pocket_ui::soft_screen::blit_borrowed(width, height, stride, pocket_ui::libretro::PIXEL_XRGB8888, pixels, &mut self.px, sw as usize, sh as usize);
        fb.show(&xrgb_bytes(&self.px), sw, sh, sw as usize * 4)
    }
}

/// 0RGB words as wl_shm's XRGB8888 bytes (little-endian words): the same memory on the handhelds, so no copy there.
fn xrgb_bytes(px: &[u32]) -> std::borrow::Cow<'_, [u8]> {
    if cfg!(target_endian = "little") {
        // SAFETY: u8 has no alignment and every bit pattern; the slice covers exactly the words' bytes, borrowed as long as `px`.
        std::borrow::Cow::Borrowed(unsafe { std::slice::from_raw_parts(px.as_ptr().cast::<u8>(), std::mem::size_of_val(px)) })
    } else {
        std::borrow::Cow::Owned(px.iter().flat_map(|p| p.to_le_bytes()).collect())
    }
}

/// The picture with the Soft look multiplied in (`pocket_tint`), for the CPU copy, into `buf`; as it is without one.
fn tinted<'a>(pixels: &'a [u8], gain: [u32; 3], buf: &'a mut Vec<u8>) -> &'a [u8] {
    if gain == pocket_ui::brick_gl::NO_GAIN {
        return pixels;
    }
    let ch = |v: u8, m: u32| ((u32::from(v) * m + 0x8000) >> 16) as u8;
    // wl_shm's XRGB8888: blue, green, red, unused.
    buf.clear();
    buf.extend(pixels.chunks_exact(4).flat_map(|p| [ch(p[0], gain[2]), ch(p[1], gain[1]), ch(p[2], gain[0]), p[3]]));
    buf
}

fn monotonic_ms() -> u32 {
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: writes into `t`.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    (t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000) as u32
}

/// One request. None when it doesn't read (a short message, an unknown object).
fn request(c: &mut Client, env: &Env, next_con: &mut i64, fx: &mut Effects, id: u32, opcode: u16, body: &[u8]) -> Option<()> {
    let obj = c.objects.get(&id)?.clone();
    match (obj, opcode) {
        (Obj::Display, 0) => {
            let cb = word(body, 0)?;
            c.serial += 1;
            let serial = c.serial;
            c.send(cb, 0, &serial.to_le_bytes());
            c.send(1, 1, &cb.to_le_bytes());
        }
        (Obj::Display, 1) => {
            let reg = word(body, 0)?;
            c.objects.insert(reg, Obj::Registry { gpu: env.dmabuf.then_some(true) });
            for (name, iface, version) in GLOBALS.into_iter().chain(env.dmabuf.then_some(DMABUF_GLOBAL)) {
                let mut p = name.to_le_bytes().to_vec();
                push_string(&mut p, iface);
                p.extend_from_slice(&version.to_le_bytes());
                c.send(reg, 0, &p);
            }
        }
        (Obj::Registry { gpu }, 0) => {
            let iface = wl_string(body, 4)?;
            let n = word(body, 4)? as usize;
            let new_id = word(body, 8 + n.next_multiple_of(4) + 4)?;
            let kind = match iface.as_str() {
                "wl_compositor" => Obj::Compositor,
                "wl_shm" => Obj::Shm,
                "xdg_wm_base" => Obj::WmBase,
                // Also just after it was taken back: the client can't know yet. Its buffers are refused then.
                "zwp_linux_dmabuf_v1" if gpu.is_some() => Obj::Dmabuf,
                _ => return None,
            };
            c.objects.insert(new_id, kind);
            if iface == DMABUF_GLOBAL.1 {
                let version = word(body, 8 + n.next_multiple_of(4))?;
                if !(1..=DMABUF_GLOBAL.2).contains(&version) {
                    return None;
                }
                for format in DMABUF_FORMATS {
                    c.send(new_id, 0, &format.to_le_bytes());
                }
                for format in DMABUF_FORMATS.into_iter().filter(|_| version >= 3) {
                    let (hi, lo) = ((DRM_FORMAT_MOD_LINEAR >> 32) as u32, DRM_FORMAT_MOD_LINEAR as u32);
                    c.send(new_id, 1, &[format, hi, lo].map(u32::to_le_bytes).concat());
                }
            }
            if iface == "wl_shm" {
                c.send(new_id, 0, &WL_SHM_ARGB8888.to_le_bytes());
                c.send(new_id, 0, &WL_SHM_XRGB8888.to_le_bytes());
            }
        }
        (Obj::Dmabuf | Obj::GpuBuffer(_), 0) => c.delete(id),
        (Obj::Dmabuf, 1) => {
            if c.params.len() >= MAX_GPU_BUFFERS {
                return None;
            }
            let params = word(body, 0)?;
            c.objects.insert(params, Obj::Params);
            c.params.insert(params, Params::default());
        }
        (Obj::Params, 0) => {
            c.params.remove(&id);
            c.delete(id);
        }
        (Obj::Params, 1) => {
            let (plane, offset, stride) = (word(body, 0)?, word(body, 4)?, word(body, 8)?);
            let modifier = u64::from(word(body, 12)?) << 32 | u64::from(word(body, 16)?);
            if c.fds.is_empty() {
                return None;
            }
            let fd = c.fds.remove(0);
            let p = c.params.get_mut(&id)?;
            if p.used || plane > 3 || p.named & 1 << plane != 0 {
                return None;
            }
            p.named |= 1 << plane;
            if plane == 0 {
                p.plane = Some(Plane { fd, offset, stride, modifier });
            }
        }
        // `create`, and `create_immed` with the new buffer's id in front.
        (Obj::Params, op @ (2 | 3)) => {
            let at = if op == 3 { 4 } else { 0 };
            let (w, h, fourcc, flags) = (word(body, at)?, word(body, at + 4)?, word(body, at + 8)?, word(body, at + 12)?);
            let p = c.params.get_mut(&id)?;
            if std::mem::replace(&mut p.used, true) || p.named == 0 {
                return None;
            }
            let buffer = match p.plane.take() {
                Some(plane) if p.named == 1 => DmaBuf::new(plane, (w, h), fourcc, flags, &c.gpu_buffers),
                _ => Err("more than one plane".into()),
            };
            let buffer = buffer.map(Rc::new).map_err(|e| c.gpu_buffers.refuse(&e)).ok();
            match (op, buffer) {
                (2, Some(b)) => fx.import = Some((id, b)),
                (2, None) => c.created(id, None)?,
                (_, Some(b)) => {
                    c.objects.insert(word(body, 0)?, Obj::GpuBuffer(b));
                }
                (_, None) => {
                    c.objects.insert(word(body, 0)?, Obj::Buffer(NO_PICTURE));
                    c.created(id, None)?;
                }
            }
        }
        (Obj::Dmabuf | Obj::Params, _) => return None,
        (Obj::Compositor, 0) => {
            let s = word(body, 0)?;
            c.objects.insert(s, Obj::Surface(s));
            c.surfaces.insert(s, Surface::default());
        }
        (Obj::Compositor, 1) => {
            c.objects.insert(word(body, 0)?, Obj::Region);
        }
        (Obj::Shm, 0) => {
            let pool_id = word(body, 0)?;
            let len = word(body, 4)? as usize;
            if c.fds.is_empty() {
                return None;
            }
            let fd = c.fds.remove(0);
            let map = Pool::map(&fd, len)?;
            c.pools.push(Some(Pool { fd, map, len }));
            c.objects.insert(pool_id, Obj::Pool { pool: c.pools.len() - 1 });
        }
        (Obj::Pool { pool }, 0) => {
            let buffer = word(body, 0)?;
            let (offset, width, height, stride) = (word(body, 4)? as usize, word(body, 8)?, word(body, 12)?, word(body, 16)? as usize);
            c.objects.insert(buffer, Obj::Buffer(Buffer { pool, offset, width, height, stride }));
        }
        (Obj::Pool { .. }, 1) => {
            // The mapping stays while buffers use it; it goes with the client.
            c.objects.remove(&id);
            c.send(1, 1, &id.to_le_bytes());
        }
        (Obj::Pool { pool }, 2) => {
            let len = word(body, 0)? as usize;
            let p = c.pools.get_mut(pool)?.as_mut()?;
            let map = Pool::map(&p.fd, len)?;
            // SAFETY: mapped by `Pool::map` with this length, nothing refers to it after this.
            unsafe { libc::munmap(p.map.cast(), p.len) };
            p.map = map;
            p.len = len;
        }
        (Obj::Buffer(_), 0) | (Obj::Region, 0) | (Obj::Positioner, 0) => {
            c.objects.remove(&id);
            c.send(1, 1, &id.to_le_bytes());
        }
        (Obj::Surface(s), 0) => {
            if let Some(mut gone) = c.surfaces.remove(&s) {
                let buffers: Vec<_> = gone.queued.drain(..).chain(gone.gpu.take().and_then(|b| Some((gone.current?, b)))).collect();
                c.give_back(&buffers);
            }
            c.objects.remove(&id);
            c.send(1, 1, &id.to_le_bytes());
        }
        (Obj::Surface(s), 1) => {
            let buffer = word(body, 0)?;
            c.surfaces.get_mut(&s)?.pending = Some((buffer != 0).then_some(buffer));
        }
        (Obj::Surface(s), 2 | 9) => {
            let (top, end) = damaged_rows(body)?;
            let surface = c.surfaces.get_mut(&s)?;
            surface.said = true;
            surface.asked.add(top, end);
        }
        (Obj::Surface(s), 3) => {
            let cb = word(body, 0)?;
            c.objects.insert(cb, Obj::Callback);
            c.surfaces.get_mut(&s)?.frames.push(cb);
        }
        (Obj::Surface(s), 6) => {
            let surface = c.surfaces.get_mut(&s)?;
            let first_configure = surface.toplevel.is_some() && !surface.configured;
            let mut released = None;
            let mut gone = Vec::new();
            let gpu = surface.pending.flatten().and_then(|id| match c.objects.get(&id) {
                Some(Obj::GpuBuffer(b)) => Some((id, b.clone())),
                _ => None,
            });
            // What changed: the rows said; a new picture without a word is all new (an old client, or one that doesn't say).
            let asked = std::mem::take(&mut surface.asked);
            if std::mem::take(&mut surface.said) {
                surface.changed.union(&asked);
            } else if surface.pending.is_some_and(|p| p.is_some()) {
                surface.changed = Rows::All;
            }
            let waits = gpu.is_some();
            if let Some(next) = gpu {
                surface.pending = None;
                // The rows of a picture in shared memory after it say nothing about the one before it.
                surface.changed = Rows::All;
                surface.queued.push_back(next);
                if surface.queued.len() > MAX_QUEUED {
                    gone.extend(surface.queued.pop_front());
                }
            } else if let Some(next) = surface.pending.take() {
                gone.extend(surface.queued.drain(..));
                gone.extend(surface.take_gpu());
                released = surface.current.filter(|old| Some(*old) != next);
                surface.current = next;
            }
            let (top, xdg) = (surface.toplevel, surface.xdg_surface);
            if first_configure {
                surface.configured = true;
                *next_con += 1;
                surface.con = *next_con;
                let (top, xdg) = (top?, xdg?);
                let (w, h) = env.screen;
                // Fullscreen (2) and activated (4), as sway tells a focused fullscreen window.
                let mut p = w.to_le_bytes().to_vec();
                p.extend_from_slice(&h.to_le_bytes());
                p.extend_from_slice(&8u32.to_le_bytes());
                p.extend_from_slice(&2u32.to_le_bytes());
                p.extend_from_slice(&4u32.to_le_bytes());
                c.send(top, 0, &p);
                c.serial += 1;
                let serial = c.serial;
                c.send(xdg, 0, &serial.to_le_bytes());
                let surface = c.surfaces.get_mut(&s)?;
                if surface.current.is_some() {
                    fx.mapped = Some(s);
                } else {
                    surface.waiting_map = true;
                }
            } else if !waits {
                let surface = c.surfaces.get_mut(&s)?;
                if surface.waiting_map && surface.current.is_some() {
                    surface.waiting_map = false;
                    fx.mapped = Some(s);
                } else {
                    fx.committed.push(s);
                }
            }
            if waits {
                fx.queued.push(s);
            }
            if let Some(old) = released {
                c.send(old, 0, &[]);
            }
            c.give_back(&gone);
        }
        (Obj::Surface(_), _) | (Obj::Region, _) | (Obj::Positioner, _) | (Obj::Buffer(_) | Obj::GpuBuffer(_), _) => {}
        (Obj::WmBase, 0) => {
            c.objects.remove(&id);
            c.send(1, 1, &id.to_le_bytes());
        }
        (Obj::WmBase, 1) => {
            c.objects.insert(word(body, 0)?, Obj::Positioner);
        }
        (Obj::WmBase, 2) => {
            let (x, surface) = (word(body, 0)?, word(body, 4)?);
            c.objects.insert(x, Obj::XdgSurface { surface });
            c.surfaces.get_mut(&surface)?.xdg_surface = Some(x);
        }
        (Obj::XdgSurface { surface }, 1) => {
            let top = word(body, 0)?;
            c.objects.insert(top, Obj::Toplevel { surface });
            c.surfaces.get_mut(&surface)?.toplevel = Some(top);
        }
        (Obj::XdgSurface { .. } | Obj::Toplevel { .. }, 0) => {
            c.objects.remove(&id);
            c.send(1, 1, &id.to_le_bytes());
        }
        (Obj::Toplevel { surface }, 3) => {
            c.surfaces.get_mut(&surface)?.app_id = wl_string(body, 0)?;
        }
        (Obj::Callback | Obj::Compositor | Obj::Shm | Obj::Registry { .. } | Obj::Display | Obj::Pool { .. } | Obj::WmBase | Obj::XdgSurface { .. } | Obj::Toplevel { .. }, _) => {}
    }
    Some(())
}

fn push_string(p: &mut Vec<u8>, s: &str) {
    let n = s.len() + 1;
    p.extend_from_slice(&(n as u32).to_le_bytes());
    p.extend_from_slice(s.as_bytes());
    p.push(0);
    p.resize(p.len() + (4 - n % 4) % 4, 0);
}

// ---- The loop ----

fn listen(path: &str) -> Result<UnixListener, String> {
    listen_atomic(std::path::Path::new(path)).map_err(|e| format!("{path}: {e}"))
}

struct Args {
    wayland: String,
    ipc: String,
    fb: String,
    mode: Option<(u32, u32, u32)>,
    vsync: bool,
    bgr: bool,
    picture: Option<String>,
    message: Option<String>,
    ipc_send: Option<(String, String)>,
    hold: u64,
    gl: bool,
    gl_window: String,
    /// `--gl-trust`: the GPU's picture counts as shown without reading it back from fb0. The Smart Pro's display shows the GL layer,
    /// not fb0 (docs/TRIMUI-SMART-PRO.md), so the Brick's proof (fb0's visible page holds what was drawn) would always fail there.
    gl_trust: bool,
    /// `--dmabuf`: the game that owns the picture may hand it over in the GPU's memory (`DMABUF_GLOBAL`).
    dmabuf: bool,
    /// `--output panel|tv`: the display `--gl-window gbm` scans out on. None: the panel first, under the name `FB-0`.
    output: Option<Output>,
    /// `--take`: put fbdev's picture on the panel first (`Fb::take`, dArkOS).
    take: bool,
    /// `--turn cw|ccw`: a portrait panel used lying down (`Turn`).
    turn: Turn,
    /// `--panel WxH`: the panel this board has (fbdev's xres and yres); any other screen ends pocket-fb with the reason, before
    /// a picture is turned onto it. start.sh passes it with `--turn`: a mode list can be empty, and a screen's virtual size
    /// holds more pages than one, so start.sh's own check can't tell 720x480 from 720x960.
    panel: Option<(u32, u32)>,
    /// `--no-save-fb`: no snapshot of the screen at the start, nothing put back at the end (BaseOS: 1.2 to 3.7 MB of uncached
    /// framebuffer memory read on every start for a hand-back nobody needs).
    no_save_fb: bool,
    /// `--sockets-first`: the Wayland and IPC sockets are bound before the GPU starts, so pocket-ui loads beside the GPU's
    /// start (BaseOS: libmali and EGL take hundreds of milliseconds). A GPU start that hangs ends pocket-fb after
    /// `GL_START_LIMIT_SECS` (SIGALRM), and the start script goes on with the CPU copy.
    sockets_first: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args { wayland: String::new(), ipc: String::new(), fb: "/dev/fb0".into(), mode: None, vsync: true, bgr: false, picture: None, message: None, ipc_send: None, hold: 5, gl: false, gl_window: "null".into(), gl_trust: false, dmabuf: false, output: None, take: false, turn: Turn::None, panel: None, no_save_fb: false, sockets_first: false };
    let mut it = args;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--wayland" => out.wayland = it.next().ok_or("--wayland <socket>")?,
            "--ipc" => out.ipc = it.next().ok_or("--ipc <socket>")?,
            "--fb" => out.fb = it.next().ok_or("--fb <path>")?,
            "--no-vsync" => out.vsync = false,
            "--bgr" => out.bgr = true,
            "--gl" => out.gl = true,
            "--gl-trust" => out.gl_trust = true,
            "--dmabuf" => out.dmabuf = true,
            "--output" => {
                let v = it.next().ok_or("--output <panel|tv>")?;
                out.output = Some(Output::parse(&v).ok_or_else(|| format!("--output {v}: panel or tv"))?);
            }
            "--take" => out.take = true,
            "--no-save-fb" => out.no_save_fb = true,
            "--sockets-first" => out.sockets_first = true,
            "--panel" => {
                let v = it.next().ok_or("--panel <w>x<h>")?;
                let p: Vec<u32> = v.split('x').filter_map(|n| n.parse().ok()).collect();
                let [w, h] = p[..] else { return Err(format!("--panel {v}")) };
                out.panel = Some((w, h));
            }
            "--turn" => {
                let v = it.next().ok_or("--turn <cw|ccw>")?;
                out.turn = Turn::parse(&v).ok_or_else(|| format!("--turn {v}: cw or ccw"))?;
            }
            "--gl-window" => out.gl_window = it.next().ok_or("--gl-window <null|pbuffer|gbm>")?,
            "--picture" => out.picture = Some(it.next().ok_or("--picture <file.png>")?),
            "--message" => out.message = Some(it.next().ok_or("--message <text, | starts a new line>")?),
            "--ipc-send" => {
                let socket = it.next().ok_or("--ipc-send <socket> <command>")?;
                out.ipc_send = Some((socket, it.next().ok_or("--ipc-send <socket> <command>")?));
            }
            "--hold" => out.hold = it.next().and_then(|v| v.parse().ok()).ok_or("--hold <seconds>")?,
            "--mode" => {
                let m = it.next().ok_or("--mode <w>x<h>x<bits>")?;
                let p: Vec<u32> = m.split('x').filter_map(|v| v.parse().ok()).collect();
                let [w, h, bits] = p[..] else { return Err(format!("--mode {m}")) };
                out.mode = Some((w, h, bits));
            }
            other => return Err(format!("don't know {other}")),
        }
    }
    if out.picture.is_none() && out.message.is_none() && out.ipc_send.is_none() && (out.wayland.is_empty() || out.ipc.is_empty()) {
        return Err("usage: pocket-fb --wayland <socket> --ipc <socket> [--fb /dev/fb0] [--mode 1024x768x32] [--no-vsync] [--bgr] [--gl] [--gl-trust] [--gl-window null|gbm] [--dmabuf] [--output panel|tv] [--take] [--turn cw|ccw] [--panel WxH] [--no-save-fb] [--sockets-first]".into());
    }
    Ok(out)
}

/// `--panel`: the screen is the board's panel, or the reason it isn't.
fn panel_is(fb: &Fb, want: Option<(u32, u32)>) -> Result<(), String> {
    match want {
        Some((w, h)) if (fb.cols, fb.rows) != (w, h) => Err(format!("the screen is {}x{}, this board's panel is {w}x{h}", fb.cols, fb.rows)),
        _ => Ok(()),
    }
}

/// `--picture`: as XRGB8888, top left, for `hold` seconds or until a signal; Fb's Drop puts the screen back.
fn show_picture(fb: &mut Fb, path: &str, hold: u64, gl: Option<&str>) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("{path}: {e}"))?;
    let mut raw = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut raw).map_err(|e| format!("{path}: {e}"))?;
    let channels = info.color_type.samples();
    if channels < 3 {
        return Err(format!("{path}: {channels} channels, wanted colour"));
    }
    let mut xrgb = Vec::with_capacity(info.width as usize * info.height as usize * 4);
    for row in raw.chunks_exact(info.line_size).take(info.height as usize) {
        for p in row.chunks_exact(channels) {
            xrgb.extend_from_slice(&[p[2], p[1], p[0], 0]);
        }
    }
    // SAFETY: the handler only stores into an atomic.
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
    }
    let t = Instant::now();
    fb.show(&xrgb, info.width, info.height, info.width as usize * 4);
    println!("pocket-fb: {}x{} on the screen in {:.2} ms, format {:?}", info.width, info.height, t.elapsed().as_secs_f64() * 1000.0, fb.format);
    hold_still(fb, &xrgb, (info.width, info.height), hold, gl);
    Ok(())
}

/// A still picture (`--picture`, `--message`), already on fb0, held for `hold` seconds or until a signal. With `--gl` it goes through
/// the GPU as well: on a display that shows the GL layer and not fb0 (the Smart Pro) fb0 alone is a black screen. A GPU that fails
/// here costs a line; fb0 still has the picture.
fn hold_still(fb: &mut Fb, xrgb: &[u8], (w, h): (u32, u32), hold: u64, gl: Option<&str>) {
    let mut presenter = gl.and_then(|window| match Presenter::new(window, (fb.width as i32, fb.height as i32), &mut |line| eprintln!("pocket-fb: gl: {line}")) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("pocket-fb: GL failed at {e}; the picture is on fb0 only");
            None
        }
    });
    if let Some(p) = presenter.as_mut() {
        p.egl.set_flip_stop(&STOP);
        // Twice: whichever of the WSI's buffers is shown holds the picture.
        for _ in 0..2 {
            if let Err(e) = p.show(xrgb, w, h, w as usize * 4) {
                eprintln!("pocket-fb: GL failed: {e}; the picture is on fb0 only");
                break;
            }
        }
    }
    let until = Instant::now() + Duration::from_secs(hold);
    while Instant::now() < until && !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    if presenter.take().is_some() {
        fb.restore_pan();
    }
}

/// `--message`'s lines and letter size for a screen `w` pixels wide: 4x when every line fits beside the 32-pixel margins,
/// else the largest size down to 2x at which they do, lines longer than that broken at spaces (a 640-pixel screen takes 36
/// letters a line at 2x). `|` starts a new line.
fn message_layout(text: &str, w: usize) -> (usize, Vec<String>) {
    let room = |scale: usize| w.saturating_sub(64) / (8 * scale);
    let longest = text.split('|').map(|l| l.chars().count()).max().unwrap_or(0);
    if let Some(scale) = (2..=4).rev().find(|s| longest <= room(*s)) {
        return (scale, text.split('|').map(str::to_string).collect());
    }
    let max = room(2).max(1);
    let mut lines = Vec::new();
    for part in text.split('|') {
        let mut line = String::new();
        for word in part.split(' ') {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > max {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    (2, lines)
}

/// `--message`: white 8x8 letters (4x, smaller on a narrow screen: `message_layout`) on dark blue, `|` starts a new line, for `hold` seconds. What the launcher says when
/// a library, a game or the framebuffer is missing and pocket-ui cannot run to say it itself.
fn show_message(fb: &mut Fb, text: &str, hold: u64, gl: Option<&str>) -> Result<(), String> {
    use font8x8::legacy::BASIC_LEGACY;
    let (w, h) = (fb.width as usize, fb.height as usize);
    let (scale, lines) = message_layout(text, w);
    let mut xrgb = vec![0u8; w * h * 4];
    for px in xrgb.chunks_exact_mut(4) {
        px.copy_from_slice(&[0x40, 0x20, 0x10, 0]);
    }
    for (row, line) in lines.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            let glyph = BASIC_LEGACY.get(ch as usize).or_else(|| BASIC_LEGACY.get(b'?' as usize)).copied().unwrap_or([0; 8]);
            for (gy, bits) in glyph.iter().enumerate() {
                for gx in 0..8 {
                    if bits >> gx & 1 == 0 {
                        continue;
                    }
                    for (dy, dx) in (0..scale).flat_map(|dy| (0..scale).map(move |dx| (dy, dx))) {
                        let (x, y) = (32 + (col * 8 + gx) * scale + dx, 48 + (row * 10 + gy) * scale + dy);
                        if x < w && y < h {
                            xrgb[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&[0xff; 3]);
                        }
                    }
                }
            }
        }
    }
    // SAFETY: the handler only stores into an atomic.
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
    }
    fb.show(&xrgb, w as u32, h as u32, w * 4);
    hold_still(fb, &xrgb, (w as u32, h as u32), hold, gl);
    Ok(())
}

/// `--ipc-send`: one sway-IPC command to a running bridge (what `control.rs` sends), its reply on stdout. Exit code 1 when the
/// reply does not say success. The kit's pause stage uses it: this system has no python and no `swaymsg`.
fn ipc_send(socket: &str, command: &str) -> Result<(), String> {
    let mut s = UnixStream::connect(socket).map_err(|e| format!("{socket}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    let mut msg = b"i3-ipc".to_vec();
    msg.extend_from_slice(&(command.len() as u32).to_ne_bytes());
    msg.extend_from_slice(&0u32.to_ne_bytes());
    msg.extend_from_slice(command.as_bytes());
    s.write_all(&msg).map_err(|e| e.to_string())?;
    let mut head = [0u8; 14];
    s.read_exact(&mut head).map_err(|e| e.to_string())?;
    let mut body = vec![0u8; u32::from_ne_bytes([head[6], head[7], head[8], head[9]]) as usize];
    s.read_exact(&mut body).map_err(|e| e.to_string())?;
    let reply = String::from_utf8_lossy(&body).to_string();
    println!("{reply}");
    if reply.contains("\"success\":true") { Ok(()) } else { Err("not successful".into()) }
}

/// A colour for the first frames, nearly black so nobody sees it, and exact in every format the blob could choose.
const CHECK_COLOUR: (u8, u8, u8) = (8, 16, 24);

/// The GPU's way, if it works here. None, said in the log, and the copy goes on: no black screen because of the GPU. A surface the
/// blob accepts is not enough: what was drawn must be on the page the kernel shows, so that is read back after a few swaps.
fn start_gl(fb: &mut Fb, window: &str, trust: bool) -> Option<Presenter> {
    let mut gl = match Presenter::new(window, (fb.width as i32, fb.height as i32), &mut |line| eprintln!("pocket-fb: gl: {line}{}", pocket_ui::startup::boot_stamp())) {
        Ok(gl) => gl,
        Err(e) => {
            eprintln!("pocket-fb: GL failed at {e}; using the CPU copy");
            return None;
        }
    };
    eprintln!("pocket-fb: gl: shaders compiled{}", pocket_ui::startup::boot_stamp());
    gl.egl.set_flip_stop(&STOP);
    if trust && !fb.plain_file {
        let flooded = gl.flood(CHECK_COLOUR);
        eprintln!("pocket-fb: gl: first swap {}{}", if flooded.is_ok() { "done" } else { "failed" }, pocket_ui::startup::boot_stamp());
        if let Err(e) = flooded {
            eprintln!("pocket-fb: GL failed: {e}; using the CPU copy");
            drop(gl);
            fb.restore_pan();
            return None;
        }
        eprintln!("pocket-fb: GL draws; shown without a read-back from fb0 (--gl-trust)");
        return Some(gl);
    }
    if !fb.plain_file {
        let mut seen = None;
        for _ in 0..12 {
            if let Err(e) = gl.flood(CHECK_COLOUR) {
                eprintln!("pocket-fb: GL failed: {e}; using the CPU copy");
                drop(gl);
                fb.restore_pan();
                return None;
            }
            seen = fb.middle_pixel();
            if seen.is_none_or(|(r, g, b)| r.abs_diff(CHECK_COLOUR.0) <= 2 && g.abs_diff(CHECK_COLOUR.1) <= 2 && b.abs_diff(CHECK_COLOUR.2) <= 2) {
                eprintln!("pocket-fb: GL on the screen: the visible page holds the picture, offset {}", fb.visible);
                return Some(gl);
            }
        }
        eprintln!("pocket-fb: GL failed: the visible page holds {seen:?}, drawn {CHECK_COLOUR:?}; using the CPU copy");
        drop(gl);
        fb.restore_pan();
        return None;
    }
    eprintln!("pocket-fb: GL on a {window} window, the screen is a file");
    Some(gl)
}

fn run() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;
    if let Some((socket, command)) = &args.ipc_send {
        return ipc_send(socket, command);
    }
    let positioned = args.take && std::env::var_os("POCKET_FB_POSITIONED_WRITE").is_some_and(|v| v == "1");
    // The GPU path draws the panel as it is: a turned panel takes the CPU copy.
    let use_gl = args.gl && !positioned && args.turn == Turn::None;
    if let Some(output) = args.output {
        if use_gl && args.gl_window == "gbm" {
            pocket_ui::brick_gbm::want_output(output);
        } else {
            eprintln!("pocket-fb: --output needs --gl --gl-window gbm; the picture goes to the framebuffer");
        }
    }
    let mut fb = Fb::open(&args.fb, args.mode, args.vsync, args.bgr, args.take, positioned, args.turn, !args.no_save_fb)?;
    panel_is(&fb, args.panel)?;
    if args.take {
        fb.take();
    }
    if let Some(path) = &args.picture {
        return show_picture(&mut fb, path, args.hold, use_gl.then_some(args.gl_window.as_str()));
    }
    if let Some(text) = &args.message {
        return show_message(&mut fb, text, args.hold, use_gl.then_some(args.gl_window.as_str()));
    }
    // `--sockets-first`: pocket-ui connects (and waits in the socket's queue) while the GPU starts.
    let early = if args.sockets_first { Some((listen(&args.wayland)?, listen(&args.ipc)?)) } else { None };
    let gl = if use_gl {
        let t0 = Instant::now();
        // A GPU start that never returns ends pocket-fb (SIGALRM's default) instead of keeping the screen dark.
        if args.sockets_first {
            // SAFETY: alarm only arms the process's timer.
            unsafe { libc::alarm(GL_START_LIMIT_SECS) };
        }
        let gl = start_gl(&mut fb, &args.gl_window, args.gl_trust);
        if args.sockets_first {
            // SAFETY: as above, 0 disarms it.
            unsafe { libc::alarm(0) };
        }
        if gl.is_some() {
            eprintln!("pocket-fb: GL ready in {:.1} ms{}", t0.elapsed().as_secs_f64() * 1000.0, pocket_ui::startup::boot_stamp());
        }
        gl
    } else {
        None
    };
    let gl_config = gl.is_some().then(|| (args.gl_window.clone(), args.gl_trust));
    let gl_to_file = fb.plain_file && gl.is_some();
    let (wayland, ipc) = match early {
        Some(both) => both,
        None => {
            if args.take { startup_step("binding Wayland socket"); }
            let wayland = listen(&args.wayland)?;
            if args.take { startup_step("binding IPC socket"); }
            let ipc = listen(&args.ipc)?;
            if args.take { startup_step("both sockets ready"); }
            (wayland, ipc)
        }
    };
    // SAFETY: the handler only stores into an atomic.
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    // The renderer for shaders and frames compiles after the first picture is on the screen, or at the first question
    // about it (`Server::ensure_picture`): nothing at the start needs it.
    let picture_pending = gl.is_some();
    let slow_paint = Duration::from_millis(std::env::var("POCKET_FB_SLOW_PAINT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    let dmabuf = load_dmabuf(args.dmabuf, gl.as_ref());
    let mut server = Server { fb, clients: HashMap::new(), focus: None, next_con: 100, next_client: 0, frames: 0, copy: Duration::ZERO, worst: Duration::ZERO, upload: Duration::ZERO, present: Duration::ZERO, uploads: 0, uploaded_rows: 0, slow_paint, gl, gl_config, gl_suspended: false, gl_to_file, pace: Pace::default(), anim: None, next_page: None, cross_next: false, picture: None, picture_pending, picture_pid: None, shown_by_picture: false, ipc_pid: None, hud: None, media: None, native_port: None, native_port_saved: None, tints: HashMap::new(), cpu: CpuCopy::default(), dmabuf_wanted: args.dmabuf, dmabuf, imports: Imports::new(), said_unasked: false, first_picture: FirstPicture::default(), quiet: None, restyle_at: None, private: None };
    let mut ipcs: Vec<IpcConn> = Vec::new();
    while !STOP.load(Ordering::Relaxed) {
        let mut polls = vec![libc::pollfd { fd: wayland.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: ipc.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        let keys: Vec<u64> = server.clients.keys().copied().collect();
        for k in &keys {
            let c = &server.clients[k];
            let events = libc::POLLIN | if c.output.is_empty() { 0 } else { libc::POLLOUT };
            polls.push(libc::pollfd { fd: c.stream.as_raw_fd(), events, revents: 0 });
        }
        for conn in &ipcs {
            polls.push(libc::pollfd { fd: conn.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        // At the end: the clients and the IPC connections are found by their place in the list.
        polls.extend(server.unfinished().map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        // SAFETY: `polls` is a live array of that length.
        // While the GPU animates on a lit screen the loop doesn't wait: the swap in `animate` paces it.
        let timeout = wake_by(server.restyle_at, poll_timeout_ms(server.anim.is_some(), server.fb.blanked));
        let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, timeout) };
        if n <= 0 {
            server.drop_dead();
            server.restyle_if_due();
            server.animate();
            continue;
        }
        if polls[0].revents != 0 {
            while let Ok((s, _)) = wayland.accept() {
                server.next_client += 1;
                server.clients.insert(server.next_client, Client::new(s));
            }
        }
        // Those accepted below have no entry in `polls` yet.
        let polled_ipcs = ipcs.len();
        if polls[1].revents != 0 {
            while let Ok((s, _)) = ipc.accept() {
                ipcs.push(IpcConn::new(s));
            }
        }
        for (i, k) in keys.iter().enumerate() {
            let re = polls[2 + i].revents;
            if re == 0 {
                continue;
            }
            let Some(c) = server.clients.get_mut(k) else { continue };
            c.flush();
            if re & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
                c.receive();
            }
            server.handle(*k);
        }
        let first_ipc = 2 + keys.len();
        let mut gone = Vec::new();
        for i in 0..polled_ipcs {
            if polls[first_ipc + i].revents != 0 {
                if serve_conn(&mut server, &mut ipcs[i]) == ConnState::Closed {
                    gone.push(i);
                }
            }
        }
        for i in gone.into_iter().rev() {
            ipcs.remove(i);
        }
        for (key, surface) in server.waiting() {
            server.latch_ready(key, surface);
        }
        server.drop_dead();
        server.restyle_if_due();
        server.animate();
        if server.frames > 0 {
            server.ensure_picture();
        }
    }
    if server.frames > 0 {
        let way = if server.gl.is_some() { "gl" } else { "copy" };
        let each = |d: Duration| d.as_secs_f64() * 1000.0 / server.frames as f64;
        eprintln!("pocket-fb: {} frames, {way} {:.2} ms each, worst {:.2} ms", server.frames, each(server.copy), server.worst.as_secs_f64() * 1000.0);
        if server.gl.is_some() {
            eprintln!("pocket-fb: of that, upload {:.2} ms, draw and swap {:.2} ms", each(server.upload), each(server.present));
            if server.uploads > 0 {
                eprintln!("pocket-fb: {} rows a picture into the texture ({} pictures)", server.uploaded_rows / server.uploads, server.uploads);
            }
        }
        let p = &server.pace;
        if p.gaps > 0 {
            eprintln!("pocket-fb: while moving: {} frames, {:.2} ms apart ({:.1} fps), late (over {} ms) {}, worst {:.2} ms", p.gaps, p.total.as_secs_f64() * 1000.0 / p.gaps as f64, p.gaps as f64 / p.total.as_secs_f64(), LATE.as_millis(), p.late, p.worst.as_secs_f64() * 1000.0);
        }
    }
    server.dmabuf = None;
    // The page we found shows again, with the picture as we found it (`Fb`'s drop).
    if server.gl.take().is_some() || server.gl_suspended {
        server.fb.restore_pan();
    }
    let _ = std::fs::remove_file(&args.wayland);
    let _ = std::fs::remove_file(&args.ipc);
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("pocket-fb: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes this thread asked the heap for: the CPU copy's frames after the first must ask for none.
    struct Counting;
    thread_local! { static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    fn asked(n: usize) {
        let _ = ASKED.try_with(|a| a.set(a.get() + n));
    }
    // SAFETY: every call goes on to the system allocator unchanged; the count is a thread-local cell, which allocates nothing.
    unsafe impl std::alloc::GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
            asked(l.size());
            unsafe { std::alloc::System.alloc(l) }
        }
        unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
            asked(l.size());
            unsafe { std::alloc::System.alloc_zeroed(l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, size: usize) -> *mut u8 {
            asked(size);
            unsafe { std::alloc::System.realloc(p, l, size) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
            unsafe { std::alloc::System.dealloc(p, l) }
        }
    }
    #[global_allocator]
    static HEAP: Counting = Counting;

    /// A game's picture in wl_shm's XRGB8888, `seed` making each one different.
    fn game_picture(w: u32, h: u32, seed: u8) -> Vec<u8> {
        (0..w * h).flat_map(|i| [(i as u8).wrapping_add(seed), (i >> 8) as u8, seed, 0]).collect()
    }

    /// What the screen shows after a picture: the framebuffer file's bytes.
    fn screen_of(path: &std::path::Path) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    /// The Brick without its GPU path and dArkOS: a game's picture goes to the screen through the CPU copy on every frame.
    /// That made three fresh screen-sized buffers each time (6–9 MB a frame on the Brick); kept buffers
    /// take none after the first frame. And a kept buffer must not show what the last picture left: an SNES picture,
    /// then a GBA one (smaller, its black border wider), then a tinted one, each shows exactly as a fresh copy would.
    #[test]
    fn the_cpu_copy_keeps_its_buffers_from_frame_to_frame_and_shows_each_picture_as_a_fresh_copy() {
        let (sw, sh) = (1024u32, 768u32);
        let dir = tempfile::Builder::new().prefix("pocket-fb-cpu-copy-").tempdir().unwrap();
        let path = dir.path().join("fb");
        std::fs::write(&path, vec![0u8; (sw * sh * 4) as usize]).unwrap();
        let mut fb = Fb::open(path.to_str().unwrap(), Some((sw, sh, 32)), false, false, false, false, Turn::None, true).unwrap();
        let mut cpu = CpuCopy::default();
        let warm = [0xffff, 0xe000, 0xc000];
        // The screen a fresh copy of each picture makes (the old way: a Frame, a zeroed screen, `blit`).
        let fresh = |pixels: &[u8], w: u32, h: u32, gain: [u32; 3]| -> Vec<u8> {
            let mut buf = Vec::new();
            let pixels = tinted(pixels, gain, &mut buf);
            let frame = pocket_ui::libretro::Frame { width: w, height: h, pitch: w as usize * 4, format: pocket_ui::libretro::PIXEL_XRGB8888, data: pixels.to_vec() };
            let mut px = vec![0u32; (sw * sh) as usize];
            pocket_ui::soft_screen::blit(&frame, &mut px, sw as usize, sh as usize);
            px.iter().flat_map(|p| { let [b, g, r, _] = p.to_le_bytes(); [b, g, r, 0xff] }).collect()
        };
        let snes = game_picture(256, 224, 1);
        let gba = game_picture(240, 160, 2);
        cpu.show(&mut fb, &snes, 256, 224, 256 * 4, pocket_ui::brick_gl::NO_GAIN);
        assert_eq!(screen_of(&path), fresh(&snes, 256, 224, pocket_ui::brick_gl::NO_GAIN), "the SNES picture");
        cpu.show(&mut fb, &gba, 240, 160, 240 * 4, pocket_ui::brick_gl::NO_GAIN);
        assert_eq!(screen_of(&path), fresh(&gba, 240, 160, pocket_ui::brick_gl::NO_GAIN), "the GBA picture after it: nothing of the SNES one left");
        cpu.show(&mut fb, &gba, 240, 160, 240 * 4, warm);
        assert_eq!(screen_of(&path), fresh(&gba, 240, 160, warm), "tinted");
        for seed in 0..10 {
            let next = game_picture(240, 160, seed);
            let before_this = ASKED.with(|a| a.get());
            cpu.show(&mut fb, &next, 240, 160, 240 * 4, if seed % 2 == 0 { warm } else { pocket_ui::brick_gl::NO_GAIN });
            assert_eq!(ASKED.with(|a| a.get()), before_this, "frame {seed} asked the heap for memory");
        }
        drop(fb);
    }

    /// The MiniLoong Pocket 1 on dArkOS (docs/DARKOS.md "Turned panels"): its panel is 720x960 portrait, used lying down;
    /// dArkOS turns its console with fbcon `rotate:3` and its SDL with RGA's 270°. pocket-fb wrote the clients' pictures
    /// straight into fb0, so a 960x720 shelf would have been cut and lain on its side. The clients see 960x720 and each
    /// pixel lands where `Turn::to_panel` says, for both turns, whole screens and smaller pictures alike.
    #[test]
    fn a_turned_panel_shows_the_landscape_screen_a_quarter_turned() {
        // A picture whose every pixel is its own number, onto a panel page with a stride wider than its rows.
        for turn in [Turn::Cw, Turn::Ccw] {
            for (w, h, cols, rows) in [(5usize, 3usize, 5usize, 3usize), (5, 3, 4, 2), (5, 3, 1, 3)] {
                let px: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, (i >> 8) as u8, 7, 0]).collect();
                let (pw, ph) = (h, w);
                let out_stride = pw * 4 + 8;
                let mut out = vec![0xeeu8; out_stride * ph];
                let mut scratch = Vec::new();
                turn_into(turn, Format::Bits32 { r: 16, g: 8, b: 0, alpha: 0xff00_0000 }, &px, w * 4, (cols, rows), (w, h), out_stride, &mut scratch, &mut out);
                for y in 0..h {
                    for x in 0..w {
                        let (c, r) = turn.to_panel((x, y), (w, h));
                        let got = &out[r * out_stride + c * 4..r * out_stride + c * 4 + 4];
                        if x < cols && y < rows {
                            assert_eq!(got, [(y * w + x) as u8, 0, 7, 0xff], "{turn:?} {cols}x{rows}: ({x}, {y}) at panel ({c}, {r})");
                        } else {
                            assert_eq!(got, [0xee; 4], "{turn:?} {cols}x{rows}: ({x}, {y}) is outside the picture, the panel keeps it");
                        }
                    }
                }
                assert!(out.chunks(out_stride).all(|row| row[pw * 4..] == [0xee; 8]), "the stride's padding stays untouched");
                // The rectangle a positioned write sends (RK3326's pwrite) is exactly what the picture covers.
                let (r0, nr, c0, nc) = turn.panel_rect((cols, rows), (w, h));
                for y in 0..rows {
                    for x in 0..cols {
                        let (c, r) = turn.to_panel((x, y), (w, h));
                        assert!((r0..r0 + nr).contains(&r) && (c0..c0 + nc).contains(&c), "{turn:?} {cols}x{rows}: ({x}, {y})");
                    }
                }
                assert_eq!(nr * nc, cols * rows, "{turn:?} {cols}x{rows}: no more than the picture");
            }
        }
        // The real panel: 720x960 turned anticlockwise (dArkOS's fbcon rotate:3) is a 960x720 screen; the picture's top left
        // is the panel's bottom left, its top right the panel's top left (the panel's left edge is the screen's top).
        let dir = tempfile::Builder::new().prefix("pocket-fb-turn-").tempdir().unwrap();
        let path = dir.path().join("fb");
        std::fs::write(&path, vec![0u8; 720 * 960 * 4]).unwrap();
        let mut fb = Fb::open(path.to_str().unwrap(), Some((720, 960, 32)), false, false, false, false, Turn::Ccw, true).unwrap();
        assert_eq!((fb.width, fb.height, fb.cols, fb.rows), (960, 720, 720, 960));
        let mut pic = vec![0u8; 960 * 720 * 4];
        let mut put = |x: usize, y: usize, bgr: [u8; 3]| pic[(y * 960 + x) * 4..(y * 960 + x) * 4 + 3].copy_from_slice(&bgr);
        put(0, 0, [0, 0, 0xff]);
        put(959, 0, [0, 0xff, 0]);
        put(0, 719, [0xff, 0, 0]);
        fb.show(&pic, 960, 720, 960 * 4);
        let panel = std::fs::read(&path).unwrap();
        let at = |c: usize, r: usize| &panel[(r * 720 + c) * 4..(r * 720 + c) * 4 + 3];
        assert_eq!(at(0, 959), [0, 0, 0xff], "top left of the screen: the panel's bottom left");
        assert_eq!(at(0, 0), [0, 0xff, 0], "top right: the panel's top left");
        assert_eq!(at(719, 959), [0xff, 0, 0], "bottom left: the panel's bottom right");
        drop(fb);
        assert_eq!(untwist(Turn::Ccw, &[1, 2, 3, 4, 5, 6], (2, 1), 1), [4, 5, 6, 1, 2, 3], "a native port's screenshot comes back the right way up");
        assert_eq!(parse_args(["--wayland", "w", "--ipc", "i", "--turn", "ccw"].map(String::from).into_iter()).map(|a| a.turn), Ok(Turn::Ccw));
        assert!(parse_args(["--wayland", "w", "--ipc", "i", "--turn", "sideways"].map(String::from).into_iter()).is_err());
        // The Smart Pro S: the screen through DRM/GBM, trusted without fb0's read-back (its scan-out is not fb0).
        let gbm = parse_args(["--wayland", "w", "--ipc", "i", "--gl", "--gl-window", "gbm", "--gl-trust"].map(String::from).into_iter()).unwrap();
        assert!(gbm.gl && gbm.gl_trust);
        assert_eq!(gbm.gl_window, "gbm");
        let still = parse_args(["--picture", "p.png", "--gl", "--gl-window", "gbm"].map(String::from).into_iter()).unwrap();
        assert_eq!((still.gl_window.as_str(), still.gl_trust), ("gbm", false));
        assert_eq!(still.output, None);
        let output = |v: &str| parse_args(["--wayland", "w", "--ipc", "i", "--output", v].map(String::from).into_iter()).map(|a| a.output);
        assert_eq!((output("tv"), output("panel")), (Ok(Some(Output::Tv)), Ok(Some(Output::Panel))));
        assert!(output("hdmi").is_err());
        // The A133P boards keep PowerVR's Null WSI when nothing is named.
        assert_eq!(parse_args(["--wayland", "w", "--ipc", "i", "--gl"].map(String::from).into_iter()).unwrap().gl_window, "null");
        assert!(parse_args(["--wayland", "w", "--ipc", "i", "--gl-window"].map(String::from).into_iter()).err().is_some_and(|e| e.contains("gbm")));
        // A 720x480 screen whose virtual size holds two pages passed start.sh's check as 720x960. pocket-fb
        // reads fbdev's own xres and yres and refuses it.
        let args = parse_args(["--wayland", "w", "--ipc", "i", "--panel", "720x960"].map(String::from).into_iter()).unwrap();
        assert_eq!(args.panel, Some((720, 960)));
        let fb = Fb::open(path.to_str().unwrap(), Some((720, 960, 32)), false, false, false, false, Turn::Ccw, true).unwrap();
        assert!(panel_is(&fb, args.panel).is_ok() && panel_is(&fb, None).is_ok());
        assert_eq!(panel_is(&fb, Some((720, 480))), Err("the screen is 720x960, this board's panel is 720x480".to_string()));
    }

    #[test]
    fn a_message_fits_a_640_pixel_screen_and_keeps_its_big_letters_where_it_fits() {
        let text = "pocket-ui can't start|The RG503's 960x544 screen is not supported by this test version yet.|Only 640x480 and 720x720 handhelds for now.|(details: ports/pocket-ui/logs/start.log)";
        let (scale, lines) = message_layout(text, 640);
        assert_eq!(scale, 2);
        assert!(lines.iter().all(|l| 32 + l.chars().count() * 8 * scale <= 640 - 32), "{lines:?}");
        assert_eq!(lines.join(" "), text.replace('|', " "), "every word kept, in order");
        assert_eq!(message_layout("No screen.|Copy it again.", 640), (4, vec!["No screen.".to_string(), "Copy it again.".to_string()]));
        assert_eq!(message_layout(text, 1024).0, 2, "the Brick: its longest line fits at 2x");
    }

    const BLUE_ISH: [u8; 4] = [0x10, 0x20, 0x30, 0x00];

    #[test]
    fn the_usual_32_bit_layout_only_gets_opaque_alpha() {
        let mut d = [0u8; 4];
        convert_row(Format::Bits32 { r: 16, g: 8, b: 0, alpha: 0xff00_0000 }, &BLUE_ISH, &mut d);
        assert_eq!(d, [0x10, 0x20, 0x30, 0xff]);
    }

    #[test]
    fn swapped_channels_land_where_the_framebuffer_says() {
        let mut d = [0u8; 4];
        convert_row(Format::Bits32 { r: 0, g: 8, b: 16, alpha: 0xff00_0000 }, &BLUE_ISH, &mut d);
        assert_eq!(d, [0x30, 0x20, 0x10, 0xff]);
    }

    #[test]
    fn sixteen_bits_keep_the_top_bits_of_each_channel() {
        let mut d = [0u8; 2];
        convert_row(Format::Rgb565, &[0xff, 0x00, 0xff, 0x00], &mut d);
        assert_eq!(u16::from_le_bytes(d), 0xf81f);
    }

    #[test]
    fn a_framebuffer_without_alpha_stays_without() {
        let v = VarInfo { bits_per_pixel: 32, red: Bitfield { offset: 16, length: 8, msb_right: 0 }, green: Bitfield { offset: 8, length: 8, msb_right: 0 }, blue: Bitfield { offset: 0, length: 8, msb_right: 0 }, ..VarInfo::default() };
        assert_eq!(Format::from_var(&v), Some(Format::Bits32 { r: 16, g: 8, b: 0, alpha: 0 }));
    }

    /// fbdev's report: `w`x`h` on a double-height virtual screen at 32 bits, showing page `page` (0 or 1).
    fn var32(w: u32, h: u32, page: u32) -> VarInfo {
        VarInfo { xres: w, yres: h, xres_virtual: w, yres_virtual: h * 2, yoffset: h * page, bits_per_pixel: 32, ..VarInfo::default() }
    }

    /// BaseOS's sunxi fb0 after `brick-hw fb-resize 1280 720` from the 640x480 panel (Slice 3 audit P0): two 1280x720x32 pages
    /// (0x708000 bytes), but the panel's 2560-byte line length kept.
    const HDMI_MEM: u32 = 0x708000;

    #[test]
    fn the_panels_own_line_length_is_kept() {
        assert_eq!(scanout(&var32(640, 480, 0), 2560, 640 * 960 * 4, 4), Ok(Scanout { stride: 2560, visible: 0 }));
        assert_eq!(scanout(&var32(640, 480, 1), 2560, 640 * 960 * 4, 4), Ok(Scanout { stride: 2560, visible: 480 * 2560 }));
        // A padded line (wider than the visible row) is the kernel's to choose.
        assert_eq!(scanout(&var32(640, 480, 0), 2816, 2816 * 960, 4), Ok(Scanout { stride: 2816, visible: 0 }));
    }

    #[test]
    fn a_stale_panel_line_length_on_hdmi_takes_the_real_1280_pixel_row() {
        assert_eq!(scanout(&var32(1280, 720, 0), 2560, HDMI_MEM, 4), Ok(Scanout { stride: 5120, visible: 0 }));
        let second = scanout(&var32(1280, 720, 1), 2560, HDMI_MEM, 4).unwrap();
        assert_eq!(second, Scanout { stride: 5120, visible: 720 * 5120 });
        assert_eq!(second.visible + second.stride * 720, HDMI_MEM as usize, "the second page ends exactly at the end of the memory");
        // The RG28XX's (480x640 panel, 1920 bytes) and the CubeXX's (720x720, 2880 bytes) stale lines alike.
        assert_eq!(scanout(&var32(1280, 720, 0), 1920, HDMI_MEM, 4).map(|s| s.stride), Ok(5120));
        assert_eq!(scanout(&var32(1280, 720, 1), 2880, HDMI_MEM, 4).map(|s| s.stride), Ok(5120));
    }

    #[test]
    fn a_geometry_the_copy_cannot_use_is_an_error_not_a_panic() {
        // One page of memory, the second page on show.
        assert!(scanout(&var32(1280, 720, 1), 2560, 1280 * 720 * 4, 4).is_err());
        // The stale line length alone would fit, the real rows don't.
        assert!(scanout(&var32(1280, 720, 0), 2560, 3_000_000, 4).is_err());
        // A kernel line length that fits the row but not the memory.
        assert!(scanout(&var32(640, 480, 1), 2560, 2560 * 480, 4).is_err());
        assert!(scanout(&VarInfo { bits_per_pixel: 24, ..var32(1280, 720, 0) }, 3840, HDMI_MEM, 4).is_err());
        assert!(scanout(&VarInfo { xres: 0, ..var32(1280, 720, 0) }, 5120, HDMI_MEM, 4).is_err());
        assert!(scanout(&VarInfo { yoffset: u32::MAX, ..var32(1280, 720, 0) }, 2560, HDMI_MEM, 4).is_err(), "no overflow either");
    }

    /// The CPU copy of a whole frame on both screens, on the page the kernel shows, through `Fb::show` with the geometry
    /// `scanout` gives: every row lands inside the memory, on its own row, and the other page stays untouched.
    #[test]
    fn a_full_cpu_frame_lands_inside_the_memory_on_the_panel_and_on_hdmi() {
        for (w, h, line, mem) in [(640usize, 480usize, 2560u32, 640 * 960 * 4u32), (1280, 720, 2560, HDMI_MEM)] {
            let scan = scanout(&var32(w as u32, h as u32, 1), line, mem, 4).unwrap();
            let dir = tempfile::Builder::new().prefix("pocket-fb-scanout-").tempdir().unwrap();
            let path = dir.path().join("fb0");
            std::fs::write(&path, vec![0xeeu8; mem as usize]).unwrap();
            {
                // The file is the kernel's memory: both pages, mapped whole; then the kernel's geometry.
                let mut fb = Fb::open(path.to_str().unwrap(), Some((w as u32, h as u32 * 2, 32)), false, false, false, false, Turn::None, false).unwrap();
                assert_eq!(fb.map_len, mem as usize);
                (fb.height, fb.rows, fb.stride, fb.visible) = (h as u32, h as u32, scan.stride, scan.visible);
                let pixels: Vec<u8> = (0..w * h).flat_map(|i| (0x0011_2233u32 + (i as u32 % 7)).to_le_bytes()).collect();
                fb.show(&pixels, w as u32, h as u32, w * 4);
            }
            let out = std::fs::read(&path).unwrap();
            assert_eq!(out.len(), mem as usize);
            assert!(out[..scan.visible].iter().all(|&b| b == 0xee), "{w}x{h}: the page not on show stays as it was");
            for (y, x) in [(0, 0), (h / 2, w / 2), (h - 1, 0), (h - 1, w - 1)] {
                let at = scan.visible + y * scan.stride + x * 4;
                let i = (y * w + x) as u32 % 7;
                assert_eq!(out[at..at + 4], (0xff11_2233u32 + i).to_le_bytes(), "{w}x{h}: pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn the_kernel_structs_have_the_kernels_sizes() {
        assert_eq!(std::mem::size_of::<VarInfo>(), 160);
        assert_eq!(std::mem::offset_of!(FixInfo, line_length), 48);
    }

    #[test]
    fn control_rs_commands_split_and_parse() {
        let line = r#"[app_id="^(?!pocket-ui$).*"] fullscreen disable; [class=".*"] fullscreen disable; [app_id="pocket-ui"] focus; [app_id="pocket-ui"] fullscreen enable"#;
        let parts = split_commands(line);
        assert_eq!(parts.len(), 4);
        assert_eq!(parse_command(&parts[2]), (Some(r#"app_id="pocket-ui""#.to_string()), "focus".to_string()));
        let (c, a) = parse_command(r#"for_window [app_id="^(?!pocket-ui$).*"] fullscreen enable, focus"#);
        assert_eq!(c, None);
        assert!(a.starts_with("for_window"));
    }

    #[test]
    fn criteria_as_control_rs_writes_them() {
        assert!(criteria_match(r#"app_id="pocket-ui""#, 7, "pocket-ui"));
        assert!(!criteria_match(r#"app_id="pocket-ui""#, 7, "pocket-core"));
        assert!(criteria_match(r#"app_id="^(?!pocket-ui$).*""#, 7, "pocket-core"));
        assert!(!criteria_match(r#"app_id="^(?!pocket-ui$).*""#, 7, "pocket-ui"));
        assert!(criteria_match("con_id=7", 7, "x"));
        assert!(!criteria_match("con_id=8", 7, "x"));
        assert!(!criteria_match(r#"class=".*""#, 7, "x"));
        assert!(criteria_match(r#"app_id="^(?!pocket-ui(-second)?$).*""#, 7, "pocket-core"));
        assert!(!criteria_match(r#"app_id="^(?!pocket-ui(-second)?$).*""#, 7, "pocket-ui-second"));
        assert!(!criteria_match(r#"app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*""#, 7, "drastic"));
        assert!(criteria_match(r#"app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*""#, 7, "mgba"));
    }
}

#[cfg(test)]
mod native_capture_tests {
    use super::*;

    struct Memory { words: Vec<u32>, offset: usize }
    impl Memory {
        fn new(offset: usize) -> Self { Self { words: vec![0; 32], offset } }
        fn pixel(&mut self, at: usize, bytes: &[u8]) {
            // SAFETY: words are initialized; this fixture writes only within their backing bytes.
            let data = unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), self.words.len() * 4) };
            data[self.offset + at..self.offset + at + bytes.len()].copy_from_slice(bytes);
        }
        fn memory(&self) -> *const u8 { unsafe { self.words.as_ptr().cast::<u8>().add(self.offset) } }
    }

    const BGR: Format = Format::Bits32 { r: 16, g: 8, b: 0, alpha: 0xff000000 };
    const COLOURS: [u8; 12] = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];

    #[test]
    fn a_native_32bit_pause_frame_preserves_colours_pan_and_stride() {
        let mut source = Memory::new(0);
        for (at, pixel) in [(32, [0, 0, 255, 0]), (36, [0, 255, 0, 0]), (48, [255, 0, 0, 0]), (52, [255, 255, 255, 0])] { source.pixel(at, &pixel); }
        // SAFETY: this fixture contains both visible rows, including their stride padding.
        let rgb = unsafe { native_rgb(source.memory(), 2, 2, 32, 16, BGR) };
        assert_eq!(rgb, COLOURS, "the displayed pan page and its colours must survive capture");
    }

    #[test]
    fn a_native_565_pause_frame_preserves_colours() {
        let mut source = Memory::new(0);
        for (at, pixel) in [(16, 0xf800u16), (18, 0x07e0), (24, 0x001f), (26, 0xffff)] { source.pixel(at, &pixel.to_le_bytes()); }
        // SAFETY: both visible rows are within the initialized backing bytes.
        let rgb = unsafe { native_rgb(source.memory(), 2, 2, 16, 8, Format::Rgb565) };
        assert_eq!(rgb, COLOURS);
    }

    #[test]
    fn unaligned_native_mapping_offset_or_stride_keeps_the_same_picture_safely() {
        for (base, visible, stride) in [(1, 0, 8), (0, 1, 8), (0, 0, 9)] {
            let mut source = Memory::new(base);
            for (at, pixel) in [(visible, [0, 0, 255, 0]), (visible + 4, [0, 255, 0, 0]), (visible + stride, [255, 0, 0, 0]), (visible + stride + 4, [255, 255, 255, 0])] { source.pixel(at, &pixel); }
            // SAFETY: the deliberately unaligned fixture still includes all complete pixels.
            assert_eq!(unsafe { native_rgb(source.memory(), 2, 2, visible, stride, BGR) }, COLOURS);
        }
        let mut source = Memory::new(1);
        source.pixel(0, &0xf800u16.to_le_bytes());
        source.pixel(2, &0x07e0u16.to_le_bytes());
        // SAFETY: two complete, deliberately unaligned 16-bit pixels.
        assert_eq!(unsafe { native_rgb(source.memory(), 2, 1, 0, 4, Format::Rgb565) }, COLOURS[..6]);
    }

    #[test]
    fn native_channel_order_remains_the_framebuffers_order() {
        let mut source = Memory::new(0);
        source.pixel(0, &[255, 0, 0, 0]);
        // SAFETY: one initialized pixel; this framebuffer stores red in its low byte.
        let rgb = unsafe { native_rgb(source.memory(), 1, 1, 0, 4, Format::Bits32 { r: 0, g: 8, b: 16, alpha: 0 }) };
        assert_eq!(rgb, [255, 0, 0]);
    }
}

#[cfg(test)]
mod compositor_tests {
    use super::*;

    fn test_server(dir: &std::path::Path) -> Server {
        let fb_path = dir.join("fb0");
        std::fs::write(&fb_path, vec![0u8; 16 * 16 * 4]).unwrap();
        let fb = Fb::open(fb_path.to_str().unwrap(), Some((16, 16, 32)), false, false, false, false, Turn::None, true).unwrap();
        Server {
            fb,
            clients: HashMap::new(),
            focus: None,
            next_con: 100,
            next_client: 0,
            frames: 0,
            copy: Duration::ZERO,
            worst: Duration::ZERO,
            upload: Duration::ZERO,
            present: Duration::ZERO,
            uploads: 0,
            uploaded_rows: 0,
            slow_paint: Duration::ZERO,
            gl: None,
            gl_config: None,
            gl_suspended: false,
            gl_to_file: false,
            pace: Pace::default(),
            anim: None,
            next_page: None,
            cross_next: false,
            picture: None,
            picture_pending: false,
            picture_pid: None,
            shown_by_picture: false,
            ipc_pid: None,
            hud: None,
            media: None,
            native_port: None,
            native_port_saved: None,
            tints: HashMap::new(),
            cpu: CpuCopy::default(),
            dmabuf_wanted: false,
            dmabuf: None,
            imports: Imports::new(),
            said_unasked: false,
            first_picture: FirstPicture::default(),
            quiet: None,
            restyle_at: None,
            private: None,
        }
    }

    #[test]
    fn get_outputs_reports_fractional_scanout_refresh_and_keeps_the_framebuffer_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let server = test_server(dir.path());
        let mut mode = ModeInfo::sized(640, 480, 0);
        mode.clock = 25176;
        mode.htotal = 800;
        mode.vtotal = 525;
        let output = server.outputs_value(Some(mode), || panic!("unexpected panel query"));
        assert_eq!(output[0]["current_mode"]["refresh"], 59943);
        let output = server.outputs_value(None, || Some(62950));
        assert_eq!(output[0]["current_mode"]["refresh"], 62950);
        let output = server.outputs_value(None, || None);
        assert_eq!(output[0]["current_mode"]["refresh"], 60000);
    }

    /// The two lines come once each, only for a picture that reached the screen, and a black one is no bright one.
    #[test]
    fn the_first_pictures_are_said_once_and_only_when_they_are_on_the_screen() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let said = |s: &Server| (s.first_picture.any, s.first_picture.bright);
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0, 0, 0, 255]);
        server.fb.blanked = true;
        server.paint();
        assert_eq!(said(&server), (false, false), "a dark screen shows nothing");
        server.fb.blanked = false;
        server.paint();
        assert_eq!(said(&server), (true, false), "a black picture");
        attach_ui_buffer(dir.path(), &mut server, 2, 10, [0, 0, 9, 0]);
        server.paint();
        assert_eq!(said(&server), (true, true));

        let mut first = FirstPicture::default();
        let asked = std::cell::Cell::new(0);
        let stamp = || { asked.set(asked.get() + 1); format!(" at {}", asked.get()) };
        assert_eq!(first.shown(false, "gl", "CRTC 51, buffer 77", stamp), ["pocket-fb: first client picture on the screen (gl, CRTC 51, buffer 77) at 1"]);
        assert_eq!(first.shown(false, "gl", "CRTC 51, buffer 78", stamp), Vec::<String>::new());
        assert_eq!(asked.get(), 1, "nothing to say, nothing measured");
        assert_eq!(first.shown(true, "copy", "offset 0", stamp), ["pocket-fb: first bright client picture (copy, offset 0) at 2"]);
        assert!(!first.wanted() && first.shown(true, "gl", "CRTC 51, buffer 79", stamp).is_empty());
        // A first picture that is bright at once: two lines about one swap, with one time.
        assert_eq!(FirstPicture::default().shown(true, "gl", "CRTC 51, buffer 77", stamp), [
            "pocket-fb: first client picture on the screen (gl, CRTC 51, buffer 77) at 3",
            "pocket-fb: first bright client picture (gl, CRTC 51, buffer 77) at 3",
        ]);
    }

    #[test]
    fn a_picture_is_black_only_when_every_point_looked_at_is() {
        let (w, h, stride) = (640, 480, 640 * 4 + 64);
        let mut pixels = vec![0u8; stride * h];
        // The unused byte and what lies beside the rows don't count.
        for y in 0..h { pixels[y * stride + 3] = 255; pixels[y * stride + w * 4..(y + 1) * stride].fill(255); }
        assert!(!not_black(&pixels, w, h, stride));
        for y in 200..260 { pixels[y * stride + 1200..y * stride + 1360].fill(3); }
        assert!(not_black(&pixels, w, h, stride));
        assert!(not_black(&[1, 0, 0, 0], 1, 1, 4));
        assert!(!not_black(&[], 0, 0, 0) && !not_black(&[0; 8], 640, 480, 2560), "too short is no picture");
    }

    #[test]
    fn gpu_loss_repaints_the_current_frame_without_waiting_for_a_client() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [5, 6, 7, 0]);
        server.gl_config = Some(("gbm".into(), true));
        server.anim = Some(Anim::new(Moving::Cross(Instant::now())));
        server.picture_pending = true;
        server.lose_gl("page flip failed");
        assert_eq!(std::fs::read(dir.path().join("fb0")).unwrap()[..4], [5, 6, 7, 255]);
        assert!(!IpcHandler::run_action(&mut server, None, "pocket_gpu", None));
        assert!(server.anim.is_none() && !server.picture_pending && server.gl_config.is_none());
    }

    #[test]
    fn gpu_loss_closes_kms_before_the_first_framebuffer_write() {
        use std::cell::RefCell;
        struct FakeKms<'a>(&'a RefCell<Vec<&'static str>>);
        impl Drop for FakeKms<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("KMS closed");
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [1, 2, 3, 0]);
        let events = RefCell::new(Vec::new());
        after_scanout(Some(FakeKms(&events)), || {
            server.paint();
            assert_eq!(std::fs::read(dir.path().join("fb0")).unwrap()[..4], [1, 2, 3, 255]);
            events.borrow_mut().push("fb0 written");
        });
        assert_eq!(events.into_inner(), ["KMS closed", "fb0 written"]);
    }

    #[test]
    fn blanking_cancels_gpu_animation_and_returns_idle_poll_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        server.anim = Some(Anim::new(Moving::Cross(Instant::now())));
        server.cross_next = true;
        assert_eq!(poll_timeout_ms(server.anim.is_some(), server.fb.blanked), 0);

        assert!(IpcHandler::run_action(&mut server, None, "output * power off", None));
        assert!(server.fb.blanked);
        assert!(server.anim.is_none(), "power off must stop active GPU animation");
        assert!(server.next_page.is_none());
        assert!(!server.cross_next);
        assert_eq!(
            poll_timeout_ms(server.anim.is_some(), server.fb.blanked),
            1000,
            "blanked screen must not busy-spin poll with timeout 0"
        );
        // Even if an animation somehow lingered while blanked, poll must still sleep.
        assert_eq!(poll_timeout_ms(true, true), 1000);
    }

    #[test]
    fn picture_focus_skips_ui_and_cached_pid_cleans_up_dead_game() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());

        let (ui_srv, _ui_peer) = UnixStream::pair().unwrap();
        let mut ui = Client::new(ui_srv);
        ui.surfaces.insert(10, Surface { app_id: "pocket-ui".into(), configured: true, current: Some(1), toplevel: Some(11), con: 101, ..Surface::default() });
        server.clients.insert(1, ui);

        let (game_srv, game_peer) = UnixStream::pair().unwrap();
        let mut game = Client::new(game_srv);
        let game_pid = game.pid.expect("Client::new must cache peer PID");
        assert_eq!(game_pid, std::process::id() as i32);
        game.surfaces.insert(20, Surface { app_id: "pocket-core".into(), configured: true, toplevel: Some(21), con: 102, ..Surface::default() });
        server.clients.insert(2, game);

        server.picture_pid = Some(game_pid);

        // Focused on pocket-ui (Cozy launch or pause menu): pocket_picture must NOT treat it as the picture game.
        server.focus = Some((1, 10));
        assert!(!server.focus_uses_picture(), "pocket-ui surface must not trigger picture repaint");

        // Focused on pocket-core: picture path applies.
        server.focus = Some((2, 20));
        assert!(server.focus_uses_picture(), "game surface owned by picture_pid must use picture path");

        // Close peer socket and mark dead: drop_dead still cleans up picture_pid via cached Client::pid.
        drop(game_peer);
        server.clients.get_mut(&2).unwrap().dead = true;
        server.drop_dead();
        assert_eq!(server.picture_pid, None, "dead picture game must clear picture_pid");
        assert_eq!(server.focus, Some((1, 10)), "focus falls back to pocket-ui");
    }

    #[test]
    fn pid_criteria_matches_client_surface_in_pocket_fb() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());

        let (ui_srv, _ui_peer) = UnixStream::pair().unwrap();
        let mut ui = Client::new(ui_srv);
        ui.pid = Some(1001);
        ui.surfaces.insert(10, Surface { app_id: "pocket-ui".into(), configured: true, current: Some(1), toplevel: Some(11), con: 101, ..Surface::default() });
        server.clients.insert(1, ui);

        let (game_srv, _game_peer) = UnixStream::pair().unwrap();
        let mut game = Client::new(game_srv);
        game.pid = Some(2002);
        game.surfaces.insert(20, Surface { app_id: "azahar".into(), configured: true, current: Some(2), toplevel: Some(21), con: 102, ..Surface::default() });
        server.clients.insert(2, game);

        server.focus = Some((1, 10));
        assert!(IpcHandler::run_action(&mut server, Some(&Criteria::Pid(2002)), "focus", None));
        assert_eq!(server.focus, Some((2, 20)));
        assert!(!IpcHandler::run_action(&mut server, Some(&Criteria::Pid(9999)), "focus", None));
    }

    fn attach_ui_buffer(dir: &std::path::Path, server: &mut Server, key: u64, surface_id: u32, bgrx: [u8; 4]) {
        let shm = dir.join(format!("shm-{key}-{surface_id}"));
        let pixels: Vec<u8> = std::iter::repeat(bgrx).take(16 * 16).flatten().collect();
        std::fs::write(&shm, &pixels).unwrap();
        let file = std::fs::File::open(&shm).unwrap();
        let fd: std::os::fd::OwnedFd = file.into();
        let map = Pool::map(&fd, pixels.len()).unwrap();
        let (srv, _peer) = UnixStream::pair().unwrap();
        let mut client = Client::new(srv);
        client.pools.push(Some(Pool { fd, map, len: pixels.len() }));
        client.objects.insert(1, Obj::Buffer(Buffer { pool: 0, offset: 0, width: 16, height: 16, stride: 16 * 4 }));
        client.surfaces.insert(
            surface_id,
            Surface { app_id: "pocket-ui".into(), configured: true, current: Some(1), toplevel: Some(11), con: 101, ..Surface::default() },
        );
        server.clients.insert(key, client);
        server.focus = Some((key, surface_id));
    }

    /// A film's subtitle and bar on the bridge's own GPU path, read back from the screen: white letters over the film and over its look,
    /// gone with the next empty texts. In a process of its own, because Mesa's software GPU is asked for by the environment.
    #[test]
    fn a_films_texts_are_drawn_over_its_look_and_taken_away() {
        use pocket_ui::pocket_media_host::overlay::{Bar, State, Texts};
        const CHILD: &str = "POCKET_FB_TEST_FILM";
        let texts = Texts {
            sub: "Where is the harbour?".into(),
            seek: Bar { pos_us: 75_000_000, dur_us: Some(4_980_000_000), state: State::Plays, volume: None, note: String::new() }.to_wire(),
            large: false,
        };
        let asks = "pocket_overlay ?sub ?seek ?size";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let mut no_gpu = test_server(dir.path());
            assert!(!no_gpu.run_action(None, asks) && !no_gpu.run_action(None, &brick_picture::media_command(&texts)), "nothing draws them without a GPU");
            let test = "compositor_tests::a_films_texts_are_drawn_over_its_look_and_taken_away";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .envs([(CHILD, "1"), ("EGL_PLATFORM", "surfaceless"), ("LIBGL_ALWAYS_SOFTWARE", "1")])
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        const W: u32 = 640;
        const H: u32 = 480;
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let screen = dir.path().join("film");
        std::fs::write(&screen, vec![0u8; (W * H * 4) as usize]).unwrap();
        server.fb = Fb::open(screen.to_str().unwrap(), Some((W, H, 32)), false, false, false, false, Turn::None, true).unwrap();
        server.gl = start_gl(&mut server.fb, "pbuffer", false);
        if server.gl.is_none() {
            assert!(std::env::var_os("POCKET_REQUIRE_GL").is_none(), "no software GPU");
            eprintln!("SKIPPED: no software GPU; POCKET_REQUIRE_GL=1 requires it");
            return;
        }
        (server.gl_to_file, server.picture_pending) = (true, true);
        let me = std::process::id() as i32;
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0, 0, 0xc0, 0]);
        let film = server.clients.get_mut(&1).unwrap();
        film.pid = Some(me);
        film.surfaces.get_mut(&10).unwrap().app_id = "pocket-core".into();
        // How many pixels are pure white in the upper half and in the lower one.
        let shown = |server: &mut Server| {
            server.paint();
            let px = std::fs::read(&screen).unwrap();
            let white = |half: &[u8]| half.chunks_exact(4).filter(|p| p[..3] == [255; 3]).count();
            let (upper, lower) = px.split_at(px.len() / 2);
            (white(upper), white(lower))
        };
        let look = |effect: &str| {
            let values = [("scaling", "fullscreen"), ("effect", effect), ("frame", "none")].map(|(k, v)| (k.to_string(), v.to_string())).into();
            brick_picture::Request { system: String::new(), aspect: 0.0, turns: 0, frames_dirs: Vec::new(), values }.with_lines(Some(240)).command()
        };
        let run = |server: &mut Server, command: &str| IpcHandler::run_action(server, None, command, Some(me));
        assert!(run(&mut server, asks));
        assert!(!run(&mut server, "pocket_overlay ?sub ?hologram"));
        assert!(run(&mut server, &look("none")));
        assert_eq!(shown(&mut server), (0, 0), "nothing over the film yet");
        assert!(run(&mut server, &brick_picture::media_command(&texts)));
        let plain = shown(&mut server);
        assert!(plain.0 == 0 && plain.1 > 500, "letters and the bar, in the lower half: {plain:?}");
        assert!(run(&mut server, &look("phosphor")));
        assert_eq!(shown(&mut server), plain, "no line of the look goes through a letter");
        assert!(run(&mut server, &brick_picture::media_command(&Texts { large: true, ..texts.clone() })));
        let large = shown(&mut server);
        assert!(large.0 == 0 && large.1 > plain.1, "the same words in Large: {large:?} after {plain:?}");
        assert!(run(&mut server, &brick_picture::media_command(&texts)));
        assert_eq!(shown(&mut server), plain, "and back");
        assert!(run(&mut server, &brick_picture::media_command(&Texts { sub: String::new(), ..texts })));
        let bar = shown(&mut server);
        assert!(bar.1 > 0 && bar.1 < plain.1, "the bar alone: {bar:?} of {plain:?}");
        assert!(run(&mut server, &brick_picture::media_command(&Texts::default())));
        assert_eq!(shown(&mut server), (0, 0), "both gone");
        assert!(!run(&mut server, "pocket_overlay sub=zz"));
    }

    /// The client draws the next picture into the buffer it shares with the bridge.
    fn ui_draws(dir: &std::path::Path, bgrx: [u8; 4]) {
        use std::os::unix::fs::FileExt as _;
        let shm = std::fs::File::options().write(true).open(dir.join("shm-1-10")).unwrap();
        shm.write_all_at(&bgrx.repeat(16 * 16), 0).unwrap();
    }

    /// pocket-ui's window with two buffers and the socket it draws through: its pictures come as the requests of a real client.
    struct Drawing {
        socket: UnixStream,
        dir: std::path::PathBuf,
        next: u32,
    }

    impl Drawing {
        fn start(dir: &std::path::Path, server: &mut Server) -> Drawing {
            attach_ui_buffer(dir, server, 1, 10, [1, 1, 1, 0]);
            let (theirs, socket) = UnixStream::pair().unwrap();
            let c = server.clients.get_mut(&1).unwrap();
            (c.stream, c.pid) = (theirs, Some(std::process::id() as i32));
            c.objects.insert(10, Obj::Surface(10));
            Drawing { socket, dir: dir.into(), next: 100 }
        }

        /// A picture of one colour, sent. The server reads it with `take_in`.
        fn sends(&mut self, server: &mut Server, bgr: u8) {
            let path = self.dir.join(format!("picture-{}", self.next));
            std::fs::write(&path, [bgr, bgr, bgr, 0].repeat(16 * 16)).unwrap();
            let fd: OwnedFd = std::fs::File::open(&path).unwrap().into();
            let map = Pool::map(&fd, 16 * 16 * 4).unwrap();
            let c = server.clients.get_mut(&1).unwrap();
            c.pools.push(Some(Pool { fd, map, len: 16 * 16 * 4 }));
            c.objects.insert(self.next, Obj::Buffer(Buffer { pool: c.pools.len() - 1, offset: 0, width: 16, height: 16, stride: 16 * 4 }));
            self.attach(self.next);
            self.next += 1;
        }

        fn attach(&mut self, buffer: u32) {
            let words = [10, 1 | 20 << 16, buffer, 0, 0, 10, 6 | 8 << 16];
            self.socket.write_all(&words.map(u32::to_le_bytes).concat()).unwrap();
        }

        fn take_in(&self, server: &mut Server) {
            server.clients.get_mut(&1).unwrap().receive();
            server.handle(1);
        }
    }

    /// The brightness of the screenshot somebody gets now, None when it is refused; a refused one leaves no file behind.
    fn shot(dir: &std::path::Path, server: &mut Server) -> Option<u8> {
        let file = dir.join("shot.png");
        let taken = IpcHandler::run_action(server, None, &format!("pocket_grab {}", file.display()), None);
        assert_eq!(file.exists(), taken, "a file only with a picture");
        let png = taken.then(|| std::fs::read(&file).unwrap())?;
        std::fs::remove_file(&file).unwrap();
        let mut picture = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut rgb = vec![0; 16 * 16 * 4];
        picture.next_frame(&mut rgb).unwrap();
        Some(rgb[0])
    }

    /// While pocket-ui shows a secret, nobody gets its window as a picture, and not after it either until the window
    /// really shows another one: pictures it sent before the end may still be on their way.
    #[test]
    fn a_window_with_a_secret_is_in_no_screenshot_until_its_next_picture() {
        const SECRET: u8 = 200;
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let mut ui = Drawing::start(dir.path(), &mut server);
        let me = Some(std::process::id() as i32);
        let say = |server: &mut Server, words: &str| IpcHandler::run_action(server, None, &format!("pocket_private {words}"), me);
        ui.sends(&mut server, 7);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), Some(7), "an ordinary page");

        assert!(say(&mut server, "on 1"));
        assert_eq!(shot(dir.path(), &mut server), None, "from the answer on, before the secret is painted");
        ui.sends(&mut server, SECRET);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), None);

        // The last picture with the secret waits in the socket when the end is said.
        ui.sends(&mut server, SECRET + 1);
        assert!(say(&mut server, "off 1"));
        assert_eq!(shot(dir.path(), &mut server), None, "the secret is still on show");
        ui.attach(ui.next - 1);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), None, "the same picture again is no other one");
        ui.sends(&mut server, 9);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), Some(9), "the page without the secret");
    }

    /// Every picture from the time of the secret may have it on, not only the last one. A buffer from then that is shown again
    /// is held back too, and so is one that comes after an empty window. The page from before the secret is free again.
    #[test]
    fn an_older_picture_with_the_secret_is_in_no_screenshot_either() {
        const SECRET: u8 = 200;
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let mut ui = Drawing::start(dir.path(), &mut server);
        let me = Some(std::process::id() as i32);
        let say = |server: &mut Server, words: &str| IpcHandler::run_action(server, None, &format!("pocket_private {words}"), me);
        ui.sends(&mut server, 7);
        ui.take_in(&mut server);
        for round in 1..3 {
            assert!(say(&mut server, &format!("on {round}")));
            let first = ui.next;
            ui.sends(&mut server, SECRET);
            ui.take_in(&mut server);
            // Two in one go: the first of them was never on show.
            ui.sends(&mut server, SECRET + 1);
            ui.sends(&mut server, SECRET + 2);
            ui.take_in(&mut server);
            assert!(say(&mut server, &format!("off {round}")));
            for older in [first, first + 1, 0, first, first + 2] {
                ui.attach(older);
                ui.take_in(&mut server);
                assert_eq!(shot(dir.path(), &mut server), None, "round {round}: buffer {older} from the time of the secret");
            }
            ui.sends(&mut server, 7);
            ui.take_in(&mut server);
            assert_eq!(shot(dir.path(), &mut server), Some(7), "the page as it was before the secret");
        }

        // A second secret before the first is off the screen: what is on show at its start is not free.
        assert!(say(&mut server, "on 3"));
        let first = ui.next;
        ui.sends(&mut server, SECRET);
        ui.take_in(&mut server);
        assert!(say(&mut server, "off 3") && say(&mut server, "on 4") && say(&mut server, "off 4"));
        ui.attach(first);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), None, "the first secret");
        ui.sends(&mut server, 9);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), Some(9));
    }

    /// Only pocket-ui's own word counts, and a late one never ends a newer secret.
    #[test]
    fn a_late_or_foreign_word_does_not_free_a_secret() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let mut ui = Drawing::start(dir.path(), &mut server);
        let me = Some(std::process::id() as i32);
        let say = |server: &mut Server, words: &str, who: Option<i32>| IpcHandler::run_action(server, None, &format!("pocket_private {words}"), who);
        let parent = Some(std::os::unix::process::parent_id() as i32);
        for (words, who) in [("on 1", None), ("on 1", parent), ("on", me), ("on x", me), ("on 1 2", me), ("off 1", me), ("", me)] {
            assert!(!say(&mut server, words, who), "{words:?} by {who:?}");
        }
        assert!(shot(dir.path(), &mut server).is_some(), "nothing of it locked anything");

        assert!(say(&mut server, "on 1", me) && say(&mut server, "off 1", me) && say(&mut server, "on 2", me));
        assert!(!say(&mut server, "on 2", me) && !say(&mut server, "on 1", me), "only a newer one");
        assert!(!say(&mut server, "off 1", me) && !say(&mut server, "off 2", parent) && !say(&mut server, "off 2", None));
        ui.sends(&mut server, 9);
        ui.take_in(&mut server);
        assert_eq!(shot(dir.path(), &mut server), None, "the second secret is on show");
        server.drop_dead();
        assert_eq!(shot(dir.path(), &mut server), None, "its process still runs");
    }

    /// A game's own window can be photographed meanwhile. A native port draws on the page of the screen where the
    /// secret may still be.
    #[test]
    fn a_secret_behind_a_game_leaves_the_games_pictures_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let _ui = Drawing::start(dir.path(), &mut server);
        assert!(IpcHandler::run_action(&mut server, None, "pocket_private on 1", Some(std::process::id() as i32)));
        attach_ui_buffer(dir.path(), &mut server, 2, 10, [50, 50, 50, 0]);
        let game = server.clients.get_mut(&2).unwrap();
        game.pid = Some(1);
        game.surfaces.get_mut(&10).unwrap().app_id = "game".into();
        assert_eq!(shot(dir.path(), &mut server), Some(50));
        server.focus = Some(NATIVE_PORT);
        assert_eq!(shot(dir.path(), &mut server), None);
        server.focus = Some((1, 10));
        assert_eq!(shot(dir.path(), &mut server), None);
    }

    /// The suspend script switches the panel off (fb0/blank): a late redraw of the pause menu must not reach the screen between the
    /// answer to `pocket_quiet on` and `off`, and the wake shows the newest picture, not the one from before.
    #[test]
    fn a_redraw_while_the_system_goes_to_sleep_waits_for_the_wake() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x22, 0x44, 0x88, 0x00]);
        let first = || std::fs::read(dir.path().join("fb0")).unwrap()[..4].to_vec();
        server.paint();
        assert_eq!(first(), [0x22, 0x44, 0x88, 0xff]);
        server.anim = Some(Anim::new(Moving::Cross(Instant::now())));

        let me = std::process::id() as i32;
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet on", Some(me)));
        assert!(server.anim.is_none(), "an animation under way stops");
        ui_draws(dir.path(), [0x10, 0x20, 0x30, 0x00]);
        server.paint();
        IpcHandler::run_action(&mut server, Some(&Criteria::AppIdExact("pocket-ui".into())), "focus", Some(me));
        assert!(!IpcHandler::run_action(&mut server, None, "pocket_picture_shot 1 16 16", Some(me)), "no menu shot either");
        server.drop_dead();
        server.animate();
        assert_eq!(first(), [0x22, 0x44, 0x88, 0xff], "nothing reached the screen in the quiet");

        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet off", Some(me)));
        assert_eq!(first(), [0x10, 0x20, 0x30, 0xff], "the wake shows what was drawn meanwhile");
    }

    #[test]
    fn a_quiet_nobody_ends_is_over_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x22, 0x44, 0x88, 0x00]);
        let shown = || std::fs::read(dir.path().join("fb0")).unwrap()[..4] == [0x22, 0x44, 0x88, 0xff];
        // The pocket-ui that asked ended (a crash while asleep).
        let mut asker = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet on", Some(asker.id() as i32)));
        server.drop_dead();
        server.paint();
        assert!(!shown(), "still quiet while the asker lives");
        asker.kill().unwrap();
        asker.wait().unwrap();
        server.drop_dead();
        assert!(shown(), "drawn again once the asker is gone");
        // The `off` got lost: the time limit, not before a suspend and its recovery had theirs (70 s).
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet on", Some(std::process::id() as i32)));
        let now = Instant::now();
        assert!((1..=75).all(|s| !server.quiet_over(now + Duration::from_secs(s))));
        assert!((76..=120).any(|s| server.quiet_over(now + Duration::from_secs(s))));
    }

    /// Eight hours asleep on a kernel whose monotonic clock runs on: the first look after the wake comes before the suspend script
    /// has switched the panel on, and nothing may be drawn then.
    #[test]
    fn a_long_sleep_does_not_end_the_quiet_before_the_panel_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet on", Some(std::process::id() as i32)));
        let now = Instant::now();
        assert!(!server.quiet_over(now + Duration::from_secs(1)));
        assert!(!server.quiet_over(now + Duration::from_secs(8 * 3600)));
        assert!(!server.quiet_over(now + Duration::from_secs(8 * 3600 + 1)));
    }

    /// Whatever opens, compiles or draws on the GPU, or switches the panel, waits for the wake (or is refused at once), whoever asks:
    /// a port that ends, a game's settings and texts, a lit panel, the loop's own compile.
    #[test]
    fn nothing_touches_the_gpu_or_the_panel_in_the_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x22, 0x44, 0x88, 0x00]);
        let me = std::process::id() as i32;
        let begin = format!("pocket_port begin {me}");
        assert!(IpcHandler::run_action(&mut server, None, &begin, Some(me)));
        server.gl_suspended = true;
        server.fb.blanked = true;
        server.picture_pending = true;
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet on", Some(me)));

        let end = format!("pocket_port end {me}");
        for action in [end.as_str(), "output * power on", "pocket_overlay fps=3630", "pocket_picture off"] {
            assert!(IpcHandler::run_action(&mut server, None, action, Some(me)), "{action}: taken, for later");
        }
        for action in ["pocket_shaders", "pocket_picture_shot 1 16 16", "pocket_grab /nowhere.png"] {
            assert!(!IpcHandler::run_action(&mut server, None, action, Some(me)), "{action}: no picture now");
        }
        // The refusal says that it is one for the moment, so nobody takes it for a missing GPU.
        let said = |server: &mut Server| pocket_ui::sway_ipc_server::run_command_line(server, "pocket_shaders", Some(me));
        assert_eq!(said(&mut server), serde_json::json!([{"success": false, "error": "Not now."}]));
        server.ensure_picture();
        server.drop_dead();
        assert!(server.native_port.is_some() && server.gl_suspended, "the port's end would open the GPU again");
        assert!(server.fb.blanked, "the panel stays off");
        assert!(server.picture_pending, "no shader is compiled");

        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet off", Some(me)));
        assert!(server.native_port.is_none() && !server.gl_suspended && !server.fb.blanked, "done at the wake");
        assert_eq!(std::fs::read(dir.path().join("fb0")).unwrap()[..4], [0x22, 0x44, 0x88, 0xff], "and pocket-ui is on the screen");
        assert_eq!(said(&mut server), serde_json::json!([{"success": false, "error": "No matching node."}]), "no GPU here: a no that stays");
    }

    /// While a port has the GPU, or any port's start or end waits for the wake, settings are refused for the moment. `off` is taken.
    #[test]
    fn settings_in_the_quiet_are_refused_while_a_ports_command_waits() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        let mut second = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let (a, b) = (std::process::id(), second.id());
        let said = |server: &mut Server, action: &str| pocket_ui::sway_ipc_server::run_command_line(server, action, None);
        let yes = serde_json::json!([{"success": true}]);
        let not_now = serde_json::json!([{"success": false, "error": "Not now."}]);
        const SETTINGS: &str = "pocket_picture 67 1 0 2f effect=phosphor";
        server.gl_config = Some(("fbdev".into(), true));
        assert_eq!(said(&mut server, &format!("pocket_port begin {a}")), yes);
        server.gl_suspended = true;
        assert_eq!(said(&mut server, "pocket_quiet on"), yes);
        assert_eq!(said(&mut server, SETTINGS), not_now, "the first port has the GPU");
        // Starts that overlap: with the second port gone before the wake, the third has the GPU then.
        for port in [format!("end {a}"), format!("begin {b}"), format!("begin {a}"), format!("end {b}")] {
            assert_eq!(said(&mut server, &format!("pocket_port {port}")), yes);
            assert_eq!(said(&mut server, SETTINGS), not_now, "after {port}");
        }
        assert_eq!(said(&mut server, "pocket_picture off"), yes);
        second.kill().unwrap();
        second.wait().unwrap();
        assert_eq!(said(&mut server, "pocket_quiet off"), yes);
        assert_eq!(server.native_port.map(|p| p.0), Some(a as i32), "the third port has it");
        // The next sleep, with no port anywhere: kept for the wake as before. A port that only waits is enough for a no.
        assert_eq!(said(&mut server, &format!("pocket_port end {a}")), yes);
        assert_eq!(said(&mut server, "pocket_quiet on"), yes);
        assert_eq!(said(&mut server, SETTINGS), yes, "no port");
        assert_eq!(said(&mut server, &format!("pocket_port begin {a}")), yes);
        assert!(!server.gl_suspended);
        assert_eq!(said(&mut server, SETTINGS), not_now, "a port waits");
    }

    #[test]
    fn native_port_suspends_gl_paints_pause_menu_via_cpu_and_resumes_on_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x22, 0x44, 0x88, 0x00]);
        let fb_path = dir.path().join("fb0");

        // Register native port for the current live PID.
        let pid = std::process::id();
        assert!(IpcHandler::run_action(&mut server, None, &format!("pocket_port begin {pid}"), None));
        assert!(server.native_port.is_some());
        assert_eq!(server.focus, Some(NATIVE_PORT));

        // Simulate suspended GL state (as when started with --gl) and verify GPU queries stay off during the port.
        server.gl_config = Some(("fbdev".into(), true));
        server.anim = Some(Anim::new(Moving::Cross(Instant::now())));
        server.cross_next = true;
        server.picture_pending = true;
        server.picture_pid = Some(999);
        server.shown_by_picture = true;
        server.clear_gl_state(true);
        assert!(server.gl_suspended);
        assert!(server.anim.is_none() && !server.cross_next && !server.picture_pending && server.picture_pid.is_none() && !server.shown_by_picture);
        assert!(!IpcHandler::run_action(&mut server, None, "pocket_gpu", None));
        assert!(!IpcHandler::run_action(&mut server, None, "pocket_shaders", None));
        // Refused for the moment, also from a sleep that the port outlasts: taken then, the settings would be lost at the wake.
        let said = |server: &mut Server, action: &str| pocket_ui::sway_ipc_server::run_command_line(server, action, None);
        let not_now = serde_json::json!([{"success": false, "error": "Not now."}]);
        for quiet in ["pocket_quiet off", "pocket_quiet on"] {
            assert!(IpcHandler::run_action(&mut server, None, quiet, None));
            for action in ["pocket_shaders", "pocket_picture 67 0 0 2f"] {
                assert_eq!(said(&mut server, action), not_now, "{action} after {quiet}");
            }
        }
        assert!(IpcHandler::run_action(&mut server, None, "pocket_quiet off", None));

        // While the native port owns the GPU, focusing pocket-ui (the pause menu) must still paint via CPU copy into fb0.
        assert!(IpcHandler::run_action(&mut server, Some(&Criteria::AppIdExact("pocket-ui".into())), "focus", None));
        assert_eq!(server.focus, Some((1, 10)));
        let fb_bytes = std::fs::read(&fb_path).unwrap();
        assert_eq!(&fb_bytes[0..4], &[0x22, 0x44, 0x88, 0xff], "pause menu must paint onto fb0 via CPU copy while native port runs");

        // Ending the native port clears gl_suspended (re-opening or falling back to CPU copy cleanly without panic) and repaints.
        // Force EGL library failure to prove CPU-copy fallback when resume_gl cannot re-open EGL.
        server.gl_config = None;
        assert!(IpcHandler::run_action(&mut server, None, &format!("pocket_port end {pid}"), None));
        assert!(server.native_port.is_none());
        assert!(!server.gl_suspended);
        assert_eq!(server.focus, Some((1, 10)));
        // The GPU didn't come back: now it is a no that stays.
        for action in ["pocket_shaders", "pocket_picture 67 0 0 2f"] {
            assert_eq!(said(&mut server, action), serde_json::json!([{"success": false, "error": "No matching node."}]), "{action}");
        }
    }

    #[test]
    fn crashed_native_port_triggers_resume_and_fallback_in_drop_dead() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path());
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x10, 0x60, 0x90, 0x00]);
        let fb_path = dir.path().join("fb0");

        // Spawn a short-lived child, register it while alive, then let it exit before drop_dead().
        let mut child = std::process::Command::new("sh").args(["-c", "sleep 0.2"]).spawn().unwrap();
        let cpid = child.id();
        assert!(IpcHandler::run_action(&mut server, None, &format!("pocket_port begin {cpid}"), None));
        server.gl_suspended = true;
        assert_eq!(server.focus, Some(NATIVE_PORT));

        let _ = child.kill();
        let _ = child.wait();
        server.drop_dead();

        assert!(server.native_port.is_none(), "dead native port must be cleared");
        assert!(!server.gl_suspended, "dead native port must clear gl_suspended via resume_gl");
        assert_eq!(server.focus, Some((1, 10)), "focus must return to pocket-ui");
        let fb_bytes = std::fs::read(&fb_path).unwrap();
        assert_eq!(&fb_bytes[0..4], &[0x10, 0x60, 0x90, 0xff], "pocket-ui must repaint after native port crash");
    }

    #[test]
    fn native_port_pause_menu_snapshots_and_restores_fb0_page_without_strobing() {
        let dir = tempfile::tempdir().unwrap();
        let fb_path = dir.path().join("fb0-multi");
        let page_len = 16 * 16 * 4;

        // Two-page framebuffer simulating a Mali-fbdev double-buffered swapchain (page 0 + page 1).
        let page0_orig: Vec<u8> = (0..page_len).map(|i| ((i * 3 + 7) & 0xff) as u8).collect();
        let page1_orig: Vec<u8> = (0..page_len).map(|i| ((i * 5 + 19) & 0xff) as u8).collect();
        let mut initial = Vec::with_capacity(page_len * 2);
        initial.extend_from_slice(&page0_orig);
        initial.extend_from_slice(&page1_orig);
        std::fs::write(&fb_path, &initial).unwrap();

        // Map a 16x32 virtual framebuffer (two 16x16 pages), then view it as a 16x16 display panned to page 1.
        let mut fb = Fb::open(fb_path.to_str().unwrap(), Some((16, 32, 32)), false, false, false, false, Turn::None, true).unwrap();
        fb.height = 16;
        fb.rows = 16;
        fb.visible = page_len;
        let mut server = test_server(dir.path());
        server.fb = fb;
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x11, 0x22, 0x33, 0x00]);

        let pid = std::process::id();
        assert!(IpcHandler::run_action(&mut server, None, &format!("pocket_port begin {pid}"), None));
        let port_con = server.native_port.expect("native port registered").2;
        assert!(server.native_port_saved.is_none());

        // 1. Open pause menu -> CPU copy paints menu pixels onto page 1 after snapshotting original port pixels.
        assert!(IpcHandler::run_action(&mut server, Some(&Criteria::AppIdExact("pocket-ui".into())), "focus", None));
        assert_eq!(server.focus, Some((1, 10)));
        assert_eq!(server.native_port_saved.as_ref().map(|(o, _)| *o), Some(page_len));
        let after_menu1 = std::fs::read(&fb_path).unwrap();
        assert_eq!(&after_menu1[0..page_len], &page0_orig[..], "untouched swapchain page 0 must stay intact");
        assert_eq!(&after_menu1[page_len..page_len + 4], &[0x11, 0x22, 0x33, 0xff], "menu must be painted onto visible page 1");

        // 2. Navigate inside pause menu (Options / Quick Settings -> second CPU paint):
        //    fb0 updates with the new menu frame, while native_port_saved preserves the ORIGINAL port page!
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x44, 0x55, 0x66, 0x00]);
        server.paint();
        let after_menu2 = std::fs::read(&fb_path).unwrap();
        assert_eq!(&after_menu2[page_len..page_len + 4], &[0x44, 0x55, 0x66, 0xff]);
        assert_eq!(server.native_port_saved.as_ref().map(|(_, b)| b.as_slice()), Some(page1_orig.as_slice()));

        // 3. Continue -> focus returns to NATIVE_PORT -> original page 1 pixels are restored byte-for-byte!
        assert!(IpcHandler::run_action(&mut server, Some(&Criteria::ConId(port_con)), "focus", None));
        assert_eq!(server.focus, Some(NATIVE_PORT));
        assert!(server.native_port_saved.is_none(), "snapshot must be consumed on restore");
        let after_continue = std::fs::read(&fb_path).unwrap();
        assert_eq!(&after_continue[0..page_len], &page0_orig[..], "page 0 must remain untouched");
        assert_eq!(&after_continue[page_len..page_len * 2], &page1_orig[..], "page 1 must match original port pixels byte-for-byte");

        // 4. Second pause/continue on page 0 followed by Quit (end_native_port):
        //    end_native_port discards the snapshot so stale port pixels NEVER overwrite the shelf!
        server.fb.visible = 0;
        attach_ui_buffer(dir.path(), &mut server, 1, 10, [0x77, 0x88, 0x99, 0x00]);
        assert!(IpcHandler::run_action(&mut server, Some(&Criteria::AppIdExact("pocket-ui".into())), "focus", None));
        assert_eq!(server.native_port_saved.as_ref().map(|(o, _)| *o), Some(0));
        assert!(IpcHandler::run_action(&mut server, None, &format!("pocket_port end {pid}"), None));
        assert!(server.native_port.is_none());
        assert!(server.native_port_saved.is_none(), "end_native_port must discard saved port snapshot");
        let after_quit = std::fs::read(&fb_path).unwrap();
        assert_eq!(&after_quit[0..4], &[0x77, 0x88, 0x99, 0xff], "shelf pixels must remain on screen after port exit");

        // 5. Also verify snapshot_visible / restore_page on the positioned write_buffer backend.
        let pos_path = dir.path().join("fb0-pos");
        std::fs::write(&pos_path, &page0_orig).unwrap();
        let mut pos_fb = Fb::open(pos_path.to_str().unwrap(), Some((16, 16, 32)), false, false, false, true, Turn::None, true).unwrap();
        assert!(pos_fb.write_buffer.is_some());
        let (off, snap) = pos_fb.snapshot_visible().expect("write_buffer snapshot must succeed");
        assert_eq!((off, snap.as_slice()), (0, page0_orig.as_slice()));
        let menu_pixels = vec![0xaa; page_len];
        pos_fb.show(&menu_pixels, 16, 16, 16 * 4);
        assert_ne!(std::fs::read(&pos_path).unwrap(), page0_orig);
        assert!(pos_fb.restore_page(off, &snap));
        assert_eq!(std::fs::read(&pos_path).unwrap(), page0_orig, "positioned backend must restore exact page bytes");
        assert!(!pos_fb.restore_page(page_len, &snap), "out-of-bounds offset must be rejected");
    }
}
