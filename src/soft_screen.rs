//! pocket-core without a GPU: the core's picture, copied by the CPU into a wl_shm window (`pocket-fb` shows it on the
//! framebuffer). The Brick's first test and the fallback if its GL blob won't share the screen (docs/TRIMUI-BRICK.md).
//! No shaders or screen frames: square pixels, whole-number scale. On the Brick, and where `wanted` says so (no GPU driver). What the GL overlay
//! draws over a game (FPS, badge, messages, the volume/brightness bar) is blended into the copy by `soft_hud` when the
//! caller passes it (dArkOS, a Brick without the GPU path; with the bridge's GPU path the bridge draws it).
//!
//! The Soft colour look (temperature and the night light, `display.rs`) is folded into the copy: where the GL path
//! draws a multiply layer over the game (`overlay.rs`), this path passes each converted pixel through the look's
//! three 256-entry tables. A neutral look keeps the tables off, so an untinted game pays nothing for them.

use std::num::NonZeroU32;
use std::rc::Rc;

use winit::event_loop::ActiveEventLoop;
use winit::window::{Fullscreen, Window};

use crate::display::Look;
use crate::libretro::{Frame, PIXEL_RGB565, PIXEL_XRGB8888};

#[derive(Clone, Copy, Debug, PartialEq)]
enum CrtOverlay {
    Off,
    /// Before the game's first frame is shown while switch-on is enabled: keep the picture area dark (matching GL).
    Dark,
    At(std::time::Duration, crate::crt_on::Screen),
}

pub struct SoftScreen {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    size: (u32, u32),
    /// The picture goes out at the core's own size, for the bridge's shaders (`brick_picture`), not scaled here.
    #[cfg(feature = "brick")]
    native: bool,
    /// The look the tables below were made from (rebuilt only when it changes; a fade step is a change).
    look: Look,
    /// The look's tables while it tints (`Look::tables`); None for a neutral or compositor-applied look.
    tables: Option<[[u8; 256]; 3]>,
    /// FPS, messages and the level bar in the copy (`show`'s `over`).
    hud: crate::soft_hud::SoftHud,
    /// The old-TV switch-on over the next picture (`crt_on::plan_for`, `set_crt`).
    crt: CrtOverlay,
    /// Core display aspect ratio (0: the frame's own square pixels). Non-Brick CPU path only; Brick keeps integer placement.
    #[cfg(not(feature = "brick"))]
    aspect: f32,
    #[cfg(not(feature = "brick"))]
    scaling: crate::video::Placing,
    #[cfg(not(feature = "brick"))]
    core_rot: u32,
    #[cfg(not(feature = "brick"))]
    user_rot: u32,
}

/// Whether `POCKET_CORE_SOFTWARE` explicitly forced CPU rendering.
pub fn forced_by_env() -> bool {
    std::env::var_os("POCKET_CORE_SOFTWARE").is_some()
}

/// Whether this device has no GPU render node (`/dev/dri/renderD*`), currently the RG556 on a kernel without a GPU driver.
pub fn no_gpu_driver() -> bool {
    crate::device::current().model == Some(crate::device::Model::Rg556) && !has_render_node(std::path::Path::new("/dev/dri"))
}

/// Whether pocket-core draws with the CPU outside the Brick: `POCKET_CORE_SOFTWARE` asks for it, and the RG556 takes it
/// while its kernel has no GPU render node (`/dev/dri/renderD*`): Mesa there is softpipe only (3 fps for a full-screen
/// picture, measured 27.11.2026) and ROCKNIX lays Mali's libraries over it, so EGL does not even start.
pub fn wanted() -> bool {
    forced_by_env() || no_gpu_driver()
}

/// Whether `dri` (`/dev/dri`) has a GPU render character device (`renderD<digits>`).
pub fn has_render_node(dri: &std::path::Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::read_dir(dri).is_ok_and(|d| {
        d.flatten().any(|e| {
            let name = e.file_name();
            let Some(rest) = name.to_str().and_then(|s| s.strip_prefix("renderD")) else { return false };
            !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_digit())
                && std::fs::metadata(e.path()).is_ok_and(|m| m.file_type().is_char_device())
        })
    })
}

