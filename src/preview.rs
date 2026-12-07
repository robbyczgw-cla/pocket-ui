//! Live picture preview for the pause menu. pocket-ui sends `preview <w> <h> [<seq>]` to pocket-core;
//! pocket-core renders its last frame with the current (unsaved) Picture settings offscreen at the
//! screen's real size and writes two images to [`FILE`]:
//!
//! 1. an exact `w`×`h` crop from the centre of the screen at 1:1, so scanlines, the LCD grid and the
//!    CRT mask look exactly as in game;
//! 2. the whole screen, box-filtered down to height `h`, to show scaling and the frame.
//!
//! File layout (little endian): `b"PCPV0001"`, `seq: u32`, `count: u32`, then per image `w: u32`,
//! `h: u32` and `w*h` pixels as 0RGB `u32` (the canvas format of pocket-ui, so no conversion there).
//! pocket-core writes a temporary file and renames it, so a reader never sees half an image.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::gfx::Canvas;
use crate::image::Image;
use crate::text::{Face, Text};

pub const FILE: &str = "/tmp/pocket-core-preview.bin";
const MAGIC: &[u8; 8] = b"PCPV0001";
/// Enough for two 4K images; bound allocations when reading an invalid or stale file.
const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
const MAX_IMAGE_PIXELS: usize = 4096 * 4096;
/// Tighter caps on 1 GB boards (`device::small_memory`) so a single preview cannot spike RSS.
const SMALL_MEMORY_MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const SMALL_MEMORY_MAX_IMAGE_PIXELS: usize = 2048 * 2048;

fn max_file_bytes(small_memory: bool) -> usize {
    if small_memory { SMALL_MEMORY_MAX_FILE_BYTES } else { MAX_FILE_BYTES }
}

fn max_image_pixels(small_memory: bool) -> usize {
    if small_memory { SMALL_MEMORY_MAX_IMAGE_PIXELS } else { MAX_IMAGE_PIXELS }
}

/// One image of a preview, 0RGB pixels, rows top to bottom.
#[derive(Clone, PartialEq, Debug)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

pub fn encode(seq: u32, images: &[&Pixels]) -> Vec<u8> {
    let size = 16 + images.iter().map(|i| 8 + i.px.len() * 4).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&(images.len() as u32).to_le_bytes());
    for img in images {
        out.extend_from_slice(&img.w.to_le_bytes());
        out.extend_from_slice(&img.h.to_le_bytes());
        for p in &img.px {
            out.extend_from_slice(&p.to_le_bytes());
        }
    }
    out
}

/// Sequence number of an encoded preview, from its first 12 bytes.
pub fn peek_seq(data: &[u8]) -> Option<u32> {
    (data.len() >= 12 && &data[..8] == MAGIC).then(|| u32::from_le_bytes(data[8..12].try_into().unwrap()))
}

#[derive(Debug, PartialEq, Eq)]
enum DecodeError {
    Truncated,
    Invalid,
}

#[derive(Debug, PartialEq)]
enum ReadResult {
    Pending,
    Ready(Vec<Pixels>),
    Rejected,
}

pub fn decode(data: &[u8]) -> Option<(u32, Vec<Pixels>)> {
    let small = crate::device::small_memory();
    decode_with_limits(data, max_file_bytes(small), max_image_pixels(small)).ok()
}

fn decode_with_limits(data: &[u8], limit_bytes: usize, limit_pixels: usize) -> Result<(u32, Vec<Pixels>), DecodeError> {
    if data.len() > limit_bytes { return Err(DecodeError::Invalid); }
    if data.len() < 16 { return Err(DecodeError::Truncated); }
    let seq = peek_seq(data).ok_or(DecodeError::Invalid)?;
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let count = word(12).ok_or(DecodeError::Truncated)?;
    if count == 0 || count > 8 { return Err(DecodeError::Invalid); }
    let mut at = 16usize;
    let mut images = Vec::new();
    for _ in 0..count {
        let (w, h) = match (word(at), word(at + 4)) {
            (Some(w), Some(h)) => (w, h),
            _ => return Err(DecodeError::Truncated),
        };
        at += 8;
        let n = (w as usize).checked_mul(h as usize).ok_or(DecodeError::Invalid)?;
        if n == 0 || n > limit_pixels { return Err(DecodeError::Invalid); }
        let bytes = n.checked_mul(4).ok_or(DecodeError::Invalid)?;
        let end = at.checked_add(bytes).ok_or(DecodeError::Invalid)?;
        if end > limit_bytes { return Err(DecodeError::Invalid); }
        let body = data.get(at..end).ok_or(DecodeError::Truncated)?;
        images.push(Pixels { w, h, px: body.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect() });
        at = end;
    }
    Ok((seq, images))
}

/// Read the requested file through one open handle, bounded even if an external writer changes it.
/// A rename after the header cannot substitute another menu's body.
fn read_requested(file: &Path, seq: u32) -> ReadResult {
    let small = crate::device::small_memory();
    read_requested_with(file, seq, max_file_bytes(small), max_image_pixels(small))
}

fn read_requested_with(file: &Path, seq: u32, limit_bytes: usize, limit_pixels: usize) -> ReadResult {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(file) else { return ReadResult::Pending; };
    let mut head = [0u8; 12];
    if f.read_exact(&mut head).is_err() { return ReadResult::Pending; }
    if peek_seq(&head) != Some(seq) { return ReadResult::Pending; }
    // Reject oversized files before reading the body so an oversized shot never allocates or loops on every poll.
    if f.metadata().is_ok_and(|m| m.len() > limit_bytes as u64) {
        return ReadResult::Rejected;
    }
    let mut data = head.to_vec();
    if f.take((limit_bytes - head.len() + 1) as u64).read_to_end(&mut data).is_err() {
        return ReadResult::Pending;
    }
    match decode_with_limits(&data, limit_bytes, limit_pixels) {
        Ok((_, images)) => ReadResult::Ready(images),
        Err(DecodeError::Truncated) => ReadResult::Pending,
        Err(DecodeError::Invalid) => ReadResult::Rejected,
    }
}

