//! The picture out to `/dev/fb0`: the Mini's framebuffer is 32-bit BGRA (ARGB8888 little-endian) with room for
//! several pages; the panel is mounted upside down, so a frame goes out turned 180 degrees (as Allium does it).
//! The frame is written into the page not on screen and then panned to (`FBIOPAN_DISPLAY`), so no half frame shows.
//! How a flip meets the panel's vertical blank is [`Vsync`]: on the Mini's SigmaStar framebuffer ("MStar FB0") the
//! pan itself waits for the next blank and the page changes there (measured on a Mini Flip: a pan returns at the
//! blank, 16.76 ms apart, whenever it is asked), so the pan alone is the flip ([`Vsync::Pan`]); a wait for the blank
//! before or after it only adds a second blank to every frame (every frame 33 ms: the insert scene at 24 frames a
//! second). Other panels: the pan, then the wait for the blank that takes it ([`Vsync::After`]).
//! Width, height, line length and pages are read from the device (the Mini Flip's 750 x 560 panel can show up as a
//! 752-wide mode): nothing is assumed. `Framebuffer::file` is the same path over a plain file, for the host tests.
//! The built-in player's frames go straight into the hidden page row by row ([`Framebuffer::present_rows`]): no
//! full-size canvas between the scaler and the page, and only the game's rectangle is written each frame.

use std::os::fd::AsRawFd;