impl SoftScreen {
    pub fn new(el: &ActiveEventLoop) -> Result<SoftScreen, String> {
        let attrs = Window::default_attributes().with_title("pocket-core").with_fullscreen(Some(Fullscreen::Borderless(None)));
        let window = Rc::new(el.create_window(attrs).map_err(|e| format!("window: {e}"))?);
        let context = softbuffer::Context::new(window.clone()).map_err(|e| format!("context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone()).map_err(|e| format!("surface: {e}"))?;
        Ok(SoftScreen {
            window,
            surface,
            size: (0, 0),
            #[cfg(feature = "brick")]
            native: false,
            look: Look::default(),
            tables: None,
            hud: crate::soft_hud::SoftHud::new(),
            crt: CrtOverlay::Off,
            #[cfg(not(feature = "brick"))]
            aspect: 0.0,
            #[cfg(not(feature = "brick"))]
            scaling: crate::video::Scaling::Native.into(),
            #[cfg(not(feature = "brick"))]
            core_rot: 0,
            #[cfg(not(feature = "brick"))]
            user_rot: 0,
        })
    }

    /// Sets the picture geometry (display aspect ratio, scaling mode, core SET_ROTATION and user orientation turns).
    #[cfg(not(feature = "brick"))]
    pub fn set_geometry(&mut self, aspect: f32, scaling: crate::video::Placing, core_rot: u32, user_rot: u32) {
        self.aspect = aspect;
        self.scaling = scaling;
        self.core_rot = core_rot & 3;
        self.user_rot = user_rot & 3;
    }

    /// The old-TV switch-on at `since` the game's first picture for the next `show` (None: none). True while it lasts.
    pub fn set_crt(&mut self, at: Option<(std::time::Duration, crate::crt_on::Screen)>) -> bool {
        self.crt = match at.filter(|(since, screen)| *since < crate::lcd_on::switch_on_len(*screen)) {
            Some((since, screen)) => CrtOverlay::At(since, screen),
            None => CrtOverlay::Off,
        };
        matches!(self.crt, CrtOverlay::At(_, _))
    }

    /// Keeps the picture area dark before the first shown frame when switch-on is active.
    pub fn set_crt_dark(&mut self) {
        self.crt = CrtOverlay::Dark;
    }

    /// The game's window: whoever draws into it another way (`brick_dmabuf`) keeps it alive with this.
    #[cfg(feature = "brick")]
    pub fn window(&self) -> Rc<Window> {
        self.window.clone()
    }

    /// On: the next pictures go to the bridge at their own size (it draws them with shaders and frames). Off: scaled here.
    #[cfg(feature = "brick")]
    pub fn set_native(&mut self, on: bool) {
        self.native = on;
    }

    /// The colour look the copy goes through (the HUD's, which pocket-ui sends and the night light fades): the
    /// tables are rebuilt when it changes, and a look that does not tint in software turns them off.
    pub fn set_look(&mut self, look: &Look) {
        if *look == self.look && (self.tables.is_some() == tinted(look)) {
            return;
        }
        self.look = *look;
        self.tables = tinted(look).then(|| look.tables());
    }

    /// Draws the picture and hands it over, with `over` (`Hud::texts`) blended in when given.
    /// Returns `Some((w, h))` only when the buffer was actually acquired and presented; `None` on failure.
    /// At the core's own size (`set_native`) the bridge draws those itself.
    pub fn show(&mut self, frame: &Frame, over: Option<&[String; 4]>) -> Option<(u32, u32)> {
        #[cfg(feature = "brick")]
        if self.native {
            return self.show_native(frame);
        }
        let size = self.window.inner_size();
        let (w, h) = (NonZeroU32::new(size.width)?, NonZeroU32::new(size.height)?);
        if self.size != (size.width, size.height) {
            self.surface.resize(w, h).ok()?;
            self.size = (size.width, size.height);
        }
        let mut buffer = self.surface.buffer_mut().ok()?;
        #[cfg(not(feature = "brick"))]
        let rect = {
            let rect = placement_for((frame.width, frame.height), (size.width, size.height), self.aspect, self.scaling, self.core_rot, self.user_rot);
            let turns = (self.core_rot + self.user_rot) & 3;
            match &self.tables {
                Some(t) => blit_placed_tinted(frame, &mut buffer, size.width as usize, size.height as usize, rect, turns, t),
                None => blit_placed(frame, &mut buffer, size.width as usize, size.height as usize, rect, turns),
            }
            rect
        };
        #[cfg(feature = "brick")]
        let rect = {
            match &self.tables {
                Some(t) => blit_tinted(frame, &mut buffer, size.width as usize, size.height as usize, t),
                None => blit(frame, &mut buffer, size.width as usize, size.height as usize),
            }
            placement((frame.width, frame.height), (size.width, size.height))
        };
        let (x, y, pw, ph) = rect;
        match self.crt {
            CrtOverlay::Off => {}
            CrtOverlay::Dark => {
                let area = (x as f32, y as f32, pw as f32, ph as f32);
                fill_quads(&mut buffer, size.width as usize, size.height as usize, &[crate::crt_on::Quad::new(area, false, 1.0)]);
            }
            CrtOverlay::At(since, screen) => {
                let quads = crate::lcd_on::switch_on(screen, since, (x as f32, y as f32, pw as f32, ph as f32));
                fill_quads(&mut buffer, size.width as usize, size.height as usize, &quads);
            }
        }
        if let Some(texts) = over {
            self.hud.paint(texts, &mut buffer, size.width as usize, size.height as usize);
        }
        crate::fast_switch::presenting_frame();
        buffer.present().ok()?;
        Some(self.size)
    }
}

/// The old-TV switch-on's rectangles (`crt_on::plan_for`) over a picture in software, each blended in its colour: a
/// few fills of part of the screen, as the GL path's quads.
pub fn fill_quads(dst: &mut [u32], w: usize, h: usize, quads: &[crate::crt_on::Quad]) {
    for q in quads {
        let (x, y, qw, qh) = q.rect;
        let (x0, x1) = ((x.round().max(0.0) as usize).min(w), ((x + qw).round().max(0.0) as usize).min(w));
        let (y0, y1) = ((y.round().max(0.0) as usize).min(h), ((y + qh).round().max(0.0) as usize).min(h));
        let (rgb, a) = (q.rgb(), (q.alpha.clamp(0.0, 1.0) * 256.0) as u32);
        if x0 >= x1 || a == 0 {
            continue;
        }
        for row in dst.chunks_exact_mut(w).take(y1).skip(y0) {
            for p in &mut row[x0..x1] {
                *p = if a >= 256 { rgb } else { crate::gfx::mix(*p, rgb, a.min(255)) };
            }
        }
    }
}

/// Whether this look tints in software: the look says so (`soft`: no compositor does it) and it changes a colour.
pub fn tinted(look: &Look) -> bool {
    look.soft && (look.warmth != 0 || look.night != 0 || look.dim != 0)
}

/// `blit` through the look's tables (`Look::tables`); the black around the picture stays black (a multiply keeps 0).
pub fn blit_tinted(frame: &Frame, dst: &mut [u32], dw: usize, dh: usize, t: &[[u8; 256]; 3]) {
    blit_map(&Src::of(frame), dst, dw, dh, |p| tint(p, t));
}

/// One 0RGB pixel through the look's tables.
fn tint(p: u32, t: &[[u8; 256]; 3]) -> u32 {
    (t[0][(p >> 16 & 0xff) as usize] as u32) << 16 | (t[1][(p >> 8 & 0xff) as usize] as u32) << 8 | t[2][(p & 0xff) as usize] as u32
}

#[cfg(feature = "brick")]
impl SoftScreen {
    /// The picture as it is (XRGB8888, its own size) in a buffer of that size; returns `Some` of the window's size only
    /// when presented.
    fn show_native(&mut self, frame: &Frame) -> Option<(u32, u32)> {
        let window = self.window.inner_size();
        let (w, h) = (frame.width, frame.height);
        let (nw, nh) = (NonZeroU32::new(w)?, NonZeroU32::new(h)?);
        if self.size != (w, h) {
            self.surface.resize(nw, nh).ok()?;
            self.size = (w, h);
        }
        let mut buffer = self.surface.buffer_mut().ok()?;
        // Convert directly into the surface buffer in one pass without an intermediate scratch copy.
        copy_native(frame, &mut buffer, self.tables.as_ref());
        match self.crt {
            CrtOverlay::Off => {}
            CrtOverlay::Dark => {
                fill_quads(&mut buffer, w as usize, h as usize, &[crate::crt_on::Quad::new((0.0, 0.0, w as f32, h as f32), false, 1.0)]);
            }
            CrtOverlay::At(since, screen) => {
                let quads = crate::lcd_on::switch_on(screen, since, (0.0, 0.0, w as f32, h as f32));
                fill_quads(&mut buffer, w as usize, h as usize, &quads);
            }
        }
        crate::fast_switch::presenting_frame();
        buffer.present().ok()?;
        Some((window.width, window.height))
    }
}

/// Converts a libretro frame directly into `0RGB` `u32` surface pixels at its own dimensions in a single pass,
/// applying the optional Soft colour look tables inline. Rows past the end of `frame.data` are zeroed.
pub fn copy_native(frame: &Frame, dst: &mut [u32], tables: Option<&[[u8; 256]; 3]>) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let total = (w * h).min(dst.len());
    if w == 0 || h == 0 || total == 0 {
        return;
    }
    let rows = total / w;
    let expand = |v: u32, bits: u32| (v << (8 - bits)) | (v >> (2 * bits - 8));
    for y in 0..rows {
        let dst_row = &mut dst[y * w..(y + 1) * w];
        let Some(row) = frame.data.get(y * frame.pitch..) else {
            dst[y * w..rows * w].fill(0);
            return;
        };
        match (frame.format, tables) {
            (PIXEL_XRGB8888, None) => {
                if let Some(src) = row.get(..w * 4) {
                    for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(4)) {
                        *d = u32::from_le_bytes([s[0], s[1], s[2], 0]);
                    }
                } else {
                    dst_row.fill(0);
                }
            }
            (PIXEL_XRGB8888, Some(t)) => {
                if let Some(src) = row.get(..w * 4) {
                    for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(4)) {
                        *d = tint(u32::from_le_bytes([s[0], s[1], s[2], 0]), t);
                    }
                } else {
                    dst_row.fill(0);
                }
            }
            (PIXEL_RGB565, None) => {
                let Some(src) = row.get(..w * 2) else {
                    dst[y * w..rows * w].fill(0);
                    return;
                };
                for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(2)) {
                    let v = u32::from(u16::from_le_bytes([s[0], s[1]]));
                    *d = (expand(v >> 11, 5) << 16) | (expand((v >> 5) & 0x3f, 6) << 8) | expand(v & 0x1f, 5);
                }
            }
            (PIXEL_RGB565, Some(t)) => {
                let Some(src) = row.get(..w * 2) else {
                    dst[y * w..rows * w].fill(0);
                    return;
                };
                for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(2)) {
                    let v = u32::from(u16::from_le_bytes([s[0], s[1]]));
                    let p = (expand(v >> 11, 5) << 16) | (expand((v >> 5) & 0x3f, 6) << 8) | expand(v & 0x1f, 5);
                    *d = tint(p, t);
                }
            }
            (_, None) => {
                let Some(src) = row.get(..w * 2) else {
                    dst[y * w..rows * w].fill(0);
                    return;
                };
                for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(2)) {
                    let v = u32::from(u16::from_le_bytes([s[0], s[1]]));
                    *d = (expand((v >> 10) & 0x1f, 5) << 16) | (expand((v >> 5) & 0x1f, 5) << 8) | expand(v & 0x1f, 5);
                }
            }
            (_, Some(t)) => {
                let Some(src) = row.get(..w * 2) else {
                    dst[y * w..rows * w].fill(0);
                    return;
                };
                for (d, s) in dst_row.iter_mut().zip(src.chunks_exact(2)) {
                    let v = u32::from(u16::from_le_bytes([s[0], s[1]]));
                    let p = (expand((v >> 10) & 0x1f, 5) << 16) | (expand((v >> 5) & 0x1f, 5) << 8) | expand(v & 0x1f, 5);
                    *d = tint(p, t);
                }
            }
        }
    }
}