/// Writes atomically (a new temporary file, then rename; `fsutil::replace_file`).
pub fn write(path: &Path, seq: u32, images: &[&Pixels]) -> std::io::Result<()> {
    crate::fsutil::replace_file(path, &encode(seq, images))
}

/// Builds both preview images from a full-screen RGBA readback (`rows` top to bottom). The crop is
/// clamped to the screen; the overview keeps the screen's shape at height `h`.
pub fn from_screen(rgba: &[u8], sw: u32, sh: u32, w: u32, h: u32) -> (Pixels, Pixels) {
    let at = |x: u32, y: u32| {
        let i = ((y * sw + x) * 4) as usize;
        (rgba[i] as u32) << 16 | (rgba[i + 1] as u32) << 8 | rgba[i + 2] as u32
    };
    let (cw, ch) = (w.clamp(1, sw), h.clamp(1, sh));
    let (x0, y0) = ((sw - cw) / 2, (sh - ch) / 2);
    let crop = Pixels { w: cw, h: ch, px: (0..ch).flat_map(|y| (0..cw).map(move |x| (x, y))).map(|(x, y)| at(x0 + x, y0 + y)).collect() };

    // Box filter: every overview pixel averages the screen pixels it covers.
    let th = h.clamp(1, sh);
    let tw = ((sw as u64 * th as u64 + sh as u64 / 2) / sh as u64).max(1) as u32;
    let mut px = Vec::with_capacity((tw * th) as usize);
    for ty in 0..th {
        let (ya, yb) = (ty * sh / th, ((ty + 1) * sh / th).max(ty * sh / th + 1).min(sh));
        for tx in 0..tw {
            let (xa, xb) = (tx * sw / tw, ((tx + 1) * sw / tw).max(tx * sw / tw + 1).min(sw));
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for y in ya..yb {
                let row = ((y * sw) * 4) as usize;
                for x in xa..xb {
                    let i = row + x as usize * 4;
                    r += rgba[i] as u32;
                    g += rgba[i + 1] as u32;
                    b += rgba[i + 2] as u32;
                }
            }
            let n = ((yb - ya) * (xb - xa)).max(1);
            px.push((r / n) << 16 | (g / n) << 8 | b / n);
        }
    }
    (crop, Pixels { w: tw, h: th, px })
}

/// The pause menu's background picture, `shot <seq>` (`App::write_shot` in pocket-core): the last frame as the screen
/// shows it, at the screen's full size, as the last image in the format above. Optional game bounds precede it. With it pocket-ui raises the menu at once
/// instead of first taking a screenshot of the game with grim and waiting for it (docs/ARCHITECTURE.md, the pause
/// menu); the picture comes in behind the menu a moment later.
pub const SHOT_FILE: &str = "/tmp/pocket-core-shot.bin";

/// pocket-core: the whole screen from an RGBA readback (rows top to bottom) as one image.
pub fn shot_from_screen(rgba: &[u8], w: u32, h: u32) -> Pixels {
    let px = rgba.chunks_exact(4).take((w * h) as usize).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
    Pixels { w, h, px }
}

/// The game's own rectangle (x, y, w, h) in the screen picture, without the black borders or a screen frame.
pub type GameRect = (u32, u32, u32, u32);

/// pocket-core: the rectangle before the shot's picture (older readers take the last image), one row of four numbers (Zoom crops to it,
/// `zoom`). Written in the same file, so it is always the shot's own.
pub fn game_rect_image(r: GameRect) -> Pixels {
    Pixels { w: 4, h: 1, px: vec![r.0, r.1, r.2, r.3] }
}

/// Scales a pause shot and its optional game bounds down by an integer factor when needed to fit the device's pixel cap
/// (e.g. a 1 GB board driving a 4K output), so the pause background never goes black.
pub fn fit_shot_for(shot: Pixels, game: Option<GameRect>, small_memory: bool) -> (Pixels, Option<GameRect>) {
    let limit = max_image_pixels(small_memory) as u64;
    if shot.w == 0 || shot.h == 0 || shot.w as u64 * shot.h as u64 <= limit {
        return (shot, game);
    }
    let mut step = 2u32;
    while (shot.w / step).max(1) as u64 * (shot.h / step).max(1) as u64 > limit {
        step += 1;
    }
    let (dw, dh) = ((shot.w / step).max(1), (shot.h / step).max(1));
    let mut px = Vec::with_capacity((dw * dh) as usize);
    for y in 0..dh {
        let sy = (y * step).min(shot.h - 1) as usize;
        let row = sy * shot.w as usize;
        for x in 0..dw {
            let sx = (x * step).min(shot.w - 1) as usize;
            px.push(shot.px[row + sx]);
        }
    }
    let scaled_game = game.map(|(gx, gy, gw, gh)| {
        let nx = (gx / step).min(dw.saturating_sub(1));
        let ny = (gy / step).min(dh.saturating_sub(1));
        let nw = (gw / step).max(1).min(dw - nx);
        let nh = (gh / step).max(1).min(dh - ny);
        (nx, ny, nw, nh)
    });
    (Pixels { w: dw, h: dh, px }, scaled_game)
}

/// Writes a pause shot (and optional game bounds) atomically, scaling down first if the device's memory cap requires it.
pub fn write_shot(path: &Path, seq: u32, shot: Pixels, game: Option<GameRect>) -> std::io::Result<()> {
    let (shot, game) = fit_shot_for(shot, game, crate::device::small_memory());
    let rect = game.map(game_rect_image);
    let images: Vec<&Pixels> = rect.iter().chain(std::iter::once(&shot)).collect();
    write(path, seq, &images)
}

/// What `wait_for_shot` brings: the picture, and where the game is in it when pocket-core said.
#[derive(Debug)]
pub struct Shot {
    pub pixels: Pixels,
    pub game: Option<GameRect>,
}

/// pocket-ui: a number for the next `shot` that no file left by an earlier menu (or an earlier pocket-ui) carries.
pub fn next_shot_seq() -> u32 {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let base = (crate::trace::now_us() / 1000) as u32 & 0x7fff_0000;
    base | (SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xffff)
}