const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;
const FBIOGET_FSCREENINFO: libc::c_ulong = 0x4602;
const FBIOPAN_DISPLAY: libc::c_ulong = 0x4606;
/// _IOW('F', 0x20, u32): wait for the next vertical blank.
const FBIO_WAITFORVSYNC: libc::c_ulong = 0x4004_4620;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct VarInfo {
    pub xres: u32,
    pub yres: u32,
    pub xres_virtual: u32,
    pub yres_virtual: u32,
    pub xoffset: u32,
    pub yoffset: u32,
    pub bits_per_pixel: u32,
    pub grayscale: u32,
    /// red, green, blue, transp: (offset, length, msb_right) each.
    pub bitfields: [u32; 12],
    pub nonstd: u32,
    pub activate: u32,
    pub height: u32,
    pub width: u32,
    pub accel_flags: u32,
    pub timing: [u32; 7],
    pub sync: u32,
    pub vmode: u32,
    pub rotate: u32,
    pub colorspace: u32,
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FixInfo {
    id: [u8; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    type_: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

pub struct Framebuffer {
    file: std::fs::File,
    map: *mut u8,
    len: usize,
    pub var: VarInfo,
    /// Bytes per line of the device (can be more than width x 4).
    pub stride: usize,
    pub pages: u32,
    page: u32,
    pub rotate180: bool,
    /// Where the picture's top left sits on the screen (screen pixels, after the turn).
    pub at: (u32, u32),
    /// Red and blue swapped on the way out (an RGBA framebuffer instead of the Mini's BGRA).
    pub swap_rb: bool,
    real: bool,
    /// The device's name (`fix.id`) and memory size, for the log.
    pub id: String,
    pub smem_len: usize,
    pan_failed: bool,
    /// A file framebuffer (the host's simulation) notes the page shown here, as the device's pan would.
    page_note: Option<std::path::PathBuf>,
    /// How each flip meets the vertical blank ([`Vsync`]; config POCKET_MINI_VSYNC, [`vsync_choice`]).
    pub vsync: Vsync,
    /// Wall time the last flip spent in the pan and the wait for the blank (the device's ioctls; zero on a file).
    pub flip_wait: std::time::Duration,
    /// Frames go into the page after the one on screen and are never panned to (`bench --video` on the device: the
    /// screen stays as it is).
    pub hidden: bool,
    /// The host's file framebuffer notes each flip's steps here (the tests read them).
    pub steps: Option<Vec<Step>>,
    /// One screen row, kept between frames.
    row: Vec<u32>,
    /// Per-page accumulated screen-space damage `(x0, y0, x1, y1)` so partial blits stay pixel-identical across 1..3 pages.
    damage: [PageDamage; 3],
    /// The `(at, w, h)` of the last presented picture; a change invalidates every page.
    last_frame: Option<((u32, u32), u32, u32)>,
    /// The rectangle of the last `present_rows`, `None` after any other present: another rectangle, or the first
    /// rows after a picture of something else (the pause menu's page has it outside the rectangle, in no page's
    /// damage), invalidates every page.
    rows_rect: Option<(usize, usize, usize, usize)>,
}

/// Accumulated dirty screen rectangles for one framebuffer page.
#[derive(Clone, Copy, Debug)]
struct PageDamage {
    rects: [(usize, usize, usize, usize); 6],
    len: usize,
    full: bool,
}

impl PageDamage {
    fn full() -> Self {
        Self { rects: [(0, 0, 0, 0); 6], len: 0, full: true }
    }

    fn clear(&mut self) {
        self.len = 0;
        self.full = false;
    }

    fn is_empty(&self) -> bool {
        !self.full && self.len == 0
    }

    fn mark_full(&mut self) {
        self.full = true;
        self.len = 0;
    }

    fn add(&mut self, mut r: (usize, usize, usize, usize)) {
        if self.full || r.0 >= r.2 || r.1 >= r.3 {
            return;
        }
        // Merge with any existing rectangle that overlaps or touches `r`.
        let mut i = 0;
        while i < self.len {
            let e = self.rects[i];
            if r.0 <= e.2 && e.0 <= r.2 && r.1 <= e.3 && e.1 <= r.3 {
                r = (r.0.min(e.0), r.1.min(e.1), r.2.max(e.2), r.3.max(e.3));
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                // Re-check against earlier rectangles after growing `r`.
                i = 0;
            } else {
                i += 1;
            }
        }
        if self.len < self.rects.len() {
            self.rects[self.len] = r;
            self.len += 1;
        } else {
            // Merge `r` with whichever stored rectangle yields the smallest bounding box increase.
            let mut best = 0;
            let mut best_cost = usize::MAX;
            for j in 0..self.len {
                let e = self.rects[j];
                let u = (r.0.min(e.0), r.1.min(e.1), r.2.max(e.2), r.3.max(e.3));
                let ua = (u.2 - u.0) * (u.3 - u.1);
                let ea = (e.2 - e.0) * (e.3 - e.1);
                let cost = ua.saturating_sub(ea);
                if cost < best_cost {
                    best_cost = cost;
                    best = j;
                }
            }
            let e = self.rects[best];
            self.rects[best] = (r.0.min(e.0), r.1.min(e.1), r.2.max(e.2), r.3.max(e.3));
        }
    }
}

/// What `open` takes from the config (config.rs); all `None`: what the device says.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    pub rotate180: bool,
    pub x: Option<u32>,
    pub y: Option<u32>,
    pub pages: Option<u32>,
    /// `Some(true)`: RGBA, `Some(false)`: BGRA, `None`: from the bitfields.
    pub rgba: Option<bool>,
}

impl Framebuffer {
    /// The device's framebuffer. A plain file instead (the host's whole-launcher
    /// simulation): a framebuffer of $POCKET_MINI_FB_SIZE (default 752x560x3) over it.
    pub fn open(path: &str, setup: Setup) -> std::io::Result<Self> {
        if std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
            let size = std::env::var("POCKET_MINI_FB_SIZE").unwrap_or_else(|_| "752x560x3".into());
            let n: Vec<u32> = size.split('x').filter_map(|v| v.parse().ok()).collect();
            let [w, h, pages] = n[..] else { return Err(std::io::Error::other(format!("POCKET_MINI_FB_SIZE={size}: want WxHxPAGES"))) };
            let mut fb = Self::file_with(std::path::Path::new(path), w, h, pages, setup)?;
            fb.id = "file".into();
            fb.page_note = Some(std::path::PathBuf::from(format!("{path}.page")));
            return Ok(fb);
        }
        let file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
        let fd = file.as_raw_fd();
        let mut var = VarInfo::default();
        // SAFETY: the ioctls fill structs of the kernel's layout, which these are.
        let mut fix: FixInfo = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(fd, FBIOGET_VSCREENINFO as _, &mut var) } < 0 || unsafe { libc::ioctl(fd, FBIOGET_FSCREENINFO as _, &mut fix) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if var.bits_per_pixel != 32 {
            return Err(std::io::Error::other(format!("{path}: {} bits per pixel, only 32 is written ({})", var.bits_per_pixel, describe(&var, &fix))));
        }
        let len = fix.smem_len as usize;
        let stride = fix.line_length as usize;
        let id = String::from_utf8_lossy(&fix.id).trim_end_matches('\0').to_string();
        let mut fb = Self::map(file, var, stride, len, setup, true)?;
        fb.id = id;
        Ok(fb)
    }

    /// A framebuffer over a plain file of `w` x `h` with `pages` pages: the host's stand-in for tests and the
    /// measurements (the same copy and turn as on the device, without a panel).
    pub fn file(path: &std::path::Path, w: u32, h: u32, pages: u32, rotate180: bool) -> std::io::Result<Self> {
        Self::file_with(path, w, h, pages, Setup { rotate180, ..Default::default() })
    }

    pub fn file_with(path: &std::path::Path, w: u32, h: u32, pages: u32, setup: Setup) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        let stride = w as usize * 4;
        let len = stride * (h * pages) as usize;
        file.set_len(len as u64)?;
        let mut var = VarInfo { xres: w, yres: h, xres_virtual: w, yres_virtual: h * pages, bits_per_pixel: 32, ..Default::default() };
        // BGRA as on the Mini: red at bit 16, green 8, blue 0, alpha 24.
        var.bitfields = [16, 8, 0, 8, 8, 0, 0, 8, 0, 24, 8, 0];
        Self::map(file, var, stride, len, setup, false)
    }

    fn map(file: std::fs::File, var: VarInfo, stride: usize, len: usize, setup: Setup, real: bool) -> std::io::Result<Self> {
        check_layout(var.xres, var.yres, stride, len).map_err(std::io::Error::other)?;
        // SAFETY: a shared mapping of the whole framebuffer (or file); unmapped in Drop.
        let map = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        if map == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        if (map as usize) % std::mem::align_of::<u32>() != 0 {
            // SAFETY: the mapping just made, `len` bytes; nothing refers to it yet.
            unsafe { libc::munmap(map, len) };
            return Err(std::io::Error::other("framebuffer mapping not aligned to 4 bytes"));
        }
        let yres = var.yres.max(1);
        // Pages: what the virtual size allows (panning past it fails) and what the memory holds, at most 3 (alliumd's
        // fbset makes 3); the config can ask for fewer.
        let by_virtual = (var.yres_virtual / yres).max(1);
        let by_memory = (len / (stride * yres as usize).max(1)).max(1) as u32;
        let mut pages = by_virtual.min(by_memory).clamp(1, 3);
        if let Some(p) = setup.pages {
            pages = p.clamp(1, pages);
        }
        // The red field at bit 0: RGBA; anything else is taken as the Mini's BGRA.
        let swap_rb = setup.rgba.unwrap_or(var.bitfields[0] == 0 && var.bitfields[6] == 16);
        let page = (var.yoffset / yres).min(pages - 1);
        Ok(Self {
            file,
            map: map.cast(),
            len,
            var,
            stride,
            pages,
            page,
            rotate180: setup.rotate180,
            at: (setup.x.unwrap_or(0), setup.y.unwrap_or(0)),
            swap_rb,
            real,
            id: String::new(),
            smem_len: len,
            pan_failed: false,
            page_note: None,
            row: Vec::new(),
            damage: [PageDamage::full(); 3],
            last_frame: None,
            rows_rect: None,
            hidden: false,
            vsync: Vsync::Off,
            flip_wait: std::time::Duration::ZERO,
            steps: None,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.var.xres, self.var.yres)
    }

    /// Byte offset of `page` in the mapping when the whole page (`yres * stride` bytes) lies in it and a screen row
    /// (`xres * 4` bytes) fits in the stride; `None` on any overflow or overreach. Every write into a page starts here.
    fn page_base(&self, page: u32) -> Option<usize> {
        page_base(page, self.var.xres, self.var.yres, self.stride, self.len)
    }

    /// The framebuffer's mode in one line, for the log.
    pub fn info(&self) -> String {
        let v = &self.var;
        format!(
            "fb {:?}: {}x{} (virtual {}x{}, offset {},{}), {} bpp, bitfields r{}/{} g{}/{} b{}/{} a{}/{}, line {} bytes, memory {} bytes, {} pages, page {}, rotate {}, picture at {},{}, {}",
            self.id,
            v.xres,
            v.yres,
            v.xres_virtual,
            v.yres_virtual,
            v.xoffset,
            v.yoffset,
            v.bits_per_pixel,
            v.bitfields[0],
            v.bitfields[1],
            v.bitfields[3],
            v.bitfields[4],
            v.bitfields[6],
            v.bitfields[7],
            v.bitfields[9],
            v.bitfields[10],
            self.stride,
            self.smem_len,
            self.pages,
            self.page,
            if self.rotate180 { 180 } else { 0 },
            self.at.0,
            self.at.1,
            if self.swap_rb { "RGBA" } else { "BGRA" },
        )
    }

    /// Marks every framebuffer page dirty so the next present writes the whole screen (after SIGCONT, OSD, or settle).
    pub fn invalidate(&mut self) {
        for d in &mut self.damage {
            d.mark_full();
        }
    }

    /// Writes the 0RGB canvas `px` (`w` x `h`) into the hidden page at the configured place, the rest of the screen
    /// black, then shows it.
    pub fn present(&mut self, px: &[u32], w: u32, h: u32) {
        let at = self.at;
        self.present_dirty_at(px, w, h, at, None);
    }

    /// `present` with the picture's top left at `at` (screen pixels).
    pub fn present_at(&mut self, px: &[u32], w: u32, h: u32, at: (u32, u32)) {
        self.present_dirty_at(px, w, h, at, None);
    }

    /// Presents `px` updating only the dirty canvas rectangles `dirty` (`Some(&[(x, y, w, h)])`, or `None` for the
    /// whole screen), while tracking per-page accumulated damage so every page stays pixel-identical to full `present`.
    pub fn present_dirty(&mut self, px: &[u32], w: u32, h: u32, dirty: Option<&[(i32, i32, i32, i32)]>) {
        let at = self.at;
        self.present_dirty_at(px, w, h, at, dirty);
    }

    /// `present_dirty` with the picture's top left at `at` (screen pixels).
    pub fn present_dirty_at(&mut self, px: &[u32], w: u32, h: u32, at: (u32, u32), dirty: Option<&[(i32, i32, i32, i32)]>) {
        self.rows_rect = None;
        let next = if self.pages > 1 { (self.page + 1) % self.pages } else { self.page };
        if self.hidden && next == self.page {
            return;
        }
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        let (x0, y0) = ((at.0 as usize).min(sw), (at.1 as usize).min(sh));
        let (cw, ch) = (w as usize, h as usize);
        // What of the picture fits on the screen from (x0, y0).
        let (vw, vh) = (cw.min(sw - x0), ch.min(sh - y0));
        let Some(base) = self.page_base(next) else { return };
        // SAFETY: the mapping is `len <= isize::MAX` bytes (`check_layout`); every row written lies within page `next`
        // (`page_base`), and the writes below are bounds-checked slice copies.
        let frame = unsafe { std::slice::from_raw_parts_mut(self.map, self.len) };
        let geom = (at, w, h);
        if self.last_frame != Some(geom) {
            self.last_frame = Some(geom);
            for d in &mut self.damage[..self.pages as usize] {
                d.mark_full();
            }
        }
        let pages = self.pages as usize;
        match dirty {
            None => {
                for d in &mut self.damage[..pages] {
                    d.mark_full();
                }
            }
            Some(rects) => {
                for &(dx, dy, dw, dh) in rects {
                    if dw <= 0 || dh <= 0 {
                        continue;
                    }
                    let rx0 = (dx.max(0) as usize).min(vw);
                    let ry0 = (dy.max(0) as usize).min(vh);
                    let rx1 = ((dx + dw).max(0) as usize).min(vw);
                    let ry1 = ((dy + dh).max(0) as usize).min(vh);
                    if rx0 < rx1 && ry0 < ry1 {
                        let sr = (x0 + rx0, y0 + ry0, x0 + rx1, y0 + ry1);
                        for d in &mut self.damage[..pages] {
                            d.add(sr);
                        }
                    }
                }
            }
        }
        let dmg = self.damage[next as usize];
        self.damage[next as usize].clear();
        if !dmg.is_empty() {
            let swap = self.swap_rb;
            let rotate180 = self.rotate180;
            let stride = self.stride;
            let mut row = std::mem::take(&mut self.row);
            row.resize(sw, 0xff00_0000);
            let mut blit_rect = |rx0: usize, ry0: usize, rx1: usize, ry1: usize| {
                let rw = rx1 - rx0;
                if rw == 0 || ry0 >= ry1 {
                    return;
                }
                for sy in ry0..ry1 {
                    let span = &mut row[..rw];
                    if sy < y0 || sy >= y0 + vh {
                        span.fill(0xff00_0000);
                    } else {
                        let px_s0 = rx0.max(x0);
                        let px_s1 = rx1.min(x0 + vw);
                        if px_s0 >= px_s1 {
                            span.fill(0xff00_0000);
                        } else {
                            let src = &px[(sy - y0) * cw + (px_s0 - x0)..(sy - y0) * cw + (px_s1 - x0)];
                            let left = px_s0 - rx0;
                            let mid = px_s1 - px_s0;
                            if rotate180 {
                                // Screen column `rx0 + i` maps to span index `rw - 1 - i`.
                                let right = rw - left - mid;
                                if right > 0 {
                                    span[..right].fill(0xff00_0000);
                                }
                                copy_row_pixels(&mut span[right..right + mid], src, true, swap);
                                if left > 0 {
                                    span[right + mid..rw].fill(0xff00_0000);
                                }
                            } else {
                                if left > 0 {
                                    span[..left].fill(0xff00_0000);
                                }
                                copy_row_pixels(&mut span[left..left + mid], src, false, swap);
                                if left + mid < rw {
                                    span[left + mid..rw].fill(0xff00_0000);
                                }
                            }
                        }
                    }
                    let fy = if rotate180 { sh - 1 - sy } else { sy };
                    let fx0 = if rotate180 { sw - rx1 } else { rx0 };
                    let Some(dst) = byte_offset(base, fy, stride, fx0).and_then(|o| frame.get_mut(o..o.checked_add(rw * 4)?)) else { return };
                    // SAFETY: `span` has `rw` u32s = `rw * 4` bytes.
                    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(span.as_ptr().cast(), rw * 4) };
                    dst.copy_from_slice(bytes);
                }
            };
            if dmg.full {
                blit_rect(0, 0, sw, sh);
            } else {
                for &(rx0, ry0, rx1, ry1) in &dmg.rects[..dmg.len] {
                    blit_rect(rx0, ry0, rx1, ry1);
                }
            }
            self.row = row;
        }
        if self.hidden {
            return;
        }
        self.page = next;
        self.pan(next);
    }

    /// A picture of `w` x `h` at [`Self::at`] that is black but for `rect` (`(x, y, w, h)` in the picture), whose
    /// rows `draw` hands to the [`Rows`] it gets (`Rows::put(dy, x, row)`: picture row `rect.y + dy` from column
    /// `rect.x + x`, opaque 0RGB): each row goes into the hidden page at once (turned, in the panel's order), then
    /// the flip. Only the rectangle is written each frame; whatever else of that page differs from black (after a
    /// `present` of something else, `invalidate`, or a new rectangle) is made black first, so every page stays what a
    /// full `present` of the same picture would leave. The built-in player's frames: no full-size canvas in between.
    pub fn present_rows(&mut self, w: u32, h: u32, rect: (usize, usize, usize, usize), draw: impl FnOnce(&mut Rows)) {
        let at = self.at;
        let next = if self.pages > 1 { (self.page + 1) % self.pages } else { self.page };
        if self.hidden && next == self.page {
            return;
        }
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        let (x0, y0) = ((at.0 as usize).min(sw), (at.1 as usize).min(sh));
        let (vw, vh) = ((w as usize).min(sw - x0), (h as usize).min(sh - y0));
        let Some(base) = self.page_base(next) else { return };
        let geom = (at, w, h);
        if self.last_frame != Some(geom) || self.rows_rect != Some(rect) {
            self.last_frame = Some(geom);
            self.rows_rect = Some(rect);
            for d in &mut self.damage[..self.pages as usize] {
                d.mark_full();
            }
        }
        // The rectangle on the screen, cut to what of the picture fits.
        let (rx0, ry0) = (rect.0.min(vw), rect.1.min(vh));
        let (rx1, ry1) = (rect.0.saturating_add(rect.2).min(vw), rect.1.saturating_add(rect.3).min(vh));
        let pic = (x0 + rx0, y0 + ry0, x0 + rx1, y0 + ry1);
        let dmg = self.damage[next as usize];
        self.damage[next as usize].clear();
        if dmg.full {
            self.fill_black_around(base, (0, 0, sw, sh), pic);
        } else {
            for &r in &dmg.rects[..dmg.len] {
                self.fill_black_around(base, r, pic);
            }
        }
        if pic.0 < pic.2 && pic.1 < pic.3 {
            let mut rows = Rows {
                map: self.map,
                len: self.len,
                base,
                stride: self.stride,
                sw,
                sh,
                pic,
                rotate180: self.rotate180,
                swap_rb: self.swap_rb,
            };
            draw(&mut rows);
            // The other pages hold an older picture there: a later dirty present must bring them up to this one.
            for (i, d) in self.damage[..self.pages as usize].iter_mut().enumerate() {
                if i != next as usize {
                    d.add(pic);
                }
            }
        }
        if self.hidden {
            return;
        }
        self.page = next;
        self.pan(next);
    }

    /// Black into the screen rectangle `r` (`x0, y0, x1, y1`) of the page at `base`, except where it overlaps `keep`
    /// (the picture's rectangle, written whole right after).
    fn fill_black_around(&mut self, base: usize, r: (usize, usize, usize, usize), keep: (usize, usize, usize, usize)) {
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        let (rx0, ry0, rx1, ry1) = (r.0.min(sw), r.1.min(sh), r.2.min(sw), r.3.min(sh));
        if rx0 >= rx1 || ry0 >= ry1 {
            return;
        }
        let row = [BLACK_PX; 1024];
        let fill = |x0: usize, x1: usize, y: usize| {
            if x0 >= x1 {
                return;
            }
            let fy = if self.rotate180 { sh - 1 - y } else { y };
            let (fx0, fx1) = if self.rotate180 { (sw - x1, sw - x0) } else { (x0, x1) };
            let mut x = fx0;
            while x < fx1 {
                let n = (fx1 - x).min(row.len());
                let Some(off) = byte_offset(base, fy, self.stride, x).filter(|o| o.checked_add(n * 4).is_some_and(|e| e <= self.len)) else { return };
                // SAFETY: `off..off + n * 4` lies within the mapping (checked just above, without overflow).
                unsafe { std::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), self.map.add(off), n * 4) };
                x += n;
            }
        };
        for y in ry0..ry1 {
            if y < keep.1 || y >= keep.3 || keep.0 >= keep.2 {
                fill(rx0, rx1, y);
            } else {
                fill(rx0, rx1.min(keep.0), y);
                fill(rx0.max(keep.2), rx1, y);
            }
        }
    }

    fn pan(&mut self, page: u32) {
        if let Some(n) = &self.page_note {
            let _ = std::fs::write(n, page.to_string());
        }
        if self.pages < 2 && self.steps.is_none() {
            return;
        }
        let t = std::time::Instant::now();
        for step in flip(self.vsync) {
            if let Some(v) = &mut self.steps {
                v.push(match step {
                    Step::Pan(_) => Step::Pan(page),
                    s => *s,
                });
            }
            if !(self.real && self.pages > 1) {
                continue;
            }
            match step {
                Step::Pan(_) => {
                    let mut var = self.var;
                    var.yoffset = page * self.var.yres;
                    // SAFETY: FBIOPAN_DISPLAY with the screen info read from this device.
                    if unsafe { libc::ioctl(self.file.as_raw_fd(), FBIOPAN_DISPLAY as _, &var) } < 0 && !self.pan_failed {
                        self.pan_failed = true;
                        crate::log(&format!("fb: FBIOPAN_DISPLAY to page {page} failed: {} (set POCKET_MINI_PAGES=1)", std::io::Error::last_os_error()));
                    }
                }
                Step::WaitVsync => {
                    let mut zero: u32 = 0;
                    // SAFETY: FBIO_WAITFORVSYNC takes a pointer to the screen number.
                    unsafe { libc::ioctl(self.file.as_raw_fd(), FBIO_WAITFORVSYNC as _, &mut zero) };
                }
            }
        }
        self.var.yoffset = page * self.var.yres;
        self.flip_wait = if self.real { t.elapsed() } else { std::time::Duration::ZERO };
    }

    /// Whether the panel tells its vertical blank (`FBIO_WAITFORVSYNC` answers): what auto vsync goes by.
    pub fn vsync_offered(&self) -> bool {
        if !self.real {
            return false;
        }
        let mut zero: u32 = 0;
        // SAFETY: as in `pan`.
        unsafe { libc::ioctl(self.file.as_raw_fd(), FBIO_WAITFORVSYNC as _, &mut zero) >= 0 }
    }

    /// Whether the panel tells its vertical blank (FBIO_WAITFORVSYNC), how long two waits for it take (about 16.7 ms
    /// apart at 60 Hz when it works), and whether a pan waits for the blank by itself (a pan to the page on screen
    /// right after a blank: the whole period on the Mini's "MStar FB0", next to nothing where the pan is immediate).
    /// For the log at start.
    pub fn vsync_probe(&self) -> String {
        if !self.real {
            return "vsync: not a device".into();
        }
        let mut zero: u32 = 0;
        let fd = self.file.as_raw_fd();
        // SAFETY: as in `pan`.
        let first = unsafe { libc::ioctl(fd, FBIO_WAITFORVSYNC as _, &mut zero) };
        if first < 0 {
            return format!("vsync: FBIO_WAITFORVSYNC not offered ({}); flips {}", std::io::Error::last_os_error(), self.vsync.describe());
        }
        let t = std::time::Instant::now();
        unsafe { libc::ioctl(fd, FBIO_WAITFORVSYNC as _, &mut zero) };
        let period = t.elapsed();
        let mut pan_ms = None;
        if self.pages > 1 {
            let mut var = self.var;
            var.yoffset = self.page * self.var.yres;
            let t = std::time::Instant::now();
            // SAFETY: as in `pan`; the page on screen stays on screen.
            if unsafe { libc::ioctl(fd, FBIOPAN_DISPLAY as _, &var) } >= 0 {
                pan_ms = Some(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let pan = match pan_ms {
            Some(ms) if ms > period.as_secs_f64() * 1000.0 / 2.0 => format!("a pan waits for the blank itself ({ms:.2} ms)"),
            Some(ms) => format!("a pan is at once ({ms:.2} ms)"),
            None => "no pan".into(),
        };
        format!("vsync: offered, one period {:.2} ms, {pan}; flips {}", period.as_secs_f64() * 1000.0, self.vsync.describe())
    }

    /// Before the screen goes to another program (a game, Allium's list): the page on screen copied into page 0 and
    /// shown from there, as Allium's own display leaves it.
    pub fn settle(&mut self) {
        if self.page == 0 {
            return;
        }
        if let (Some(from), Some(size)) = (self.page_base(self.page), (self.var.yres as usize).checked_mul(self.stride)) {
            // SAFETY: the mapping is `len <= isize::MAX` bytes; page `self.page` lies whole within it (`page_base`).
            let frame = unsafe { std::slice::from_raw_parts_mut(self.map, self.len) };
            frame.copy_within(from..from + size, 0);
        }
        self.page = 0;
        self.invalidate();
        self.pan(0);
    }

    /// Clears a single framebuffer page to opaque black (`0xff00_0000` in every pixel).
    fn clear_page_black(&mut self, page: u32) {
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        let Some(base) = self.page_base(page) else { return };
        let mut row = std::mem::take(&mut self.row);
        row.resize(sw, 0xff00_0000);
        row.fill(0xff00_0000);
        // SAFETY: `row` holds `sw` u32s (`sw * 4 <= stride`); the mapping is `len <= isize::MAX` bytes and every row
        // lies within page `page` (`page_base`: `base + sh * stride <= len`).
        let row_bytes: &[u8] = unsafe { std::slice::from_raw_parts(row.as_ptr().cast(), sw * 4) };
        let frame = unsafe { std::slice::from_raw_parts_mut(self.map, self.len) };
        for sy in 0..sh {
            let off = base + sy * self.stride;
            frame[off..off + sw * 4].copy_from_slice(row_bytes);
        }
        self.row = row;
    }

    /// Tear-free handover before launching a game or switching processes: clears every framebuffer page (`0..pages`)
    /// to opaque black without writing into the currently scanned-out page, then pans cleanly to page 0 (`yoffset = 0`)
    /// so no stale half-frame from another page can flash when RetroArch or the built-in player starts.
    pub fn clear_and_settle(&mut self) {
        let cur = self.page;
        for p in 0..self.pages {
            if p != cur {
                self.clear_page_black(p);
            }
        }
        if self.pages > 1 {
            let clean = if cur == 0 { 1 } else { 0 };
            self.page = clean;
            self.pan(clean);
            self.clear_page_black(cur);
            if clean != 0 {
                self.page = 0;
                self.pan(0);
            }
        } else {
            self.clear_page_black(0);
            self.page = 0;
            self.pan(0);
        }
        self.var.yoffset = 0;
        self.invalidate();
    }

    /// The page on screen as 0RGB rows, read back unturned: what the player sees (the measurements' proof pictures).
    pub fn shown_picture(&self) -> Vec<u32> {
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        (0..sh).flat_map(|y| (0..sw).map(move |x| (x, y))).map(|(x, y)| self.shown(x, y)).collect()
    }

    /// The pixel (x, y) of the page on screen as 0RGB, read back unturned.
    pub fn shown(&self, x: usize, y: usize) -> u32 {
        let (sw, sh) = (self.var.xres as usize, self.var.yres as usize);
        let (fx, fy) = if self.rotate180 { (sw - 1 - x, sh - 1 - y) } else { (x, y) };
        let at = self.page_base(self.page).filter(|_| fx < sw && fy < sh).and_then(|base| byte_offset(base, fy, self.stride, fx));
        let Some(at) = at else { return 0 };
        // SAFETY: `fx < sw`, `fy < sh` in a page that lies whole within the mapping (`page_base`), no overflow.
        let b = unsafe { std::slice::from_raw_parts(self.map.add(at), 4) };
        let v = u32::from_le_bytes([b[0], b[1], b[2], 0]);
        if self.swap_rb {
            (v & 0x00ff00) | (v >> 16 & 0xff) | (v & 0xff) << 16
        } else {
            v
        }
    }
}

const BLACK_PX: u32 = 0xff00_0000;

/// The driver's layout, checked once when the framebuffer is mapped, before any pointer arithmetic over it: the
/// mapping fits what a slice may span (`isize::MAX` bytes), a row is whole 32-bit pixels (stride a multiple of 4, so
/// every row of an aligned mapping is u32-aligned), a screen row fits its stride, and one page's bytes do not overflow.
pub fn check_layout(xres: u32, yres: u32, stride: usize, len: usize) -> Result<(), String> {
    if len > isize::MAX as usize {
        return Err(format!("framebuffer of {len} bytes is larger than a mapping can be addressed"));
    }
    if stride == 0 || stride % 4 != 0 {
        return Err(format!("framebuffer line of {stride} bytes is not whole 32-bit pixels"));
    }
    match (xres as usize).checked_mul(4) {
        Some(row) if row <= stride => {}
        _ => return Err(format!("framebuffer line of {stride} bytes is shorter than {xres} pixels")),
    }
    (yres as usize).checked_mul(stride).ok_or_else(|| format!("framebuffer page of {yres} lines of {stride} bytes overflows"))?;
    Ok(())
}

/// Byte offset of `page` (`yres * stride` bytes each) in a mapping of `len` bytes, when the whole page lies within it
/// and `xres` pixels fit in a line; `None` on any overflow or overreach.
pub fn page_base(page: u32, xres: u32, yres: u32, stride: usize, len: usize) -> Option<usize> {
    if (xres as usize).checked_mul(4)? > stride {
        return None;
    }
    let size = (yres as usize).checked_mul(stride)?;
    let base = (page as usize).checked_mul(size)?;
    (base.checked_add(size)? <= len).then_some(base)
}

/// `base + y * stride + x * 4` without overflow.
pub fn byte_offset(base: usize, y: usize, stride: usize, x: usize) -> Option<usize> {
    base.checked_add(y.checked_mul(stride)?)?.checked_add(x.checked_mul(4)?)
}

/// The hidden page's rows for [`Framebuffer::present_rows`]: `put` writes one picture row of the rectangle straight
/// into the page (turned and in the panel's pixel order), clipped to what of the picture is on the screen.
pub struct Rows {
    map: *mut u8,
    /// The mapping's length in bytes.
    len: usize,
    base: usize,
    stride: usize,
    sw: usize,
    sh: usize,
    /// The rectangle on the screen (`x0, y0, x1, y1`).
    pic: (usize, usize, usize, usize),
    rotate180: bool,
    swap_rb: bool,
}

// SAFETY: through `&Rows` the page is written only by `put_shared`, whose callers promise that no two threads write
// the same picture row at once; every other field is plain data that is only read.
unsafe impl Sync for Rows {}

impl Rows {
    /// Picture row `rect.y + dy`, its pixels from column `rect.x + x` on.
    #[inline]
    pub fn put(&mut self, dy: usize, x: usize, row: &[u32]) {
        // SAFETY: `&mut self` is the only reference, so no other thread writes into this page now.
        unsafe { self.put_shared(dy, x, row) }
    }

    /// [`Self::put`] through a shared reference: two threads can fill different rows of the same page at once (the
    /// built-in player's two-core looks, [`crate::core_video::BlitPlan::blit_rows_shared`]).
    ///
    /// # Safety
    /// No other thread writes picture row `dy` while this call runs.
    #[inline]
    pub unsafe fn put_shared(&self, dy: usize, x: usize, row: &[u32]) {
        let sy = self.pic.1 + dy;
        let sx = self.pic.0 + x;
        // Rows and columns past the screen (a picture larger than the panel) are left out.
        if sy >= self.pic.3 || sx >= self.pic.2 {
            return;
        }
        let n = row.len().min(self.pic.2 - sx);
        if n == 0 {
            return;
        }
        let fy = if self.rotate180 { self.sh - 1 - sy } else { sy };
        let fx0 = if self.rotate180 { self.sw - (sx + n) } else { sx };
        let Some(off) = byte_offset(self.base, fy, self.stride, fx0).filter(|o| n.checked_mul(4).and_then(|b| o.checked_add(b)).is_some_and(|e| e <= self.len)) else { return };
        if (self.map as usize).wrapping_add(off) % std::mem::align_of::<u32>() != 0 {
            return;
        }
        // SAFETY: `off..off + n * 4` lies within the mapping (checked above without overflow) and its start is
        // u32-aligned (checked; `check_layout` makes the stride a multiple of 4, `map` the mapping aligned). It is
        // inside screen row `fy`, which only this call writes now (the caller's promise).
        let dst = unsafe { std::slice::from_raw_parts_mut(self.map.add(off).cast::<u32>(), n) };
        copy_row_pixels(dst, &row[..n], self.rotate180, self.swap_rb);
    }
}

/// One step of a page flip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `FBIOPAN_DISPLAY` to the page (its number in the notes of the file framebuffer).
    Pan(u32),
    /// `FBIO_WAITFORVSYNC`.
    WaitVsync,
}

/// How a flip meets the panel's vertical blank (`POCKET_MINI_VSYNC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vsync {
    /// The pan alone, nothing waited for by us (`0`; on "MStar FB0" the pan still waits for the blank itself).
    Off,
    /// The pan alone, the driver's pan waiting for the blank and switching there (`pan`; auto on "MStar FB0").
    Pan,
    /// The pan, then the wait for the blank that takes it (`after`; auto where the pan is at once).
    After,
    /// The wait for the blank, then the pan at once (`before`).
    Before,
}