/// Where the picture goes: the largest whole-number scale, centred; a picture larger than the screen is fitted instead.
/// (x, y, width, height) on the screen.
pub fn placement(src: (u32, u32), dst: (u32, u32)) -> (u32, u32, u32, u32) {
    let (sw, sh) = (src.0.max(1), src.1.max(1));
    let scale = (dst.0 / sw).min(dst.1 / sh);
    let (w, h) = if scale >= 1 {
        (sw * scale, sh * scale)
    } else if u64::from(dst.0) * u64::from(sh) < u64::from(dst.1) * u64::from(sw) {
        (dst.0, (u64::from(dst.0) * u64::from(sh) / u64::from(sw)) as u32)
    } else {
        ((u64::from(dst.1) * u64::from(sw) / u64::from(sh)) as u32, dst.1)
    };
    ((dst.0 - w) / 2, (dst.1 - h) / 2, w, h)
}

fn pixel(format: u32, row: &[u8], x: usize) -> u32 {
    let c = |v: u32, bits: u32| (v << (8 - bits)) | (v >> (2 * bits - 8));
    match format {
        PIXEL_XRGB8888 => u32::from_le_bytes([row[x * 4], row[x * 4 + 1], row[x * 4 + 2], 0]),
        PIXEL_RGB565 => {
            let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
            (c(v >> 11, 5) << 16) | (c((v >> 5) & 0x3f, 6) << 8) | c(v & 0x1f, 5)
        }
        _ => {
            let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
            (c((v >> 10) & 0x1f, 5) << 16) | (c((v >> 5) & 0x1f, 5) << 8) | c(v & 0x1f, 5)
        }
    }
}