/// pocket-ui, on a helper thread: waits up to `timeout` for shot `seq` in `file` (the header is polled every
/// 2 ms, as for the live preview) and reads it. None when it doesn't come.
pub fn wait_for_shot(file: &Path, seq: u32, timeout: Duration) -> Option<Shot> {
    let deadline = Instant::now() + timeout;
    loop {
        match read_requested(file, seq) {
            ReadResult::Ready(images) => {
                let mut images = images.into_iter();
                let first = images.next()?;
                // Picture last keeps old UI readers compatible; also accept the initial picture-first layout.
                let (pixels, rect) = match images.next() {
                    Some(second) if (first.w, first.h) == (4, 1) => (second, Some(first)),
                    second => (first, second),
                };
                let game = rect.filter(|r| (r.w, r.h) == (4, 1))
                    .map(|r| (r.px[0], r.px[1], r.px[2], r.px[3]))
                    .filter(|&(x, y, w, h)| x < pixels.w && y < pixels.h && w > 0 && h > 0 && w <= pixels.w - x && h <= pixels.h - y);
                return Some(Shot { pixels, game });
            }
            ReadResult::Rejected => return None,
            ReadResult::Pending => {}
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// pocket-ui's side: the preview shown next to the Picture settings, and the request in flight.
#[derive(Default)]
pub struct Live {
    /// Number of the newest request; older answers are dropped.
    pub seq: u32,
    sent: Option<Instant>,
    /// (whole screen, actual size) of the newest answer.
    images: Option<(Image, Image)>,
    failed: bool,
    /// The newest answer arrived but hasn't been on screen yet: (seq, sent, arrived).
    unshown: Option<(u32, Instant, Instant)>,
    /// The size the newest request asked for (`Layout::asked`).
    asked: Option<(u32, u32)>,
}

/// A rectangle (x, y, w, h) in design pixels.
pub type Rect = (i32, i32, i32, i32);

/// Where the preview goes (design 05.12.2026, chosen after photos of 04.12.: a 1:1 strip under six rows
/// looked cut off, a tiny whole screen beside a wide crop looked like a collage): the whole screen as the game shows it, as
/// large as the room allows and in the screen's shape, with a square loupe on its lower right corner that shows the
/// pixels at their actual size, framed and labelled "1:1", and a marker on the whole picture where those pixels come from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    /// The whole screen.
    pub whole: Rect,
    /// The loupe, over the whole picture's lower right corner and half beside it.
    pub detail: Rect,
    /// Where on the whole picture the loupe's pixels come from: its centre, at the whole picture's scale.
    pub marker: Rect,
    /// Design pixels per pixel of the screen the game is shown on (`with_step`): 2 where a 640x480 panel shows the
    /// 1280x960 design, painted natively or reduced afterwards, 4 on a 320x240 one; 1 elsewhere.
    pub step: i32,
}

impl Layout {
    /// The layout for a screen that `step` design pixels make one pixel of (`step_for`, `scaled_layout::step`).
    pub fn with_step(self, step: i32) -> Self {
        Layout { step: if MAX_STEP % step.clamp(1, MAX_STEP) == 0 { step.clamp(1, MAX_STEP) } else { 1 }, ..self }
    }

    /// What to ask the renderer for (`preview <w> <h>`, `from_screen`): a crop as wide as the loupe and as tall as the
    /// whole picture, so the overview comes back at the whole picture's height; both in the screen's own pixels, so the
    /// loupe shows each pixel of the game as one of the screen's (1:1), on a 640x480 panel too.
    pub fn asked(&self) -> (u32, u32) {
        let n = self.step.max(1);
        (((self.detail.2 + n - 1) / n).max(1) as u32, ((self.whole.3 + n - 1) / n).max(1) as u32)
    }
}

/// The most design pixels per screen pixel the layout keeps whole: its edges stand on multiples of it (`layout`).
pub const MAX_STEP: i32 = 4;

/// Design pixels per screen pixel for a design canvas `logical` shown on a screen of `screen` pixels: the whole ratio
/// where it is one the layout's edges stand on (2 for 1280x960 on 640x480, 4 on 320x240), else 1 (a fractional ratio, or
/// 3, can't keep pixels 1:1 anyway).
pub fn step_for(logical: (i32, i32), screen: (u32, u32)) -> i32 {
    let (sw, sh) = (screen.0.max(1) as i32, screen.1.max(1) as i32);
    let whole = logical.0 % sw == 0 && logical.1 % sh == 0 && logical.0 / sw == logical.1 / sh;
    match logical.0 / sw {
        n @ (2 | 4) if whole && MAX_STEP % n == 0 => n,
        _ => 1,
    }
}

/// The "1:1" label's and "No picture"'s type.
const CAPTION: u32 = 30;
const INSET: i32 = 8;

/// Rows the Picture page's list shows at once, on every console: the list scrolls past them, so the preview has the
/// same size and place whether a console has four rows (the GBA) or six and more (the Dreamcast with Resolution and
/// Widescreen, Look Custom's Sharpness and Effect).
pub const PAGE_ROWS: usize = 4;

/// The whole picture's least share of the screen's height under `PAGE_ROWS` rows: a third. With less (larger text, a
/// short screen) the list shows one row fewer, and on a short wide screen with Large text (the Smart Pro's 1280x720) two:
/// the selected one and the next, the list scrolling with its bar.
pub const MIN_SHARE: (i32, i32) = (1, 3);

/// The fewest rows the Picture page's list shows.
pub const LEAST_ROWS: usize = 2;

/// The most lines the selected value's explanation takes on the Picture page (`option_table::picture_help`).
pub const HELP_LINES: usize = 4;

/// The loupe's side as a share of the whole picture's height.
const LOUPE_SHARE: (i32, i32) = (2, 5);

/// The pause menu's Picture page on a `screen` of (w, h): how many rows the list shows, from `list_top` in rows of
/// `type_scale::row(66, 36)` (`PAGE_ROWS`, fewer where the preview would get less than `MIN_SHARE`), and where the
/// preview goes, between the rows and the explanation at the bottom (`help_lines` lines of `desc_font` px, the room the
/// longest value's line takes, `pause_page::picture_page`). Neither depends on the console: the preview is the same on
/// every one.
pub fn picture_page(screen: (i32, i32), pad: i32, list_top: i32, help_lines: usize, desc_font: u32) -> (usize, Layout) {
    picture_page_over(screen, pad, pad, list_top, help_lines, desc_font)
}

/// `picture_page` with the explanation's lines standing `foot` px higher than `pad` from the bottom edge would put
/// them: over the hint pill (`kit::footer`).
pub fn picture_page_over(screen: (i32, i32), pad: i32, foot: i32, list_top: i32, help_lines: usize, desc_font: u32) -> (usize, Layout) {
    let (w, h) = screen;
    let footer_top = h - foot - help_lines as i32 * crate::type_scale::line(desc_font, 10) + desc_font as i32 / 4;
    let bottom = footer_top - 20;
    let row = crate::type_scale::row(66, 36);
    let top_for = |n: usize| list_top + n as i32 * row + 18;
    let rows = (LEAST_ROWS..=PAGE_ROWS).rev().find(|&n| image_height(top_for(n), bottom) >= h * MIN_SHARE.0 / MIN_SHARE.1).unwrap_or(LEAST_ROWS);
    (rows, layout(w, pad, top_for(rows), bottom, (w as u32, h as u32)))
}

/// Height of the band from `top` to `bottom` the whole picture can take (`layout`); none where there is no room.
pub fn image_height(top: i32, bottom: i32) -> i32 {
    (bottom - top - 2 * INSET).max(0)
}

/// The loupe's side for a whole picture `ih` high: a multiple of `2 * MAX_STEP` (its half beside the picture stays on
/// whole screen pixels), never taller than the picture.
fn loupe_side(ih: i32) -> i32 {
    (ih * LOUPE_SHARE.0 / LOUPE_SHARE.1).max(48.min(ih)) / (2 * MAX_STEP) * (2 * MAX_STEP)
}

/// The whole picture in the band from `top` to `bottom` (between the settings and their explanation), in the shape of
/// `screen` (the canvas, w x h), as high as the band and the canvas' width less `pad` at each side allow, with the loupe
/// half beside it; the two centred together. Every edge of the picture and the loupe stands on a multiple of `MAX_STEP`
/// design pixels, so on a panel that shows two or four design pixels as one (640x480, 320x240) no pixel of the game is
/// split between two of the screen's. A band too small for a picture (a window a few rows high) gets none.
pub fn layout(canvas_w: i32, pad: i32, top: i32, bottom: i32, screen: (u32, u32)) -> Layout {
    let (sw, sh) = (screen.0.max(1) as i64, screen.1.max(1) as i64);
    let wide = |ih: i32| (ih as i64 * sw / sh) as i32;
    // Less a little, so rounding the left edge up to a whole screen pixel never crosses the right margin.
    let room = canvas_w - 2 * pad - 2 * INSET - 2 * MAX_STEP;
    let mut ih = image_height(top, bottom);
    // A wide screen's picture is as wide as the page first: the height follows from the width.
    if wide(ih) + loupe_side(ih) / 2 > room {
        ih = ((room as i64 * sh * LOUPE_SHARE.1 as i64) / (sw * LOUPE_SHARE.1 as i64 + sh * LOUPE_SHARE.0 as i64 / 2)) as i32;
        while ih > 0 && wide(ih) + loupe_side(ih) / 2 > room {
            ih -= 1;
        }
    }
    // Whole screen pixels at every step: down for sizes, up for the top so the picture stays in its band.
    let down = |v: i32| v.max(0) / MAX_STEP * MAX_STEP;
    let y = (top + INSET + MAX_STEP - 1) / MAX_STEP * MAX_STEP;
    let ih = down(ih.min(bottom - INSET - y));
    let ww = down(wide(ih));
    let s = loupe_side(ih);
    let x = (((canvas_w - ww - s / 2) / 2).max(0) + MAX_STEP - 1) / MAX_STEP * MAX_STEP;
    // The loupe's crop is `s` x `s` of the screen, shown at the whole picture's scale.
    let (mw, mh) = ((s as i64 * ww as i64 / sw) as i32, (s as i64 * ih as i64 / sh) as i32);
    Layout { whole: (x, y, ww, ih), detail: (x + ww - s / 2, y + ih - s, s, s), marker: (x + (ww - mw) / 2, y + (ih - mh) / 2, mw, mh), step: 1 }
}

impl Live {
    /// Asks pocket-core for a fresh preview of the size `asked` (`Layout::asked`). `deliver` is called from a
    /// helper thread with the answer (None after a timeout).
    pub fn request(&mut self, send: impl FnOnce(&str) -> bool, (w, h): (u32, u32), deliver: impl FnOnce(u32, Option<Vec<Pixels>>) + Send + 'static) {
        if self.seq == 0 {
            // A file from an earlier menu could carry the same number.
            let _ = std::fs::remove_file(FILE);
        }
        self.seq += 1;
        let seq = self.seq;
        self.asked = Some((w, h));
        if !send(&format!("preview {w} {h} {seq}")) {
            self.failed = true;
            return;
        }
        self.sent = Some(Instant::now());
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match read_requested(Path::new(FILE), seq) {
                    ReadResult::Ready(images) => return deliver(seq, Some(images)),
                    ReadResult::Rejected => return deliver(seq, None),
                    ReadResult::Pending => {}
                }
                if Instant::now() > deadline {
                    return deliver(seq, None);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
    }

    /// An answer from the helper thread; true if it is the newest one and changes the screen.
    pub fn receive(&mut self, seq: u32, images: Option<Vec<Pixels>>) -> bool {
        if seq != self.seq {
            return false;
        }
        let to_image = |p: Pixels| Image { w: p.w, h: p.h, px: p.px };
        match images.map(|v| v.into_iter().map(to_image).collect::<Vec<_>>()) {
            Some(mut v) if v.len() >= 2 => {
                let whole = v.pop().unwrap();
                let detail = v.pop().unwrap();
                self.images = Some((whole, detail));
                self.failed = false;
                if let Some(sent) = self.sent {
                    self.unshown = Some((seq, sent, Instant::now()));
                }
            }
            _ => self.failed = self.images.is_none(),
        }
        true
    }

    /// The size the newest request asked for: a page laid out anew (a window resized while it shows) asks again when it
    /// differs.
    pub fn asked(&self) -> Option<(u32, u32)> {
        self.asked
    }

    /// Sets the images directly (desktop snapshots).
    pub fn set(&mut self, whole: Image, detail: Image) {
        self.images = Some((whole, detail));
    }

    /// After the screen was presented: the timing of a preview that just became visible, as
    /// (seq, ms from request to file read, ms from request to on screen), once.
    pub fn shown(&mut self) -> Option<(u32, f32, f32)> {
        let (seq, sent, arrived) = self.unshown.take()?;
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        Some((seq, ms(arrived - sent), ms(sent.elapsed())))
    }

    /// The whole picture in its dark panel, the marker where the loupe looks, and the loupe: a light frame, the pixels at
    /// their actual size and the label "1:1" on its top edge.
    pub fn paint(&self, c: &mut Canvas, text: &mut Text, l: &Layout, caption_color: u32) {
        crate::shares::mark("picture-whole", l.whole.0, l.whole.1, l.whole.2, l.whole.3);
        crate::shares::mark("picture-detail", l.detail.0, l.detail.1, l.detail.2, l.detail.3);
        // No room for a picture (a window a few rows high): none, rather than one over the rows or the explanation.
        if l.whole.2 < 16 || l.whole.3 < 16 {
            return;
        }
        let n = l.step.max(1);
        // An image of the screen's pixels centred in `r`, n design pixels to each (`Layout::step`): cut to `r` where it is
        // larger, every cut and offset whole screen pixels.
        let half = |d: i32| d / (2 * n) * n;
        let blit = |c: &mut Canvas, img: &Image, (x, y, w, h): Rect| {
            let (iw, ih) = (img.w as i32 * n, img.h as i32 * n);
            let (bw, bh) = (iw.min(w) / n * n, ih.min(h) / n * n);
            let (sx, sy) = (half(iw - bw) / n, half(ih - bh) / n);
            c.blit_region(img, (sx as u32, sy as u32, (bw / n).max(1) as u32, (bh / n).max(1) as u32), x + half(w - bw), y + half(h - bh), bw, bh);
        };
        let (x, y, w, h) = l.whole;
        crate::retro::pill(c, x - INSET, y - INSET, w + 2 * INSET, h + 2 * INSET, 18, 0x1a1a1a);
        c.rect(x, y, w, h, 0x000000);
        const LIGHT: u32 = 0xeeeae0;
        match &self.images {
            Some((whole, detail)) => {
                blit(c, whole, l.whole);
                // The marker: a light line with a dark one inside it, readable on a bright and on a dark game.
                let (mx, my, mw, mh) = l.marker;
                c.frame(mx - 2, my - 2, mw + 4, mh + 4, 2, LIGHT);
                c.frame(mx, my, mw, mh, 1, 0x000000);
                self.paint_loupe(c, text, l, |c| blit(c, detail, l.detail));
            }
            None => {
                self.paint_loupe(c, text, l, |_| {});
                let msg = if self.failed { "No picture" } else { "" };
                let tw = text.width(Face::Body, CAPTION, msg);
                text.draw(c, Face::Body, CAPTION, x + (w - tw) / 2, y + h / 2 + 10, caption_color, msg);
            }
        }
    }

    /// The loupe's frame and label around what `inside` paints into `l.detail`.
    fn paint_loupe(&self, c: &mut Canvas, text: &mut Text, l: &Layout, inside: impl FnOnce(&mut Canvas)) {
        const LIGHT: u32 = 0xeeeae0;
        let (x, y, w, h) = l.detail;
        // A dark rim, then the light frame: it lifts off the picture it lies on.
        crate::retro::pill(c, x - INSET - 3, y - INSET - 3, w + 2 * INSET + 6, h + 2 * INSET + 6, 16, 0x101010);
        crate::retro::pill(c, x - INSET, y - INSET, w + 2 * INSET, h + 2 * INSET, 14, LIGHT);
        c.rect(x, y, w, h, 0x000000);
        inside(c);
        // "1:1" on the frame's top edge, at the left: the same in every language; smaller on a small loupe.
        let label = "1:1";
        let font = if w < 140 { 22 } else { CAPTION };
        let tw = text.width(Face::Body, font, label);
        let (lh, lw) = (font as i32 + 10, tw + font as i32 * 4 / 5);
        let (lx, ly) = (x + 6, y - INSET - lh / 2);
        crate::retro::pill(c, lx, ly, lw, lh, lh / 2, 0x101010);
        text.draw(c, Face::Body, font, lx + font as i32 * 2 / 5, ly + lh / 2 + crate::type_scale::mid(font), LIGHT, label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_menu_shot_is_the_whole_screen_and_only_the_one_asked_for_is_taken() {
        let (w, h) = (4u32, 3u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, 0x10, 0x20, 0xff]).collect();
        let shot = shot_from_screen(&rgba, w, h);
        assert_eq!((shot.w, shot.h, shot.px[5]), (4, 3, 0x05_10_20));
        let dir = crate::testutil::TestDir::new("shot");
        let file = dir.join("shot.bin");
        let (a, b) = (next_shot_seq(), next_shot_seq());
        assert_ne!(a, b);
        write(&file, a, &[&shot]).unwrap();
        let t0 = Instant::now();
        assert!(wait_for_shot(&file, b, Duration::from_millis(30)).is_none(), "an older shot is not this menu's");
        assert!(t0.elapsed() < crate::testutil::timeout(Duration::from_millis(500)));
        let got = wait_for_shot(&file, a, Duration::from_millis(30)).expect("the shot");
        assert_eq!((got.pixels.w, got.pixels.h, got.pixels.px), (shot.w, shot.h, shot.px.clone()));
        assert_eq!(got.game, None, "no rectangle given");
        // With the game's rectangle as the second image.
        let c = next_shot_seq();
        write(&file, c, &[&shot, &game_rect_image((1, 1, 3, 2))]).unwrap();
        let got = wait_for_shot(&file, c, Duration::from_millis(30)).expect("the shot");
        assert_eq!((got.pixels.w, got.game), (4, Some((1, 1, 3, 2))));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn an_old_shot_reader_still_takes_the_picture_when_game_bounds_are_present() {
        let dir = crate::testutil::TestDir::new("shot-old-reader");
        let file = dir.join("shot.bin");
        let picture = Pixels { w: 4, h: 3, px: vec![0x123456; 12] };
        let rect = game_rect_image((1, 1, 3, 2));
        write(&file, 5, &[&rect, &picture]).unwrap();
        // The pre-Zoom UI did decode(...).images.pop().
        let (_, mut old_images) = decode(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(old_images.pop().unwrap(), picture);
        let new = wait_for_shot(&file, 5, Duration::ZERO).unwrap();
        assert_eq!(new.pixels, picture);
        assert_eq!(new.game, Some((1, 1, 3, 2)));
    }

    #[test]
    fn invalid_shots_and_rectangles_cannot_crash_zoom() {
        let dir = crate::testutil::TestDir::new("shot-invalid");
        let file = dir.join("shot.bin");
        let image = Pixels { w: 4, h: 3, px: vec![0xabcdef; 12] };
        for rect in [(4, 0, 1, 1), (0, 3, 1, 1), (0, 0, 0, 1), (1, 1, u32::MAX, 2)] {
            write(&file, 3, &[&image, &game_rect_image(rect)]).unwrap();
            let shot = wait_for_shot(&file, 3, Duration::ZERO).unwrap();
            assert_eq!(shot.pixels, image, "a bad crop must still leave the game picture readable");
            assert_eq!(shot.game, None);
        }
        for (w, h) in [(0, 3), (4, 0), (u32::MAX, u32::MAX), (4096, 4097)] {
            let malformed = encode(3, &[&Pixels { w, h, px: vec![] }]);
            assert!(decode(&malformed).is_none());
            std::fs::write(&file, malformed).unwrap();
            assert!(wait_for_shot(&file, 3, Duration::ZERO).is_none());
        }
        let mut too_many = encode(3, &[&image]);
        too_many[12..16].copy_from_slice(&9u32.to_le_bytes());
        assert!(decode(&too_many).is_none());
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_shot_reader_retries_a_partial_write_until_the_picture_is_complete() {
        let dir = crate::testutil::TestDir::new("shot-partial");
        let file = dir.join("shot.bin");
        let image = Pixels { w: 4, h: 3, px: vec![0x123456; 12] };
        let bytes = encode(8, &[&image]);
        std::fs::write(&file, &bytes[..20]).unwrap();
        std::thread::scope(|scope| {
            let file = &file;
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                std::fs::write(file, bytes).unwrap();
            });
            assert_eq!(wait_for_shot(file, 8, Duration::from_secs(1)).unwrap().pixels, image);
        });
    }

    #[test]
    fn the_whole_screen_is_large_and_the_loupe_lies_on_its_corner() {
        // The Mini V2's band under four rows (the photo of 04.12.2026: a strip 80 px high under six rows).
        let l = layout(1240, 30, 414, 950, (1240, 1080));
        let (x, y, w, h) = l.whole;
        let (dx, dy, dw, dh) = l.detail;
        assert!(h <= 950 - 414 - 2 * INSET && h >= 950 - 414 - 2 * INSET - 2 * MAX_STEP, "as high as the band: {l:?}");
        assert!((w as f32 / h as f32 - 1240.0 / 1080.0).abs() < 0.01, "in the screen's shape: {l:?}");
        assert_eq!(dw, dh, "the loupe is square");
        assert_eq!(dw, loupe_side(h));
        assert!(dw >= h / 3, "a loupe that shows something: {l:?}");
        assert_eq!((dx + dw / 2, dy + dh), (x + w, y + h), "half beside the picture, its bottom on the picture's");
        assert!(x - INSET >= 30 && dx + dw + INSET <= 1240 - 30, "inside the margins: {l:?}");
        assert!(((x - 30) - (1240 - 30 - (dx + dw))).abs() <= MAX_STEP, "the two centred together: {l:?}");
        for v in [x, y, w, h, dx, dy, dw, dh] {
            assert_eq!(v % MAX_STEP, 0, "every edge on a whole screen pixel at every step (640x480 shows two design pixels as one): {l:?}");
        }
        // The marker: the loupe's square at the whole picture's scale, in its centre.
        let (mx, my, mw, mh) = l.marker;
        assert_eq!(mw, dw * w / 1240);
        assert!((mh - mw).abs() <= 1);
        assert!(((mx + mw / 2) - (x + w / 2)).abs() <= 1 && ((my + mh / 2) - (y + h / 2)).abs() <= 1);
        // Asked for: the loupe's width and the whole picture's height, in the screen's pixels.
        assert_eq!(l.asked(), (dw as u32, h as u32));
        assert_eq!(l.with_step(2).asked(), (dw as u32 / 2, h as u32 / 2));
        assert_eq!((step_for((1280, 960), (640, 480)), step_for((1240, 1080), (1240, 1080)), step_for((1707, 960), (1280, 720))), (2, 1, 1));
        assert_eq!((step_for((1280, 960), (320, 240)), l.with_step(4).asked()), (4, (dw as u32 / 4, h as u32 / 4)));
        assert_eq!((step_for((1440, 960), (480, 320)), l.with_step(3).step), (1, 1), "3:1 can't stand on the layout's edges");
    }

    #[test]
    fn a_wide_screen_s_picture_is_as_wide_as_the_page_allows() {
        // A band taller than the width allows the picture (a wide screen's).
        for (w, h) in [(1920, 1080), (1707, 960)] {
            let l = layout(w, 30, 60, h - 20, (w as u32, h as u32));
            assert!(image_height(60, h - 20) > l.whole.3, "{w}x{h}: the width limits it: {l:?}");
            let (x, _, ww, ih) = l.whole;
            let s = l.detail.2;
            let room = w - 60 - 2 * INSET;
            assert!(ww + s / 2 <= room && ww + s / 2 >= room - 2 * MAX_STEP - 8, "{w}x{h}: {l:?}");
            assert!(l.detail.0 + s + INSET <= w - 30, "{w}x{h}: inside the right margin: {l:?}");
            assert!((ww as f32 / ih as f32 - w as f32 / h as f32).abs() < 0.02, "{w}x{h}: {l:?}");
            assert!(x - INSET >= 30, "{l:?}");
        }
    }

    #[test]
    fn the_loupe_is_framed_labelled_and_shows_its_pixels_one_to_one() {
        let (w, h) = (1240, 1080);
        let l = layout(w, 30, 414, 950, (w as u32, h as u32));
        let mut live = Live::default();
        // The whole screen dark blue, the crop a checkerboard of single pixels (a 1:1 grid stays a grid).
        let (aw, ah) = l.asked();
        let whole = Image { w: l.whole.2 as u32, h: ah, px: vec![0x102040; (l.whole.2 as u32 * ah) as usize] };
        let detail = Image { w: aw, h: ah, px: (0..aw * ah).map(|i| if (i % aw + i / aw) % 2 == 0 { 0xffffff } else { 0x000000 }).collect() };
        live.set(whole, detail);
        let mut buf = vec![0x404040u32; (w * h) as usize];
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        live.paint(&mut c, &mut Text::new(), &l, 0x9a978f);
        let at = |x: i32, y: i32| buf[(y * w + x) as usize];
        let (dx, dy, dw, dh) = l.detail;
        let (cx, cy) = (dx + dw / 2, dy + dh / 2);
        assert_ne!(at(cx, cy), at(cx + 1, cy), "neighbouring pixels differ: 1:1, not scaled");
        assert_eq!(at(cx, cy), at(cx + 2, cy));
        assert_eq!(at(dx - INSET + 2, cy), 0xeeeae0, "the light frame round the loupe");
        assert_eq!(at(l.whole.0 + 4, l.whole.1 + 4), 0x102040, "the whole picture");
        let (mx, my, _, mh) = l.marker;
        assert_eq!(at(mx - 2, my + mh / 2), 0xeeeae0, "the marker where the loupe looks");
        // The label: its dark pill stands above the frame's top edge, over the whole picture, with light letters on it.
        let (lh, lx) = (CAPTION as i32 + 10, dx + 6);
        let ly = dy - INSET - lh / 2;
        assert_eq!(at(lx + lh, ly + 3), 0x101010, "the label's pill above the frame");
        let letters = (lx..lx + 80).flat_map(|x| (ly + 2..dy - INSET - 1).map(move |y| (x, y)));
        assert!(letters.into_iter().any(|(x, y)| at(x, y) >> 16 & 0xff > 0xa0), "\"1:1\" in light letters on it");
        // Nothing yet, and nothing coming: "No picture" in the whole screen's panel, never an empty hole.
        let mut buf = vec![0x404040u32; (w * h) as usize];
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        let failed = Live { failed: true, ..Default::default() };
        failed.paint(&mut c, &mut Text::new(), &l, 0x9a978f);
        let (x, y, ww, ih) = l.whole;
        let row = y + ih / 2;
        assert!((x..x + ww).any(|px| (y + ih / 2 - 20..row + 14).any(|py| buf[(py * w + px) as usize] == 0x9a978f)), "\"No picture\" painted");
    }

    #[test]
    fn on_a_640x480_panel_each_pixel_of_the_game_is_one_of_the_screen_s_in_the_loupe() {
        // Painted natively at two design pixels per screen pixel (1280x960 on 640x480, `Canvas::screen`): the loupe's
        // pixels are asked for in the screen's pixels and land on whole screen pixels, so one-pixel stripes stay stripes.
        // 640x480 at three band tops (odd ones too), and a 320x240 panel (four design pixels to one).
        for (top, step) in [(420, 2), (421, 2), (423, 2), (421, 4)] {
            let l = layout(1280, 30, top, 860, (1280, 960)).with_step(step);
            let (aw, ah) = l.asked();
            let stripes = Image { w: aw, h: ah, px: (0..aw * ah).map(|i| if (i / aw) % 2 == 0 { 0xffffff } else { 0x000000 }).collect() };
            let whole = Image { w: l.whole.2 as u32 / step as u32, h: ah, px: vec![0x102040; (l.whole.2 as u32 / step as u32 * ah) as usize] };
            let mut live = Live::default();
            live.set(whole, stripes);
            // A 4:1 panel is reduced afterwards (`ScaledFrame`'s box filter on whole 4x4 blocks): painted at design size here
            // and every screen pixel read as its block's top left design pixel, which is the block's only colour when the
            // loupe keeps pixels whole.
            let n = step.min(2) as u32;
            let canvas = (1280 / n, 960 / n);
            let mut buf = vec![0x404040u32; (canvas.0 * canvas.1) as usize];
            let mut c = Canvas::screen(&mut buf, canvas, n);
            live.paint(&mut c, &mut Text::new(), &l, 0x9a978f);
            let k = step as u32 / n;
            let block = |sx: u32, sy: u32| -> Option<u32> {
                let first = buf[(sy * k * canvas.0 + sx * k) as usize];
                (0..k).all(|dy| (0..k).all(|dx| buf[((sy * k + dy) * canvas.0 + sx * k + dx) as usize] == first)).then_some(first)
            };
            let (dx, dy, dw, dh) = l.detail;
            let s = step as u32;
            let col = (dx as u32 + dw as u32 / 2) / s;
            let rows: Vec<u32> = ((dy as u32 / s + 2)..((dy + dh) as u32 / s - 2)).map(|y| block(col, y).unwrap_or(0x808080)).collect();
            assert!(rows.iter().all(|&p| p == 0xffffff || p == 0x000000), "top {top} step {step}: no grey mix of two rows: {:x?}", &rows[..8]);
            assert!(rows.windows(2).all(|w| w[0] != w[1]), "top {top} step {step}: one screen row per row of the game");
        }
    }

    #[test]
    fn the_preview_stays_in_its_band_on_every_size() {
        // Short and tall, narrow and wide canvases (Android windows of any size): the picture and the loupe inside the
        // band and the canvas, the loupe never taller than the picture.
        for w in [320, 640, 1024, 1240, 1280, 1707, 1920, 2400] {
            for (top, bottom) in [(264, 270), (264, 290), (200, 230), (200, 260), (264, 300), (300, 700), (132, 1000)] {
                let l = layout(w, 30, top, bottom, (w as u32, (bottom + 200) as u32));
                let (x, y, ww, ih) = l.whole;
                let (dx, dy, dw, dh) = l.detail;
                assert!(y + ih + INSET <= bottom || ih == 0, "{w} {top}..{bottom}: over the explanation: {l:?}");
                if ih < 16 {
                    // No room: nothing painted, rather than a picture over the rows or the explanation.
                    let mut buf = vec![0x404040u32; (w * (bottom + 200)) as usize];
                    let mut c = Canvas::new(&mut buf, w as u32, (bottom + 200) as u32);
                    Live { failed: true, ..Default::default() }.paint(&mut c, &mut Text::new(), &l, 0x9a978f);
                    assert!(buf.iter().all(|&p| p == 0x404040), "{w} {top}..{bottom}: painted without room: {l:?}");
                    continue;
                }
                assert!(ww > 0 && ih > 0 && dw > 0 && dw == dh, "{w} {top}..{bottom}: {l:?}");
                assert!(dh <= ih && dy >= y, "{w} {top}..{bottom}: the loupe within the picture's height: {l:?}");
                assert!(x >= 0 && dx + dw <= w, "{w} {top}..{bottom}: inside the canvas: {l:?}");
                assert!(y >= top, "{w} {top}..{bottom}: under the rows: {l:?}");
            }
        }
    }

    #[test]
    fn only_the_newest_answer_counts() {
        let mut live = Live { seq: 3, sent: Some(Instant::now()), ..Default::default() };
        let px = |w: u32, h: u32| Pixels { w, h, px: vec![0; (w * h) as usize] };
        assert!(!live.receive(2, Some(vec![px(2, 2), px(3, 2)])));
        assert!(live.images.is_none());
        assert!(live.receive(3, Some(vec![px(2, 2), px(3, 2)])));
        let (whole, detail) = live.images.as_ref().unwrap();
        assert_eq!((whole.w, detail.w), (3, 2));
        assert!(live.shown().is_some() && live.shown().is_none(), "timing is reported once");
        // A timeout keeps the last good preview.
        live.seq = 4;
        assert!(live.receive(4, None));
        assert!(live.images.is_some() && !live.failed);
    }

    #[test]
    fn round_trip_and_truncated_files() {
        let a = Pixels { w: 2, h: 1, px: vec![0x112233, 0xffffff] };
        let b = Pixels { w: 1, h: 2, px: vec![0, 0x0a0b0c] };
        let data = encode(7, &[&a, &b]);
        assert_eq!(peek_seq(&data), Some(7));
        assert_eq!(decode(&data), Some((7, vec![a, b])));
        assert_eq!(decode(&data[..data.len() - 1]), None, "a short file is rejected, not misread");
        assert_eq!(decode(b"nonsense-and-more"), None);
    }

    #[test]
    fn crop_is_centred_and_overview_keeps_the_shape() {
        // 8x4 screen whose red channel is x and green channel is y.
        let (sw, sh) = (8u32, 4u32);
        let rgba: Vec<u8> = (0..sh).flat_map(|y| (0..sw).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect();
        let (crop, over) = from_screen(&rgba, sw, sh, 4, 2);
        assert_eq!((crop.w, crop.h), (4, 2));
        assert_eq!(crop.px[0], 2 << 16 | 1 << 8, "starts at (2, 1)");
        assert_eq!((over.w, over.h), (4, 2));
        // Each overview pixel averages a 2x2 block: (0+1)/2 = 0, (0+1)/2 = 0.
        assert_eq!(over.px[0], 0);
        assert_eq!(over.px[3], 6 << 16, "x 6..8 averages to 6 (integer)");
        // A crop larger than the screen is clamped.
        let (crop, _) = from_screen(&rgba, sw, sh, 100, 100);
        assert_eq!((crop.w, crop.h), (8, 4));
    }

    #[test]
    fn small_memory_cap_bounds_preview_file_and_pixels() {
        assert_eq!(max_file_bytes(false), MAX_FILE_BYTES);
        assert_eq!(max_file_bytes(true), SMALL_MEMORY_MAX_FILE_BYTES);
        assert_eq!(max_image_pixels(false), MAX_IMAGE_PIXELS);
        assert_eq!(max_image_pixels(true), SMALL_MEMORY_MAX_IMAGE_PIXELS);
        let a = Pixels { w: 4, h: 4, px: vec![0; 16] };
        let data = encode(1, &[&a]);
        assert!(decode_with_limits(&data, data.len(), 16).is_ok());
        assert_eq!(decode_with_limits(&data, data.len(), 15), Err(DecodeError::Invalid), "pixel count above limit is rejected");
        assert_eq!(decode_with_limits(&data, data.len() - 1, 16), Err(DecodeError::Invalid), "file size above limit is rejected");
        let dir = crate::testutil::TestDir::new("preview-reject");
        let file = dir.join("shot.bin");
        std::fs::write(&file, &data).unwrap();
        assert_eq!(read_requested_with(&file, 1, data.len() - 1, 16), ReadResult::Rejected, "oversized file rejects without retrying");
        assert_eq!(read_requested_with(&file, 1, data.len(), 15), ReadResult::Rejected, "oversized pixel count rejects without retrying");
        let t0 = Instant::now();
        let huge = encode(9, &[&Pixels { w: 4096, h: 4097, px: vec![] }]);
        std::fs::write(&file, huge).unwrap();
        assert!(wait_for_shot(&file, 9, Duration::from_secs(2)).is_none(), "malformed/oversized shot returns None immediately");
        assert!(t0.elapsed() < Duration::from_millis(200), "must not spin until timeout");
        // A 4K shot on a 1 GB board scales down cleanly with its game bounds instead of being rejected.
        let (w4k, h4k) = (3840u32, 2160u32);
        let big = Pixels { w: w4k, h: h4k, px: vec![0x336699; (w4k * h4k) as usize] };
        let (scaled, bounds) = fit_shot_for(big, Some((480, 0, 2880, 2160)), true);
        assert_eq!((scaled.w, scaled.h), (1920, 1080));
        assert_eq!(bounds, Some((240, 0, 1440, 1080)));
        let enc = encode(10, &[&game_rect_image(bounds.unwrap()), &scaled]);
        assert!(decode_with_limits(&enc, SMALL_MEMORY_MAX_FILE_BYTES, SMALL_MEMORY_MAX_IMAGE_PIXELS).is_ok());
    }
}