impl Vsync {
    /// The flip's steps, in order.
    pub fn steps(self) -> &'static [Step] {
        match self {
            Vsync::Off | Vsync::Pan => &[Step::Pan(0)],
            Vsync::After => &[Step::Pan(0), Step::WaitVsync],
            Vsync::Before => &[Step::WaitVsync, Step::Pan(0)],
        }
    }

    /// Whether the flips keep to the panel's blank (the scenes then need no timer of their own).
    pub fn paced(self) -> bool {
        self != Vsync::Off
    }

    pub fn word(self) -> &'static str {
        match self {
            Vsync::Off => "0",
            Vsync::Pan => "pan",
            Vsync::After => "after",
            Vsync::Before => "before",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Vsync::Off => "at once (POCKET_MINI_VSYNC=0)",
            Vsync::Pan => "on the pan alone, which waits for the blank (pan)",
            Vsync::After => "pan, then wait for the blank (after)",
            Vsync::Before => "wait for the blank, then pan (before)",
        }
    }
}

/// The steps of one flip.
pub fn flip(vsync: Vsync) -> &'static [Step] {
    vsync.steps()
}

/// The framebuffer whose pan waits for the vertical blank by itself (the Miyoo Mini family's SigmaStar SSD202D).
pub const PAN_WAITS: &str = "MStar FB0";