/// Where the picture goes with aspect ratio, scaling mode, core SET_ROTATION and user orientation (`video::turned_shape`
/// + `video::dest_rect`, or the Console frame's window, as `video::Placing` says, so the picture stands where it does with
/// the GPU). Shared by live CPU rendering, pause-menu shots, Zoom rects, and Picture previews.
pub fn placement_for(src: (u32, u32), dst: (u32, u32), aspect: f32, scaling: impl Into<crate::video::Placing>, core_rot: u32, user_rot: u32) -> (u32, u32, u32, u32) {
    let (dw, dh, aspect) = crate::video::turned_shape(src.0.max(1), src.1.max(1), aspect, core_rot, user_rot);
    let r = scaling.into().rect(dst.0.max(1), dst.1.max(1), dw, dh, aspect);
    (r.x, r.y, r.w, r.h)
}

/// The frame into `dst` (0RGB, `dw` by `dh`) inside `rect`, turned `turns` quarter turns counter-clockwise.
pub fn blit_placed(frame: &Frame, dst: &mut [u32], dw: usize, dh: usize, rect: (u32, u32, u32, u32), turns: u32) {
    blit_map_placed(&Src::of(frame), dst, dw, dh, rect, turns, |p| p);
}

/// `blit_placed` through the look's colour tables (`Look::tables`).
pub fn blit_placed_tinted(frame: &Frame, dst: &mut [u32], dw: usize, dh: usize, rect: (u32, u32, u32, u32), turns: u32, t: &[[u8; 256]; 3]) {
    blit_map_placed(&Src::of(frame), dst, dw, dh, rect, turns, |p| tint(p, t));
}

/// The frame into `dst` (0RGB, `dw` by `dh`), black around it. A row that repeats is copied, not converted again.
pub fn blit(frame: &Frame, dst: &mut [u32], dw: usize, dh: usize) {
    blit_map(&Src::of(frame), dst, dw, dh, |p| p);
}

/// `blit` from a borrowed picture: pocket-fb's CPU copy takes the client's wl_shm buffer as it is, without copying it into
/// a `Frame` first (a fresh copy of every picture, on every frame, on the Brick and dArkOS).
pub fn blit_borrowed(width: u32, height: u32, pitch: usize, format: u32, data: &[u8], dst: &mut [u32], dw: usize, dh: usize) {
    blit_map(&Src { width, height, pitch, format, data }, dst, dw, dh, |p| p);
}

/// The picture `blit_map` reads: a `Frame`'s fields, borrowed.
struct Src<'a> {
    width: u32,
    height: u32,
    pitch: usize,
    format: u32,
    data: &'a [u8],
}

impl<'a> Src<'a> {
    fn of(f: &'a Frame) -> Src<'a> {
        Src { width: f.width, height: f.height, pitch: f.pitch, format: f.format, data: &f.data }
    }
}

/// Black around the picture's place: the rows above and below, and left and right of it on its rows. The picture's own
/// pixels are written by `blit_map` anyway; clearing all of `dst` first wrote the whole screen twice on every frame.
fn clear_around(dst: &mut [u32], dw: usize, dh: usize, (px, py, pw, ph): (usize, usize, usize, usize)) {
    let (px, py) = (px.min(dw), py.min(dh));
    let (pw, ph) = (pw.min(dw - px), ph.min(dh - py));
    let (dst, beyond) = dst.split_at_mut(dw * dh);
    beyond.fill(0);
    dst[..py * dw].fill(0);
    dst[(py + ph) * dw..].fill(0);
    for row in dst[py * dw..(py + ph) * dw].chunks_exact_mut(dw) {
        row[..px].fill(0);
        row[px + pw..].fill(0);
    }
}

// Monomorphised for neutral/tinted copies: no look test in the pixel loop. Convert and tint a source pixel
// once before repeating it horizontally; repeated rows copy the finished colours. In particular a GBA
// picture at 4x needs 240*160 table lookups, rather than another pass over all 1024*768 display pixels.
fn blit_map(frame: &Src, dst: &mut [u32], dw: usize, dh: usize, map: impl Fn(u32) -> u32) {
    let rect = placement((frame.width, frame.height), (dw as u32, dh as u32));
    blit_map_placed(frame, dst, dw, dh, rect, 0, map);
}

fn blit_map_placed(frame: &Src, dst: &mut [u32], dw: usize, dh: usize, rect: (u32, u32, u32, u32), turns: u32, map: impl Fn(u32) -> u32) {
    let (px, py, pw, ph) = (rect.0 as usize, rect.1 as usize, rect.2 as usize, rect.3 as usize);
    let (fw, fh) = (frame.width as usize, frame.height as usize);
    if fw == 0 || fh == 0 || pw == 0 || ph == 0 || frame.pitch == 0 || dw == 0 || dh == 0 || dst.len() < dw * dh || px + pw > dw || py + ph > dh {
        dst.fill(0);
        return;
    }
    clear_around(dst, dw, dh, (px, py, pw, ph));
    let turns = turns & 3;
    if turns == 0 {
        let mut last = None;
        for y in 0..ph {
            let sy = y * fh / ph;
            let at = (py + y) * dw + px;
            match last {
                Some(prev) if prev == sy => {
                    let from = at - dw;
                    dst.copy_within(from..from + pw, at);
                }
                _ => {
                    let Some(row) = frame.data.get(sy * frame.pitch..) else {
                        // A picture cut short: its missing rows stay black, as the whole-screen clear before left them.
                        for row in dst[(py + y) * dw..(py + ph) * dw].chunks_exact_mut(dw) {
                            row[px..px + pw].fill(0);
                        }
                        return;
                    };
                    if pw >= fw && pw % fw == 0 {
                        let scale = pw / fw;
                        for x in 0..fw {
                            let p = map(pixel(frame.format, row, x));
                            dst[at + x * scale..at + (x + 1) * scale].fill(p);
                        }
                    } else {
                        // Fitted/downscaled pictures keep the original nearest-neighbour sampling and rounding.
                        for x in 0..pw {
                            dst[at + x] = map(pixel(frame.format, row, x * fw / pw));
                        }
                    }
                }
            }
            last = Some(sy);
        }
        return;
    }
    // Rotated picture (90/180/270 CCW, matching `video::frame_point`).
    let mut last_key = None;
    for y in 0..ph {
        let at = (py + y) * dw + px;
        let key = match turns {
            1 => fw - 1 - (y * fw / ph).min(fw - 1),
            2 => fh - 1 - (y * fh / ph).min(fh - 1),
            _ => (y * fw / ph).min(fw - 1),
        };
        if last_key == Some(key) {
            let from = at - dw;
            dst.copy_within(from..from + pw, at);
            continue;
        }
        if turns == 2 {
            if let Some(row) = frame.data.get(key * frame.pitch..) {
                for x in 0..pw {
                    let sx = fw - 1 - (x * fw / pw).min(fw - 1);
                    dst[at + x] = map(pixel(frame.format, row, sx));
                }
            } else {
                dst[at..at + pw].fill(0);
            }
        } else {
            let sx = key;
            for x in 0..pw {
                let sy = if turns == 1 { (x * fh / pw).min(fh - 1) } else { fh - 1 - (x * fh / pw).min(fh - 1) };
                dst[at + x] = match frame.data.get(sy * frame.pitch..) {
                    Some(row) => map(pixel(frame.format, row, sx)),
                    None => 0,
                };
            }
        }
        last_key = Some(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libretro::PIXEL_0RGB1555;

    #[test]
    #[cfg(feature = "brick")]
    fn copy_native_matches_brick_picture_to_xrgb_for_tight_padded_and_rgb565_frames() {
        let to_u32 = |bytes: &[u8]| -> Vec<u32> { bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], 0])).collect() };
        let data: Vec<u8> = (0..2 * 2 * 4 + 8).map(|i| i as u8).collect();
        for frame in [
            Frame { width: 2, height: 2, pitch: 8, format: PIXEL_XRGB8888, data: data.clone() },
            Frame { width: 2, height: 2, pitch: 12, format: PIXEL_XRGB8888, data: data.clone() },
            two_pixels(PIXEL_RGB565, 0xffff, 0xf800),
        ] {
            let mut copied = Vec::new();
            crate::brick_picture::to_xrgb(&frame, &mut copied);
            let mut got = vec![0xdead_beefu32; (frame.width * frame.height) as usize];
            copy_native(&frame, &mut got, None);
            assert_eq!(got, to_u32(&copied), "copy_native must match brick_picture::to_xrgb bit-for-bit");
        }
    }

    #[test]
    fn a_gba_picture_fills_the_brick_four_times_over() {
        assert_eq!(placement((240, 160), (1024, 768)), (32, 64, 960, 640));
    }

    #[test]
    fn game_boy_and_snes_take_the_largest_whole_scale() {
        assert_eq!(placement((160, 144), (1024, 768)), (112, 24, 800, 720));
        assert_eq!(placement((256, 224), (1024, 768)), (128, 48, 768, 672));
    }

    #[test]
    fn a_picture_larger_than_the_screen_is_fitted() {
        assert_eq!(placement((2048, 768), (1024, 768)), (0, 192, 1024, 384));
    }

    fn two_pixels(format: u32, a: u16, b: u16) -> Frame {
        let mut data = a.to_le_bytes().to_vec();
        data.extend_from_slice(&b.to_le_bytes());
        Frame { width: 2, height: 1, pitch: 4, format, data }
    }

    #[test]
    fn rgb565_reaches_full_white_and_keeps_pure_red() {
        let f = two_pixels(PIXEL_RGB565, 0xffff, 0xf800);
        let mut d = vec![0u32; 4 * 2];
        blit(&f, &mut d, 4, 2);
        // Twice the size: 4 by 2, whole screen.
        assert_eq!(d, vec![0x00ff_ffff, 0x00ff_ffff, 0x00ff_0000, 0x00ff_0000, 0x00ff_ffff, 0x00ff_ffff, 0x00ff_0000, 0x00ff_0000]);
    }

    #[test]
    fn the_older_16_bit_format_reads_right_too() {
        let f = two_pixels(PIXEL_0RGB1555, 0x7fff, 0x001f);
        let mut d = vec![0u32; 2];
        blit(&f, &mut d, 2, 1);
        assert_eq!(d, vec![0x00ff_ffff, 0x0000_00ff]);
    }

    #[test]
    fn the_night_light_tints_the_copy_and_a_neutral_look_does_not() {
        let neutral = Look { soft: true, ..Look::default() };
        assert!(!tinted(&neutral));
        assert!(!tinted(&Look { night: 3800, ..Look::default() }), "a compositor look is not ours to apply");
        let night = Look { soft: true, night: 3800, ..Look::default() };
        assert!(tinted(&night) && tinted(&Look { soft: true, warmth: 4, ..Look::default() }));
        assert!(tinted(&Look { soft: true, dim: 1, ..Look::default() }), "extra dim is drawn here too");
        let f = Frame { width: 1, height: 1, pitch: 4, format: PIXEL_XRGB8888, data: vec![255, 255, 255, 0] };
        let (mut plain, mut warm) = (vec![0u32; 3], vec![0u32; 3]);
        blit(&f, &mut plain, 3, 1);
        blit_tinted(&f, &mut warm, 3, 1, &night.tables());
        assert_eq!(plain[1], 0x00ff_ffff);
        let (r, g, b) = (warm[1] >> 16 & 0xff, warm[1] >> 8 & 0xff, warm[1] & 0xff);
        assert!(r == 255 && g < r && b < g, "white goes warm: {r} {g} {b}");
        assert_eq!((warm[0], warm[2]), (0, 0), "the black around stays black");
    }

    #[test]
    fn around_the_picture_stays_black() {
        let f = Frame { width: 1, height: 1, pitch: 4, format: PIXEL_XRGB8888, data: vec![1, 2, 3, 0] };
        let mut d = vec![7u32; 3];
        blit(&f, &mut d, 3, 1);
        assert_eq!(d, vec![0, 0x0003_0201, 0]);
        let mut wide = vec![7u32; 2 * 3];
        blit(&f, &mut wide, 2, 3);
        assert_eq!(wide, vec![0x0003_0201, 0x0003_0201, 0x0003_0201, 0x0003_0201, 0, 0]);
    }

    #[test]
    fn a_frame_shorter_than_it_says_does_not_panic_at_the_row_lookup() {
        let f = Frame { width: 0, height: 0, pitch: 0, format: PIXEL_XRGB8888, data: Vec::new() };
        let mut d = vec![7u32; 4];
        blit(&f, &mut d, 2, 2);
        assert_eq!(d, vec![0, 0, 0, 0]);
    }

    #[test]
    fn render_node_requires_a_numeric_char_device() {
        let dir = crate::testutil::TestDir::new("soft-render-node");
        assert!(!has_render_node(&dir));
        // A plain file or non-numeric name is not a DRM render character device.
        std::fs::write(dir.join("renderD128"), b"").unwrap();
        std::fs::write(dir.join("renderDfoo"), b"").unwrap();
        assert!(!has_render_node(&dir));
    }

    #[test]
    fn placement_for_respects_aspect_ratio_and_rotation() {
        use crate::video::Scaling;
        // SNES 256x224 at 4:3 on 1920x1080: 4x height = 896, width = round(896 * 4/3) = 1195 (not square 1024).
        let (x, y, w, h) = placement_for((256, 224), (1920, 1080), 4.0 / 3.0, Scaling::Native, 0, 0);
        assert_eq!((w, h), (1195, 896));
        assert_eq!((x, y), ((1920 - 1195) / 2, (1080 - 896) / 2));
        // Rotated 90 deg (vertical arcade 320x240 with core rotation 1, aspect 3/4): taller than wide.
        let (_, _, rw, rh) = placement_for((320, 240), (1920, 1080), 3.0 / 4.0, Scaling::Aspect, 1, 0);
        assert_eq!((rw, rh), (810, 1080));
    }

    #[test]
    fn blit_placed_matches_video_turn_pixels_for_every_quarter_turn() {
        let src_px: Vec<u32> = vec![0x0011_0001, 0x0022_0002, 0x0033_0003, 0x0044_0004, 0x0055_0005, 0x0066_0006];
        let data: Vec<u8> = src_px.iter().flat_map(|p| [(*p & 0xff) as u8, ((*p >> 8) & 0xff) as u8, ((*p >> 16) & 0xff) as u8, 0]).collect();
        let frame = Frame { width: 2, height: 3, pitch: 8, format: PIXEL_XRGB8888, data };
        for turns in 0..4 {
            let (tw, th, want) = crate::video::turn_pixels(2, 3, &src_px, turns);
            let mut got = vec![0u32; (tw * th) as usize];
            blit_placed(&frame, &mut got, tw as usize, th as usize, (0, 0, tw, th), turns);
            assert_eq!(got, want, "turns={turns}");
        }
    }

    #[test]
    fn copy_native_matches_two_step_conversion_for_every_format_and_padding() {
        let night = Look { soft: true, night: 3800, ..Look::default() }.tables();
        // Padded RGB565 (2x2 with 2 extra padding bytes per row).
        let mut rgb565 = Vec::new();
        for (a, b) in [(0xffffu16, 0xf800u16), (0x07e0u16, 0x001fu16)] {
            rgb565.extend_from_slice(&a.to_le_bytes());
            rgb565.extend_from_slice(&b.to_le_bytes());
            rgb565.extend_from_slice(&[0xaa, 0xbb]);
        }
        let f565 = Frame { width: 2, height: 2, pitch: 6, format: PIXEL_RGB565, data: rgb565 };
        let mut dst = vec![0xdead_beefu32; 4];
        copy_native(&f565, &mut dst, None);
        assert_eq!(dst, vec![0x00ff_ffff, 0x00ff_0000, 0x0000_ff00, 0x0000_00ff]);
        let mut tinted_dst = vec![0u32; 4];
        copy_native(&f565, &mut tinted_dst, Some(&night));
        assert_eq!(tinted_dst, dst.iter().map(|&p| tint(p, &night)).collect::<Vec<_>>());

        // 0RGB1555 with a truncated second row: missing row is cleared even on a reused dirty surface buffer.
        let mut rgb1555 = Vec::new();
        rgb1555.extend_from_slice(&0x7fffu16.to_le_bytes());
        rgb1555.extend_from_slice(&0x001fu16.to_le_bytes());
        let f1555 = Frame { width: 2, height: 2, pitch: 4, format: PIXEL_0RGB1555, data: rgb1555 };
        let mut dst2 = vec![0xdead_beefu32; 4];
        copy_native(&f1555, &mut dst2, None);
        assert_eq!(dst2, vec![0x00ff_ffff, 0x0000_00ff, 0, 0]);

        // Padded XRGB8888 clears top X byte.
        let f8888 = Frame { width: 1, height: 2, pitch: 8, format: PIXEL_XRGB8888, data: vec![0x11, 0x22, 0x33, 0xff, 0, 0, 0, 0, 0x44, 0x55, 0x66, 0xee, 0, 0, 0, 0] };
        let mut dst3 = vec![0u32; 2];
        copy_native(&f8888, &mut dst3, None);
        assert_eq!(dst3, vec![0x0033_2211, 0x0066_5544]);
    }
}