/// The flips from the config (`POCKET_MINI_VSYNC`: `Some(mode)`) or, unset, `auto` or `1`, from the framebuffer: the
/// pan alone on [`PAN_WAITS`], else the pan and the wait after it when the panel offers its blank (`offered`, asked
/// only then), else none. `on` (`1`) never gives `Off`.
pub fn vsync_choice(setting: Option<Vsync>, on: bool, id: &str, offered: impl FnOnce() -> bool) -> Vsync {
    if let Some(v) = setting {
        return v;
    }
    if id == PAN_WAITS {
        Vsync::Pan
    } else if on || offered() {
        Vsync::After
    } else {
        Vsync::Off
    }
}

fn describe(v: &VarInfo, f: &FixInfo) -> String {
    format!("{}x{} virtual {}x{} line {} memory {}", v.xres, v.yres, v.xres_virtual, v.yres_virtual, f.line_length, f.smem_len)
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
fn fb_has_arm_neon() -> bool {
    use std::sync::atomic::{AtomicU8, Ordering};
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => {
            extern "C" {
                fn getauxval(kind: usize) -> usize;
            }
            const AT_HWCAP: usize = 16;
            const HWCAP_NEON: usize = 1 << 12;
            // SAFETY: `getauxval` is a standard Linux/glibc auxiliary-vector query with no pointer arguments.
            let ok = (unsafe { getauxval(AT_HWCAP) } & HWCAP_NEON) != 0;
            STATE.store(if ok { 2 } else { 1 }, Ordering::Relaxed);
            ok
        }
    }
}

/// Converts one horizontal span of 0RGB pixels into framebuffer order (opaque alpha, optional 180-degree reversal
/// and optional R/B swap). Uses stable ARMv7 NEON inline assembly on NEON-capable ARMv7 Linux handhelds.
#[inline]
fn copy_row_pixels(dst: &mut [u32], src: &[u32], rotate180: bool, swap_rb: bool) {
    debug_assert_eq!(dst.len(), src.len());
    if !swap_rb {
        #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
        if fb_has_arm_neon() {
            // SAFETY: runtime HWCAP_NEON verified above; slices have identical length.
            unsafe { copy_row_bgra_arm_neon(dst, src, rotate180) };
            return;
        }
        if rotate180 {
            for (d, &s) in dst.iter_mut().zip(src.iter().rev()) {
                *d = s | 0xff00_0000;
            }
        } else {
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s | 0xff00_0000;
            }
        }
        return;
    }
    if rotate180 {
        for (d, &s) in dst.iter_mut().zip(src.iter().rev()) {
            *d = ((s & 0x00ff00) | ((s >> 16) & 0xff) | ((s & 0xff) << 16)) | 0xff00_0000;
        }
    } else {
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = ((s & 0x00ff00) | ((s >> 16) & 0xff) | ((s & 0xff) << 16)) | 0xff00_0000;
        }
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn copy_row_bgra_arm_neon(dst: &mut [u32], src: &[u32], rotate180: bool) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    let alpha: u32 = 0xff00_0000;
    if rotate180 {
        if chunks > 0 {
            let dptr = dst.as_mut_ptr();
            let sptr = src.as_ptr().add(n);
            let cnt = chunks;
            asm!(
                "vdup.32 q2, {alpha}",
                "2:",
                "sub {sptr}, {sptr}, #32",
                "vld1.32 {{q0, q1}}, [{sptr}]",
                "vrev64.32 q0, q0",
                "vrev64.32 q1, q1",
                "vorr q0, q0, q2",
                "vorr q1, q1, q2",
                "vswp d0, d3",
                "vswp d1, d2",
                "vst1.32 {{q0, q1}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                dptr = inout(reg) dptr => _,
                sptr = inout(reg) sptr => _,
                cnt = inout(reg) cnt => _,
                alpha = in(reg) alpha,
                out("q0") _, out("q1") _, out("q2") _,
                options(nostack),
            );
        }
        let mut i = done;
        while i < n {
            *dst.get_unchecked_mut(i) = *src.get_unchecked(n - 1 - i) | 0xff00_0000;
            i += 1;
        }
    } else {
        if chunks > 0 {
            let dptr = dst.as_mut_ptr();
            let sptr = src.as_ptr();
            let cnt = chunks;
            asm!(
                "vdup.32 q2, {alpha}",
                "2:",
                "vld1.32 {{q0, q1}}, [{sptr}]!",
                "vorr q0, q0, q2",
                "vorr q1, q1, q2",
                "vst1.32 {{q0, q1}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                dptr = inout(reg) dptr => _,
                sptr = inout(reg) sptr => _,
                cnt = inout(reg) cnt => _,
                alpha = in(reg) alpha,
                out("q0") _, out("q1") _, out("q2") _,
                options(nostack),
            );
        }
        let mut i = done;
        while i < n {
            *dst.get_unchecked_mut(i) = *src.get_unchecked(i) | 0xff00_0000;
            i += 1;
        }
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The driver's layout is checked before any pointer arithmetic: a line that is not whole 32-bit pixels, one
    /// shorter than the screen, a mapping past `isize::MAX` and a page size that overflows are refused when the
    /// framebuffer is mapped; page starts and row offsets past the mapping or past `usize` give `None`, never a
    /// wrapped offset; the Mini's own layout passes with all three pages.
    #[test]
    fn framebuffer_layout_and_offsets_are_checked_before_any_write() {
        let (w, h, stride) = (752u32, 560u32, 752usize * 4);
        let len = stride * h as usize * 3;
        assert!(check_layout(w, h, stride, len).is_ok());
        assert!(check_layout(w, h, stride + 2, len).unwrap_err().contains("whole 32-bit pixels"));
        assert!(check_layout(w, h, 0, len).is_err());
        assert!(check_layout(w, h, stride - 4, len).unwrap_err().contains("shorter"));
        assert!(check_layout(w, h, stride, isize::MAX as usize + 1).unwrap_err().contains("addressed"));
        assert!(check_layout(1, u32::MAX, (usize::MAX / 8) & !3, 64).unwrap_err().contains("overflows"));
        assert_eq!(page_base(2, w, h, stride, len), Some(2 * h as usize * stride));
        assert_eq!(page_base(3, w, h, stride, len), None, "a page past the mapping");
        assert_eq!(page_base(1, w, h, stride - 4, len), None, "a line shorter than the screen");
        assert_eq!(page_base(u32::MAX, 1, 1, usize::MAX / 2, usize::MAX), None, "page offset overflow");
        assert_eq!(byte_offset(usize::MAX - 8, 1, 16, 0), None);
        assert_eq!(byte_offset(0, usize::MAX / 2, 4, 0), None);
        assert_eq!(byte_offset(16, 2, 3008, 5), Some(16 + 2 * 3008 + 20));
        // A driver line of 3010 bytes never becomes a framebuffer (no unaligned u32 rows later).
        let path = std::env::temp_dir().join(format!("mini-fb-odd-{}", std::process::id()));
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        file.set_len(3010 * 560).unwrap();
        let var = VarInfo { xres: 752, yres: 560, xres_virtual: 752, yres_virtual: 560, bits_per_pixel: 32, ..Default::default() };
        assert!(Framebuffer::map(file, var, 3010, 3010 * 560, Setup::default(), false).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_frame_goes_out_turned_and_in_the_hidden_page() {
        let path = std::env::temp_dir().join(format!("mini-fb-{}", std::process::id()));
        let mut fb = Framebuffer::file(&path, 4, 3, 2, true).unwrap();
        let mut px = vec![0u32; 12];
        px[0] = 0x112233; // top left
        px[11] = 0x445566; // bottom right
        fb.present(&px, 4, 3);
        assert_eq!(fb.page, 1);
        assert_eq!(fb.shown(0, 0), 0x112233);
        assert_eq!(fb.shown(3, 2), 0x445566);
        // In the file, page 1: the top left pixel is the last one (turned), stored B, G, R, A.
        let bytes = std::fs::read(&path).unwrap();
        let last = 12 * 4 + 11 * 4;
        assert_eq!(&bytes[last..last + 4], &[0x33, 0x22, 0x11, 0xff]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_752_wide_mode_takes_the_750_picture_where_the_config_says_and_the_rest_is_black() {
        let path = std::env::temp_dir().join(format!("mini-fb752-{}", std::process::id()));
        // 6 wide screen, 4 wide picture: as 752 and 750.
        let mut fb = Framebuffer::file_with(&path, 6, 2, 3, Setup { rotate180: true, x: Some(1), ..Default::default() }).unwrap();
        let px = vec![0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
        fb.present(&px, 4, 2);
        assert_eq!((0..6).map(|x| fb.shown(x, 0)).collect::<Vec<_>>(), vec![0, 0x10, 0x20, 0x30, 0x40, 0]);
        assert_eq!(fb.shown(4, 1), 0x80);
        // Unturned, at the left edge (auto).
        let mut fb = Framebuffer::file_with(&path, 6, 2, 2, Setup { rotate180: false, ..Default::default() }).unwrap();
        fb.present(&px, 4, 2);
        assert_eq!((0..6).map(|x| fb.shown(x, 1)).collect::<Vec<_>>(), vec![0x50, 0x60, 0x70, 0x80, 0, 0]);
        std::fs::remove_file(&path).unwrap();
    }

    /// The four flips' steps: the pan alone (0, and `pan` where the driver's pan waits for the blank itself), the pan
    /// then the wait (`after`), the wait then the pan (`before`).
    #[test]
    fn each_vsync_mode_flips_with_its_own_steps() {
        assert_eq!(flip(Vsync::Off), &[Step::Pan(0)]);
        assert_eq!(flip(Vsync::Pan), &[Step::Pan(0)]);
        assert_eq!(flip(Vsync::After), &[Step::Pan(0), Step::WaitVsync]);
        assert_eq!(flip(Vsync::Before), &[Step::WaitVsync, Step::Pan(0)]);
        let path = std::env::temp_dir().join(format!("mini-fbv-{}", std::process::id()));
        for (mode, want) in [
            (Vsync::After, vec![Step::Pan(1), Step::WaitVsync, Step::Pan(2), Step::WaitVsync]),
            (Vsync::Before, vec![Step::WaitVsync, Step::Pan(1), Step::WaitVsync, Step::Pan(2)]),
            (Vsync::Pan, vec![Step::Pan(1), Step::Pan(2)]),
        ] {
            let mut fb = Framebuffer::file_with(&path, 2, 2, 3, Setup::default()).unwrap();
            fb.vsync = mode;
            fb.steps = Some(Vec::new());
            fb.present(&[1, 2, 3, 4], 2, 2);
            fb.present(&[5, 6, 7, 8], 2, 2);
            assert_eq!(fb.steps.take().unwrap(), want, "{mode:?}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// On the Mini's "MStar FB0" a pan waits for the vertical blank by itself (measured on a Mini Flip: every pan
    /// returned at the blank, 16.76 ms apart): auto flips there with the pan alone, so a frame costs one blank, not
    /// two. A wait before or after the pan made every flip two blanks long (the insert scene at 24 frames a second).
    #[test]
    fn auto_flips_on_the_pan_alone_on_the_minis_framebuffer_and_waits_after_the_pan_elsewhere() {
        let never = || -> bool { panic!("MStar FB0 needs no probe of the blank") };
        assert_eq!(vsync_choice(None, false, "MStar FB0", never), Vsync::Pan);
        assert_eq!(vsync_choice(None, true, "MStar FB0", never), Vsync::Pan);
        assert_ne!(flip(vsync_choice(None, false, "MStar FB0", || true)).len(), 2, "one blank per flip on MStar FB0");
        assert_eq!(vsync_choice(None, false, "other", || true), Vsync::After);
        assert_eq!(vsync_choice(None, false, "other", || false), Vsync::Off);
        assert_eq!(vsync_choice(None, true, "other", || false), Vsync::After);
        // The config wins: 0, before, after and pan.
        for v in [Vsync::Off, Vsync::Before, Vsync::After, Vsync::Pan] {
            assert_eq!(vsync_choice(Some(v), false, "MStar FB0", || true), v);
        }
        assert!(Vsync::Pan.paced() && Vsync::After.paced() && Vsync::Before.paced() && !Vsync::Off.paced());
    }

    /// Three pages in turn: each frame is written into the page after the shown one (never the one on screen), and is
    /// on screen when `present` returns.
    #[test]
    fn three_pages_take_turns_and_a_frame_never_goes_into_the_page_on_screen() {
        let path = std::env::temp_dir().join(format!("mini-fb3-{}", std::process::id()));
        let mut fb = Framebuffer::file_with(&path, 2, 1, 3, Setup::default()).unwrap();
        fb.vsync = Vsync::Pan;
        assert_eq!(fb.page, 0);
        let mut shown = Vec::new();
        for f in 1..=7u32 {
            let on_screen = fb.page;
            fb.present(&[f, f], 2, 1);
            assert_ne!(fb.page, on_screen, "frame {f} went into the page on screen");
            assert_eq!(fb.shown(0, 0), f, "frame {f} is on screen after present");
            // The page before stays as it was until it comes round again.
            shown.push(fb.page);
        }
        assert_eq!(shown, vec![1, 2, 0, 1, 2, 0, 1]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn pages_come_from_the_virtual_size_and_settle_brings_the_shown_one_to_page_0() {
        let path = std::env::temp_dir().join(format!("mini-fbp-{}", std::process::id()));
        let mut fb = Framebuffer::file_with(&path, 2, 2, 3, Setup { rotate180: false, pages: Some(5), ..Default::default() }).unwrap();
        assert_eq!(fb.pages, 3);
        fb.present(&[1, 2, 3, 4], 2, 2);
        fb.present(&[5, 6, 7, 8], 2, 2);
        assert_eq!(fb.page, 2);
        fb.settle();
        assert_eq!((fb.page, fb.shown(0, 0), fb.shown(1, 1)), (0, 5, 8));
        let one = Framebuffer::file_with(&path, 2, 2, 3, Setup { pages: Some(1), ..Default::default() }).unwrap();
        assert_eq!(one.pages, 1);
        // An RGBA device gets red and blue swapped and reads back the same.
        let mut rgba = Framebuffer::file_with(&path, 2, 1, 1, Setup { rgba: Some(true), ..Default::default() }).unwrap();
        rgba.present(&[0x112233, 0], 2, 1);
        assert_eq!(rgba.shown(0, 0), 0x112233);
        assert_eq!(&std::fs::read(&path).unwrap()[..4], &[0x11, 0x22, 0x33, 0xff]);
        std::fs::remove_file(&path).unwrap();
    }

    /// Multi-page dirty-rect blitting (`present_dirty`) must remain pixel-identical to full `present` across 1, 2 and
    /// 3 framebuffer pages, both orientations (`rotate180` on/off), both pixel orders (`BGRA`/`RGBA`), and both panel
    /// geometries (752x560 with 750x560 offset picture and 640x480), including after `invalidate()` and `settle()`.
    #[test]
    fn dirty_present_matches_full_present_across_all_page_counts_and_orientations() {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let configs = [
            (752u32, 560u32, 750u32, 560u32, Some(1u32), true, false),
            (752, 560, 750, 560, Some(0), false, false),
            (640, 480, 640, 480, None, true, true),
            (640, 480, 640, 480, None, false, true),
        ];
        let rects_seq: [&[(i32, i32, i32, i32)]; 6] = [
            &[(20, 50, 300, 180), (100, 260, 44, 190)],
            &[(20, 50, 300, 180), (144, 260, 44, 190), (0, 448, 640, 26)],
            &[(520, 8, 120, 36)],
            &[(28, 118, 42, 42), (70, 118, 42, 42)],
            &[(0, 46, 750, 428)],
            &[(0, 486, 750, 74), (20, 50, 200, 160)],
        ];
        for pages in [1u32, 2, 3] {
            for (ci, &(sw, sh, cw, ch, x, rotate180, rgba)) in configs.iter().enumerate() {
                let p_dirty = base.join(format!("mini-fbd-{pid}-{pages}-{ci}"));
                let p_full = base.join(format!("mini-fbf-{pid}-{pages}-{ci}"));
                let setup = Setup { rotate180, x, y: None, pages: Some(pages), rgba: Some(rgba) };
                let mut fb_dirty = Framebuffer::file_with(&p_dirty, sw, sh, pages, setup).unwrap();
                let mut fb_full = Framebuffer::file_with(&p_full, sw, sh, pages, setup).unwrap();
                let mut px: Vec<u32> = (0..(cw * ch) as usize).map(|i| (i as u32).wrapping_mul(2_654_435_761) >> 8).collect();
                // Frame 0: full present initializes page 0/1.
                fb_dirty.present_dirty(&px, cw, ch, None);
                fb_full.present(&px, cw, ch);
                for (step, &rects) in rects_seq.iter().enumerate() {
                    let colour = 0x123456u32.wrapping_mul((step + 3) as u32) & 0x00ff_ffff;
                    for &(rx, ry, rw, rh) in rects {
                        let x0 = rx.max(0) as u32;
                        let y0 = ry.max(0) as u32;
                        let x1 = ((rx + rw).max(0) as u32).min(cw);
                        let y1 = ((ry + rh).max(0) as u32).min(ch);
                        for y in y0..y1 {
                            for col in x0..x1 {
                                px[(y * cw + col) as usize] = colour ^ (col.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0x00ff_ffff;
                            }
                        }
                    }
                    fb_dirty.present_dirty(&px, cw, ch, Some(rects));
                    fb_full.present(&px, cw, ch);
                    assert_eq!(fb_dirty.page, fb_full.page);
                    // Spot-check every row (stride 7 on x for speed, plus edges) and exact equality inside all rects.
                    for y in 0..sh as usize {
                        for col in [0usize, 1, sw as usize - 2, sw as usize - 1] {
                            assert_eq!(fb_dirty.shown(col, y), fb_full.shown(col, y), "pages={pages} cfg={ci} step={step} edge ({col},{y})");
                        }
                    }
                    for y in (0..sh as usize).step_by(3) {
                        for col in (0..sw as usize).step_by(5) {
                            assert_eq!(fb_dirty.shown(col, y), fb_full.shown(col, y), "pages={pages} cfg={ci} step={step} grid ({col},{y})");
                        }
                    }
                    for &(rx, ry, rw, rh) in rects {
                        let x0 = (rx.max(0) as usize + x.unwrap_or(0) as usize).min(sw as usize);
                        let y0 = (ry.max(0) as usize).min(sh as usize);
                        let x1 = ((rx + rw).max(0) as usize + x.unwrap_or(0) as usize).min(sw as usize);
                        let y1 = ((ry + rh).max(0) as usize).min(sh as usize);
                        for y in y0..y1 {
                            for col in x0..x1 {
                                assert_eq!(fb_dirty.shown(col, y), fb_full.shown(col, y), "pages={pages} cfg={ci} step={step} dirty ({col},{y})");
                            }
                        }
                    }
                }
                // After settle + invalidate + dirty present, shown page still matches 100%.
                fb_dirty.settle();
                fb_full.settle();
                px[0] = 0xabcdef;
                fb_dirty.present_dirty(&px, cw, ch, Some(&[(0, 0, 1, 1)]));
                fb_full.present(&px, cw, ch);
                for y in (0..sh as usize).step_by(4) {
                    for col in (0..sw as usize).step_by(4) {
                        assert_eq!(fb_dirty.shown(col, y), fb_full.shown(col, y), "after settle pages={pages} cfg={ci} ({col},{y})");
                    }
                }
                std::fs::remove_file(&p_dirty).unwrap();
                std::fs::remove_file(&p_full).unwrap();
            }
        }
    }

    /// 3-page `rotate180` consistency and tear-free `clear_and_settle` before game launch:
    /// every dirty-rect present stays pixel-identical to full present across all 3 pages, and `clear_and_settle`
    /// wipes ALL 3 pages to opaque black and pans cleanly to page 0 (`yoffset = 0`) so no stale half-frame flashes.
    #[test]
    fn three_page_rotate180_dirty_presents_and_clear_and_settle_leave_all_pages_clean_black_at_page_0() {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let p_dirty = base.join(format!("mini-fb3rot-d-{pid}"));
        let p_full = base.join(format!("mini-fb3rot-f-{pid}"));
        let setup = Setup { rotate180: true, x: Some(1), y: None, pages: Some(3), rgba: Some(false) };
        let mut fb_dirty = Framebuffer::file_with(&p_dirty, 752, 560, 3, setup).unwrap();
        let mut fb_full = Framebuffer::file_with(&p_full, 752, 560, 3, setup).unwrap();
        fb_dirty.vsync = Vsync::After;
        fb_dirty.steps = Some(Vec::new());

        let mut px = vec![0x334455u32; 750 * 560];
        fb_dirty.present_dirty(&px, 750, 560, None);
        fb_full.present(&px, 750, 560);

        // Simulate 12 consecutive insert-like tile dirty updates across all 3 pages.
        for step in 0..12usize {
            let rx = ((step * 57) % 600) as i32;
            let ry = ((step * 43) % 420) as i32;
            let rw = 96i32;
            let rh = 96i32;
            let col = (0x204060u32.wrapping_add(step as u32 * 0x112233)) & 0x00ff_ffff;
            for y in ry..(ry + rh) {
                for x in rx..(rx + rw) {
                    px[y as usize * 750 + x as usize] = col;
                }
            }
            fb_dirty.present_dirty(&px, 750, 560, Some(&[(rx, ry, rw, rh)]));
            fb_full.present(&px, 750, 560);
            assert_eq!(fb_dirty.shown_picture(), fb_full.shown_picture(), "3-page rotate180 mismatch at step {step}");
        }

        // Now test `clear_and_settle` starting from every possible current page (0, 1, 2).
        for start_page in 0..3u32 {
            while fb_dirty.page != start_page {
                fb_dirty.present(&px, 750, 560);
            }
            fb_dirty.steps.as_mut().unwrap().clear();
            fb_dirty.clear_and_settle();
            assert_eq!(fb_dirty.page, 0, "must end on page 0 from start_page={start_page}");
            assert_eq!(fb_dirty.var.yoffset, 0, "yoffset must be 0 from start_page={start_page}");
            let steps = fb_dirty.steps.as_ref().unwrap();
            assert!(steps.contains(&Step::Pan(0)), "must pan to page 0 from start_page={start_page}: {steps:?}");
            // Verify EVERY pixel across ALL 3 pages in the backing framebuffer file is opaque black.
            let raw = std::fs::read(&p_dirty).unwrap();
            let page_bytes = 752 * 560 * 4;
            assert_eq!(raw.len(), page_bytes * 3);
            for (idx, chunk) in raw.chunks_exact(4).enumerate() {
                assert_eq!(chunk, &[0, 0, 0, 0xff], "stale non-black pixel at index {idx} (start_page={start_page})");
            }
        }
        std::fs::remove_file(&p_dirty).unwrap();
        std::fs::remove_file(&p_full).unwrap();
    }

    /// The player's frames straight into the page (`present_rows`: only the game's rectangle written, row by row)
    /// leave every page exactly as a full `present` of the same picture (black around the rectangle): over 1, 2 and 3
    /// pages, turned and not, BGRA and RGBA, a 752-wide mode with the 750 picture placed, and after the pause menu
    /// (a full `present` of something else), `invalidate` and a new rectangle (another look or fit).
    #[test]
    fn rows_straight_into_the_page_match_a_full_present_of_the_same_picture() {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for pages in [1u32, 2, 3] {
            for (ci, &(sw, sh, pw, ph, x, rotate180, rgba)) in [(752u32, 560u32, 750u32, 560u32, Some(1u32), true, false), (640, 480, 640, 480, None, false, true), (752, 560, 750, 560, Some(0), true, true)].iter().enumerate() {
                let setup = Setup { rotate180, x, y: None, pages: Some(pages), rgba: Some(rgba) };
                let p_rows = base.join(format!("mini-fbr-{pid}-{pages}-{ci}"));
                let p_full = base.join(format!("mini-fbrf-{pid}-{pages}-{ci}"));
                let mut fb_rows = Framebuffer::file_with(&p_rows, sw, sh, pages, setup).unwrap();
                let mut fb_full = Framebuffer::file_with(&p_full, sw, sh, pages, setup).unwrap();
                let (pw_, ph_) = (pw as usize, ph as usize);
                let menu: Vec<u32> = (0..pw_ * ph_).map(|i| (i as u32).wrapping_mul(0x9e37) & 0xffffff).collect();
                let rects = [(5usize, 30usize, 600usize, 400usize), (5, 30, 600, 400), (0, 0, pw_, ph_), (100, 60, 440, 360), (100, 60, 440, 360)];
                for (step, &rect) in rects.iter().enumerate() {
                    if step == 1 {
                        // The pause menu over everything, then back to the game in the same rectangle.
                        fb_rows.present(&menu, pw, ph);
                        fb_full.present(&menu, pw, ph);
                    }
                    if step == 4 {
                        fb_rows.invalidate();
                    }
                    for frame in 0..4u32 {
                        let colour = |dy: usize, x: usize| 0xff00_0000 | ((step as u32 * 40 + frame * 7) << 16) | ((dy as u32 & 0xff) << 8) | (x as u32 & 0xff);
                        let mut canvas = vec![0xff00_0000u32; pw_ * ph_];
                        for dy in 0..rect.3 {
                            for xx in 0..rect.2 {
                                canvas[(rect.1 + dy) * pw_ + rect.0 + xx] = colour(dy, xx);
                            }
                        }
                        fb_rows.present_rows(pw, ph, rect, |rows| {
                            let mut row = vec![0u32; rect.2];
                            for dy in 0..rect.3 {
                                for (xx, p) in row.iter_mut().enumerate() {
                                    *p = colour(dy, xx);
                                }
                                rows.put(dy, 0, &row);
                            }
                        });
                        fb_full.present(&canvas, pw, ph);
                        assert_eq!(fb_rows.page, fb_full.page);
                        assert_eq!(fb_rows.shown_picture(), fb_full.shown_picture(), "pages={pages} cfg={ci} step={step} frame={frame}");
                    }
                }
                // Every page in the file, not only the one shown.
                assert_eq!(std::fs::read(&p_rows).unwrap(), std::fs::read(&p_full).unwrap(), "all pages, pages={pages} cfg={ci}");
                std::fs::remove_file(&p_rows).unwrap();
                std::fs::remove_file(&p_full).unwrap();
            }
        }
    }
}
