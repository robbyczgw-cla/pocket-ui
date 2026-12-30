//! Small 0RGB images: the paused game frame (from grim) and save-state previews (RetroArch PNGs).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// The largest picture read from a file: 8192 pixels a side, 16.7 million pixels (64 MB as 0RGB). Covers, previews,
/// screenshots and frames are far below. A file claiming more is treated as damaged *before* anything is allocated
/// for it (a 196-byte PNG claiming 100 x 50,000,000 pixels made pocket-ui ask for 20 GB and abort, again
/// at every start, from the shelf's covers or the menu's previews).
pub const MAX_EDGE: u32 = 8192;
pub const MAX_PIXELS: u64 = 4096 * 4096;
/// On 1 GB boards (`device::small_memory`) cap decoded pictures at 2048 x 2048 (16 MB as 0RGB instead of 64 MB) so an
/// oversized cover or photo cannot spike RSS into OOM.
pub const SMALL_MEMORY_MAX_PIXELS: u64 = 2048 * 2048;

/// Whether a picture of `w` x `h` may be decoded for a device with `small_memory` (~1 GB RAM).
pub fn size_ok_for(w: u32, h: u32, small_memory: bool) -> bool {
    let max_pixels = if small_memory { SMALL_MEMORY_MAX_PIXELS } else { MAX_PIXELS };
    w > 0 && h > 0 && w <= MAX_EDGE && h <= MAX_EDGE && w as u64 * h as u64 <= max_pixels
}

/// Whether a picture of `w` x `h` may be decoded (see [`MAX_EDGE`], [`SMALL_MEMORY_MAX_PIXELS`]).
pub fn size_ok(w: u32, h: u32) -> bool {
    size_ok_for(w, h, crate::device::small_memory())
}

/// A PNG reader past the header with custom decoder memory limits, ignoring ancillary text and ICC chunks so a small
/// crafted file cannot expand a huge iCCP or text payload; None for a broken file or one larger than [`size_ok`] allows.
pub fn png_reader_with_limits<R: std::io::Read>(r: R, max_bytes: usize) -> Option<png::Reader<R>> {
    let mut decoder = png::Decoder::new_with_limits(r, png::Limits { bytes: max_bytes });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width, reader.info().height);
    if !size_ok(w, h) {
        eprintln!("image: a PNG of {w} x {h} pixels is not read");
        return None;
    }
    Some(reader)
}

/// A PNG reader past the header, with palette, grey and 16-bit expanded to 8-bit channels; None for a broken file or
/// one larger than [`size_ok`] allows. Every PNG pocket-ui decodes goes through here.
pub fn png_reader<R: std::io::Read>(r: R) -> Option<png::Reader<R>> {
    png_reader_with_limits(r, png::Limits::default().bytes)
}

/// Screenshot of the whole output via `grim` (PPM or PNG on stdout), falling back to the IPC
/// bridge's `pocket_grab [-o <OUT>] <file>` when `grim` is not installed or a bridge is active.
/// None when capture fails or does not answer in `timeout`.
pub fn capture_screen(timeout: Duration) -> Option<Image> {
    let mut grim = Command::new("grim");
    // Two screens (the RG DS Plus): the upper one's, where the game and the menu are (`second_screen::grim_output`).
    #[cfg(target_os = "linux")]
    let output = crate::second_screen::grim_output();
    #[cfg(target_os = "linux")]
    if let Some(output) = output.as_deref() {
        grim.args(["-o", output]);
    }
    grim.args(["-t", "ppm", "-"]);
    #[cfg(target_os = "linux")]
    {
        if prefer_bridge_grab() {
            return capture_using_output(Some(&crate::control::ipc::socket()?), output.as_deref(), &mut grim, timeout);
        }
        let fallback = crate::control::ipc::socket();
        return capture_grim_or_bridge(&mut grim, output.as_deref(), fallback.as_deref(), timeout);
    }
    #[cfg(not(target_os = "linux"))]
    capture_via(&mut grim, timeout)
}

#[cfg(all(target_os = "linux", feature = "brick"))]
fn use_bridge_capture(standalone: bool, card_host: bool) -> bool {
    standalone || card_host
}

#[cfg(target_os = "linux")]
pub(crate) fn prefer_bridge_grab() -> bool {
    #[cfg(feature = "brick")]
    if use_bridge_capture(crate::brick_profile::standalone(), crate::card_host::here()) {
        return true;
    }
    std::env::var_os("POCKETUI_POCKET_GRAB").is_some_and(|v| v == "1")
}

#[cfg(target_os = "linux")]
pub(crate) fn pocket_grab_command(output: Option<&str>, file: &Path) -> String {
    let path = file.display().to_string();
    match output.filter(|o| crate::wm_contract::valid_output_name(o)) {
        Some(out) => ["pocket_grab", "-o", out, &path].join(" "),
        None => ["pocket_grab", &path].join(" "),
    }
}

#[cfg(target_os = "linux")]
fn bridge_grab_open(socket: &Path, output: Option<&str>, timeout: Duration) -> Option<(BridgeCapture, std::fs::File, std::time::Instant)> {
    let deadline = std::time::Instant::now().checked_add(timeout)?;
    if timeout.is_zero() { return None; }
    let capture = BridgeCapture::new()?;
    let file = capture.file();
    let left = deadline.checked_duration_since(std::time::Instant::now())?;
    let cmd = pocket_grab_command(output, &file);
    let reply = match crate::control::ipc::request_at(socket, crate::control::ipc::RUN_COMMAND, &cmd, left) {
        Ok(reply) => reply,
        Err(error) => {
            if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
                // The single-threaded bridge may still be writing. A later tree
                // reply is a barrier after that request; cleanup never delays UI.
                let socket = socket.to_path_buf();
                let _ = std::thread::Builder::new().name("capture-cleanup".into()).spawn(move || {
                    let _ = crate::control::ipc::request_at(&socket, crate::control::ipc::GET_TREE, "", Duration::from_secs(3));
                    drop(capture);
                });
            }
            return None;
        }
    };
    if !crate::control::ipc::all_succeeded(&reply) || std::time::Instant::now() >= deadline { return None; }
    let meta = std::fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CAPTURE_BYTES { return None; }
    let source = std::fs::File::open(&file).ok()?;
    Some((capture, source, deadline))
}

#[cfg(target_os = "linux")]
pub(crate) fn bridge_grab_png(socket: &Path, output: Option<&str>, timeout: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let (_capture, source, deadline) = bridge_grab_open(socket, output, timeout)?;
    let mut reader = CaptureReader { source: source.take(MAX_CAPTURE_BYTES), deadline };
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).ok()?;
    if std::time::Instant::now() >= deadline || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(bytes)
}

#[cfg(target_os = "linux")]
fn capture_using_output(bridge: Option<&Path>, output: Option<&str>, grim: &mut Command, timeout: Duration) -> Option<Image> {
    use std::io::Read;
    let Some(socket) = bridge else { return capture_via(grim, timeout) };
    let (_capture, source, deadline) = bridge_grab_open(socket, output, timeout)?;
    let image = read_png(CaptureReader { source: source.take(MAX_CAPTURE_BYTES), deadline })?;
    (std::time::Instant::now() < deadline).then_some(image)
}

#[cfg(all(target_os = "linux", test))]
fn capture_using(bridge: Option<&Path>, grim: &mut Command, timeout: Duration) -> Option<Image> {
    capture_using_output(bridge, None, grim, timeout)
}

#[cfg(target_os = "linux")]
fn capture_grim_or_bridge(grim: &mut Command, output: Option<&str>, fallback_socket: Option<&Path>, timeout: Duration) -> Option<Image> {
    let deadline = std::time::Instant::now().checked_add(timeout)?;
    match crate::proc::run_with_timeout(grim, timeout) {
        Ok(out) => decode_capture_stdout(&out),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let socket = fallback_socket?;
            let left = deadline.checked_duration_since(std::time::Instant::now())?;
            capture_using_output(Some(socket), output, grim, left)
        }
        Err(_) => None,
    }
}

// Encoded screenshot cap for the IPC bridge capture path. Normal ROM images
// keep their existing limits, and Sway keeps using grim as its primary path.
#[cfg(target_os = "linux")]
const MAX_CAPTURE_BYTES: u64 = 16 * 1024 * 1024;

// One capture, including any bounded late-write cleanup, owns this slot.
// Another caller can omit its background instead of accumulating worker threads.
#[cfg(all(target_os = "linux", test))]
pub(crate) static BRIDGE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "linux")]
static CAPTURE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "linux")]
struct CaptureSlot;
#[cfg(target_os = "linux")]
impl Drop for CaptureSlot {
    fn drop(&mut self) { CAPTURE_PENDING.store(false, std::sync::atomic::Ordering::Release); }
}
#[cfg(target_os = "linux")]
struct BridgeCapture { dir: std::path::PathBuf, _slot: CaptureSlot }
#[cfg(target_os = "linux")]
impl BridgeCapture {
    fn new() -> Option<Self> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        CAPTURE_PENDING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        let slot = CaptureSlot;
        for _ in 0..16 {
            // /tmp is RAM on the card; do not inherit a port's card TMPDIR.
            let dir = Path::new("/tmp").join(format!("pocket-ui-capture-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Some(Self { dir, _slot: slot }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }
    fn file(&self) -> std::path::PathBuf { self.dir.join("frame.png") }
}
#[cfg(target_os = "linux")]
impl Drop for BridgeCapture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.file());
        // The bridge's atomic writer may have left its own temporary file after
        // an I/O error; this directory was created by this capture alone.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(target_os = "linux")]
struct CaptureReader<R> { source: R, deadline: std::time::Instant }
#[cfg(target_os = "linux")]
impl<R: std::io::Read> std::io::Read for CaptureReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if std::time::Instant::now() >= self.deadline { return Err(std::io::ErrorKind::TimedOut.into()); }
        self.source.read(bytes)
    }
}

fn decode_capture_stdout(out: &std::process::Output) -> Option<Image> {
    if !out.status.success() {
        return None;
    }
    if out.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        read_png(std::io::Cursor::new(&out.stdout))
    } else {
        parse_ppm(&out.stdout)
    }
}

fn capture_via(cmd: &mut Command, timeout: Duration) -> Option<Image> {
    let out = crate::proc::run_with_timeout(cmd, timeout).ok()?;
    decode_capture_stdout(&out)
}

/// Binary PPM (P6, maxval 255) as written by grim.
pub fn parse_ppm(data: &[u8]) -> Option<Image> {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while data.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        if data[i] == b'#' {
            while *data.get(i)? != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while !data.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        fields.push(std::str::from_utf8(&data[start..i]).ok()?.to_string());
    }
    if fields[0] != "P6" || fields[3] != "255" {
        return None;
    }
    let (w, h): (u32, u32) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    if !size_ok(w, h) {
        return None;
    }
    let body = data.get(i + 1..i + 1 + w as usize * h as usize * 3)?;
    let px = body.chunks_exact(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
    Some(Image { w, h, px })
}

/// Any PNG (palette, grey, 16-bit and alpha are converted); transparent pixels end up on black.
/// Width and height of a PNG from its header alone (the IHDR chunk in the first 24 bytes), without decoding it.
pub fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if &head[..8] != b"\x89PNG\r\n\x1a\n" || &head[12..16] != b"IHDR" {
        return None;
    }
    let (w, h) = (u32::from_be_bytes(head[16..20].try_into().ok()?), u32::from_be_bytes(head[20..24].try_into().ok()?));
    (w > 0 && h > 0 && size_ok(w, h)).then_some((w, h))
}

/// Exact division-free `c * a / 255` for all `(c, a)` in `0..=255 x 0..=255`.
#[inline(always)]
fn premul_u8(c: u8, a: u8) -> u32 {
    let x = c as u32 * a as u32;
    (x + 1 + (x >> 8)) >> 8
}

thread_local! {
    /// Working buffer bytes allocated by the most recent PNG/JPEG decode on this thread (for tests and diagnostics).
    static LAST_DECODE_PEAK_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn record_decode_peak(bytes: usize) {
    LAST_DECODE_PEAK_BYTES.with(|c| c.set(bytes));
}

/// Working buffer bytes allocated by the most recent PNG/JPEG decode on this thread.
pub fn last_decode_peak_bytes() -> usize {
    LAST_DECODE_PEAK_BYTES.with(std::cell::Cell::get)
}

fn fit_dims(sw: u32, sh: u32, max_w: i32, max_h: i32) -> (i32, i32) {
    if sw == 0 || sh == 0 || max_w <= 0 || max_h <= 0 {
        return (0, 0);
    }
    let scale = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32);
    ((sw as f32 * scale) as i32, (sh as f32 * scale) as i32)
}

pub fn load_png(path: &Path) -> Option<Image> {
    read_png(std::io::BufReader::new(crate::background_io::open(path).ok()?))
}

fn read_png_from_reader<R: std::io::Read>(mut reader: png::Reader<R>) -> Option<Image> {
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let px: Vec<u32> = match info.color_type {
        png::ColorType::Rgb => data.chunks_exact(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect(),
        png::ColorType::Rgba => data
            .chunks_exact(4)
            .map(|p| match p[3] {
                255 => (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32,
                0 => 0,
                a => premul_u8(p[0], a) << 16 | premul_u8(p[1], a) << 8 | premul_u8(p[2], a),
            })
            .collect(),
        png::ColorType::Grayscale => data.iter().map(|&g| (g as u32) * 0x010101).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).map(|p| premul_u8(p[0], p[1]) * 0x010101).collect(),
        png::ColorType::Indexed => return None,
    };
    record_decode_peak(buf.len() + px.len() * 4);
    Some(Image { w: info.width, h: info.height, px })
}

/// A PNG with its own transparency: straight alpha, 0xAARRGGBB (every other reader here lays the picture on black).
/// `fits` is asked with the size in the header, before the pixels get any memory; None for a picture it refuses, one
/// larger than [`size_ok`] allows, or one that doesn't decode whole.
pub(crate) fn read_png_argb<R: std::io::Read>(source: R, fits: impl FnOnce(u32, u32) -> bool) -> Option<Image> {
    let mut reader = png_reader(source)?;
    if !fits(reader.info().width, reader.info().height) {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let argb = |a: u8, r: u8, g: u8, b: u8| u32::from_be_bytes([a, r, g, b]);
    let px: Vec<u32> = match info.color_type {
        png::ColorType::Rgb => data.chunks_exact(3).map(|p| argb(255, p[0], p[1], p[2])).collect(),
        png::ColorType::Rgba => data.chunks_exact(4).map(|p| argb(p[3], p[0], p[1], p[2])).collect(),
        png::ColorType::Grayscale => data.iter().map(|&g| argb(255, g, g, g)).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).map(|p| argb(p[1], p[0], p[0], p[0])).collect(),
        png::ColorType::Indexed => return None,
    };
    (px.len() as u64 == info.width as u64 * info.height as u64).then_some(Image { w: info.width, h: info.height, px })
}

pub(crate) fn read_png<R: std::io::Read>(source: R) -> Option<Image> {
    read_png_from_reader(png_reader(source)?)
}

/// Streams a PNG row-by-row directly into a box-filtered target `(tw, th)` when downscaling non-interlaced
/// images, avoiding allocating a full-resolution raw frame buffer and 0RGB buffer. Produces pixel-for-pixel
/// identical output to `read_png` followed by `Image::resized`.
fn read_png_scaled<R: std::io::Read>(source: R, max_w: i32, max_h: i32, allow_upscale: bool) -> Option<Image> {
    let mut reader = png_reader(source)?;
    let (sw, sh) = (reader.info().width, reader.info().height);
    let interlaced = reader.info().interlaced;
    let (fw, fh) = fit_dims(sw, sh, max_w, max_h);
    if fw <= 0 || fh <= 0 {
        return None;
    }
    let (tw, th) = if allow_upscale || sw > fw as u32 || sh > fh as u32 {
        (fw as u32, fh as u32)
    } else {
        (sw, sh)
    };
    if interlaced || tw > sw || th > sh || (tw == sw && th == sh) {
        let img = read_png_from_reader(reader)?;
        return Some(if (tw, th) == (sw, sh) { img } else { img.resized(tw as i32, th as i32) });
    }
    let (ct, _) = reader.output_color_type();
    let ch = match ct {
        png::ColorType::Rgb => 3usize,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => return None,
    };
    let x_spans: Vec<(usize, usize)> = (0..tw)
        .map(|tx| {
            let x0 = (tx as u64 * sw as u64 / tw as u64) as usize;
            let x1 = ((tx as u64 + 1) * sw as u64 / tw as u64).max(x0 as u64 + 1).min(sw as u64) as usize;
            (x0, x1)
        })
        .collect();
    let mut acc = vec![[0u32; 3]; tw as usize];
    let mut px = Vec::with_capacity((tw * th) as usize);
    let row_bytes = sw as usize * ch;
    record_decode_peak(row_bytes + acc.capacity() * std::mem::size_of::<[u32; 3]>() + px.capacity() * 4);

    let mut ty = 0u32;
    let mut y = 0u32;
    let mut y0 = 0u32;
    let mut y1 = (sh as u64 / th as u64).max(1).min(sh as u64) as u32;
    while ty < th {
        let row = reader.next_row().ok()??;
        let data = row.data();
        match ch {
            3 => {
                for (a, &(x0, x1)) in acc.iter_mut().zip(&x_spans) {
                    for sx in x0..x1 {
                        let i = sx * 3;
                        a[0] += data[i] as u32;
                        a[1] += data[i + 1] as u32;
                        a[2] += data[i + 2] as u32;
                    }
                }
            }
            4 => {
                for (a, &(x0, x1)) in acc.iter_mut().zip(&x_spans) {
                    for sx in x0..x1 {
                        let i = sx * 4;
                        match data[i + 3] {
                            255 => {
                                a[0] += data[i] as u32;
                                a[1] += data[i + 1] as u32;
                                a[2] += data[i + 2] as u32;
                            }
                            0 => {}
                            al => {
                                a[0] += premul_u8(data[i], al);
                                a[1] += premul_u8(data[i + 1], al);
                                a[2] += premul_u8(data[i + 2], al);
                            }
                        }
                    }
                }
            }
            1 => {
                for (a, &(x0, x1)) in acc.iter_mut().zip(&x_spans) {
                    let mut sum = 0u32;
                    for &g in &data[x0..x1] {
                        sum += g as u32;
                    }
                    a[0] += sum;
                    a[1] += sum;
                    a[2] += sum;
                }
            }
            _ => {
                for (a, &(x0, x1)) in acc.iter_mut().zip(&x_spans) {
                    let mut sum = 0u32;
                    for sx in x0..x1 {
                        let i = sx * 2;
                        sum += premul_u8(data[i], data[i + 1]);
                    }
                    a[0] += sum;
                    a[1] += sum;
                    a[2] += sum;
                }
            }
        }
        y += 1;
        if y == y1 {
            let rows = y1.saturating_sub(y0);
            for (a, &(x0, x1)) in acc.iter_mut().zip(&x_spans) {
                let n = (rows * x1.saturating_sub(x0) as u32).max(1);
                px.push((a[0] / n) << 16 | (a[1] / n) << 8 | (a[2] / n));
                *a = [0; 3];
            }
            ty += 1;
            if ty < th {
                y0 = (ty as u64 * sh as u64 / th as u64) as u32;
                y1 = ((ty as u64 + 1) * sh as u64 / th as u64).max(y0 as u64 + 1).min(sh as u64) as u32;
            }
        }
    }
    (px.len() == (tw * th) as usize).then_some(Image { w: tw, h: th, px })
}

impl Image {
    /// What this picture is, cheaply: its size and a hash of up to 4096 of its pixels. For caches that are keyed by
    /// a picture lent for one paint and so cannot keep it alive (a freed picture's address is reused).
    pub fn fingerprint(&self) -> u64 {
        let step = (self.px.len() / 4096).max(1);
        let h = self.px.iter().step_by(step).fold(0xcbf2_9ce4_8422_2325u64, |h, p| (h ^ u64::from(*p)).wrapping_mul(0x100_0000_01b3));
        (h ^ u64::from(self.w)).wrapping_mul(0x100_0000_01b3) ^ u64::from(self.h)
    }

    /// Size that fits inside `max_w` x `max_h` while keeping the aspect ratio.
    pub fn fit(&self, max_w: i32, max_h: i32) -> (i32, i32) {
        if self.w == 0 || self.h == 0 {
            return (0, 0);
        }
        let scale = (max_w as f32 / self.w as f32).min(max_h as f32 / self.h as f32);
        ((self.w as f32 * scale) as i32, (self.h as f32 * scale) as i32)
    }

    /// The part (x, y, w, h) of the picture (pocket-core's rectangle of the game in its picture of the screen); None when
    /// it is empty or not inside.
    pub fn part(&self, (x, y, w, h): (u32, u32, u32, u32)) -> Option<Image> {
        if w == 0 || h == 0 || x.checked_add(w)? > self.w || y.checked_add(h)? > self.h {
            return None;
        }
        let mut px = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            let at = (row * self.w + x) as usize;
            px.extend_from_slice(&self.px[at..at + w as usize]);
        }
        Some(Image { w, h, px })
    }

    /// The picture at `aspect` (width / height), as the game is shown: a core's pixels needn't be square (Nestopia's NES
    /// picture is far wider than it is shown, night QA 27.11.2026). The height stays. None when there is nothing to do
    /// (no aspect, or the same shape within a pixel).
    pub fn shaped(&self, aspect: f32) -> Option<Image> {
        if !(aspect > 0.0) || !aspect.is_finite() || self.w == 0 || self.h == 0 {
            return None;
        }
        let w = (self.h as f32 * aspect).round().clamp(1.0, 8192.0) as u32;
        (w.abs_diff(self.w) > 1).then(|| self.resized(w as i32, self.h as i32))
    }

    /// Box-filtered downscale (each target pixel averages its source area); used for photos and box art,
    /// where nearest-neighbour would shimmer.
    pub fn resized(&self, w: i32, h: i32) -> Image {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        if self.w == 0 || self.h == 0 {
            return Image { w, h, px: vec![0; (w * h) as usize] };
        }
        let x_spans: Vec<(usize, usize)> = (0..w)
            .map(|tx| {
                let x0 = (tx * self.w / w) as usize;
                let x1 = ((tx + 1) * self.w / w).max(tx * self.w / w + 1).min(self.w) as usize;
                (x0, x1)
            })
            .collect();
        let sw = self.w as usize;
        let mut px = Vec::with_capacity((w * h) as usize);
        for ty in 0..h {
            let y0 = (ty * self.h / h) as usize;
            let y1 = ((ty + 1) * self.h / h).max(ty * self.h / h + 1).min(self.h) as usize;
            let rows = y1.saturating_sub(y0) as u32;
            for &(x0, x1) in &x_spans {
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for sy in y0..y1 {
                    let row = &self.px[sy * sw + x0..sy * sw + x1];
                    for &p in row {
                        r += (p >> 16) & 0xff;
                        g += (p >> 8) & 0xff;
                        b += p & 0xff;
                    }
                }
                let n = (rows * x1.saturating_sub(x0) as u32).max(1);
                px.push((r / n) << 16 | (g / n) << 8 | (b / n));
            }
        }
        Image { w, h, px }
    }
}

/// Baseline/progressive JPEG (PortMaster screenshots).
pub fn load_jpeg(path: &Path) -> Option<Image> {
    read_jpeg(std::io::BufReader::new(crate::background_io::open(path).ok()?))
}

/// [`load_jpeg`] from any reader (a picture already in memory: a cover chosen on the device, `covers::custom`).
pub(crate) fn read_jpeg<R: std::io::Read>(source: R) -> Option<Image> {
    let mut decoder = jpeg_decoder::Decoder::new(source);
    // The header first: nothing is allocated for a picture larger than `size_ok` allows (N2).
    decoder.read_info().ok()?;
    let head = decoder.info()?;
    if !size_ok(head.width as u32, head.height as u32) {
        eprintln!("image: a JPEG of {} x {} pixels is not read", head.width, head.height);
        return None;
    }
    let data = decoder.decode().ok()?;
    let info = decoder.info()?;
    let px: Vec<u32> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data.chunks_exact(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().map(|g| (*g as u32) * 0x010101).collect(),
        _ => return None,
    };
    record_decode_peak(data.len() + px.len() * 4);
    Some(Image { w: info.width as u32, h: info.height as u32, px })
}

/// Decodes a JPEG using DCT scaling (1/2, 1/4, 1/8) when larger than `(max_w, max_h)`, then box-filters
/// to the exact target size.
fn read_jpeg_scaled<R: std::io::Read>(source: R, max_w: i32, max_h: i32, allow_upscale: bool) -> Option<Image> {
    let mut decoder = jpeg_decoder::Decoder::new(source);
    decoder.read_info().ok()?;
    let head = decoder.info()?;
    let (sw, sh) = (head.width as u32, head.height as u32);
    if !size_ok(sw, sh) {
        eprintln!("image: a JPEG of {sw} x {sh} pixels is not read");
        return None;
    }
    let (fw, fh) = fit_dims(sw, sh, max_w, max_h);
    if fw <= 0 || fh <= 0 {
        return None;
    }
    let (tw, th) = if allow_upscale || sw > fw as u32 || sh > fh as u32 {
        (fw as u32, fh as u32)
    } else {
        (sw, sh)
    };
    if sw > tw && sh > th {
        if let Some(s) = [8u32, 4, 2].into_iter().find(|&s| sw / s >= tw && sh / s >= th) {
            let _ = decoder.scale((sw / s).max(1) as u16, (sh / s).max(1) as u16);
        }
    }
    let data = decoder.decode().ok()?;
    let info = decoder.info()?;
    let px: Vec<u32> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data.chunks_exact(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().map(|g| (*g as u32) * 0x010101).collect(),
        _ => return None,
    };
    record_decode_peak(data.len() + px.len() * 4);
    let img = Image { w: info.width as u32, h: info.height as u32, px };
    Some(if (img.w, img.h) == (tw, th) { img } else { img.resized(tw as i32, th as i32) })
}

/// Whether `bytes` begin as a JPEG file does.
pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// A downloaded picture made ready to be kept as a `.png`: a PNG that decodes whole stays as it is, a JPEG that does is
/// rewritten in place as an RGB PNG. False, and the file as it was, for anything else or a broken one.
pub fn settle_as_png(path: &Path) -> bool {
    if png_size(path).is_some() {
        return load_png(path).is_some();
    }
    let Some(img) = crate::background_io::read(path).ok().filter(|b| is_jpeg(b)).and_then(|b| read_jpeg(b.as_slice())) else { return false };
    let rgb: Vec<u8> = img.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.w, img.h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&rgb)).is_ok() && std::fs::write(path, &out).is_ok()
}

/// PNG or JPEG by file extension.
pub fn load_image(path: &Path) -> Option<Image> {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => load_png(path),
        Some("jpg" | "jpeg") => load_jpeg(path),
        _ => None,
    }
}

/// PNG or JPEG fitted to `(max_w, max_h)` while preserving aspect ratio (streams PNG rows and uses JPEG DCT
/// scaling on downscales to avoid full-resolution decode allocations).
pub fn load_image_fitted(path: &Path, max_w: i32, max_h: i32) -> Option<Image> {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => read_png_scaled(std::io::BufReader::new(crate::background_io::open(path).ok()?), max_w, max_h, true),
        Some("jpg" | "jpeg") => read_jpeg_scaled(std::io::BufReader::new(crate::background_io::open(path).ok()?), max_w, max_h, true),
        _ => None,
    }
}

/// Like [`load_image_fitted`], but leaves images already within `(max_w, max_h)` at their native size.
pub fn load_image_bounded(path: &Path, max_w: i32, max_h: i32) -> Option<Image> {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => read_png_scaled(std::io::BufReader::new(crate::background_io::open(path).ok()?), max_w, max_h, false),
        Some("jpg" | "jpeg") => read_jpeg_scaled(std::io::BufReader::new(crate::background_io::open(path).ok()?), max_w, max_h, false),
        _ => None,
    }
}

/// Decodes a PNG or JPEG from an already-opened reader (e.g. opened with `O_NOFOLLOW`), downscaling
/// to fit within `(max_w, max_h)` when larger while leaving smaller images at native size.
pub(crate) fn read_image_bounded<R: std::io::Read>(ext: &str, source: R, max_w: i32, max_h: i32) -> Option<Image> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => read_png_scaled(source, max_w, max_h, false),
        "jpg" | "jpeg" => read_jpeg_scaled(source, max_w, max_h, false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The square pause menu's Save copies the game alone out of pocket-core's picture of the screen (`app_save_media`):
    /// the rectangle's pixels, nothing outside it; a rectangle not inside gives nothing.
    #[test]
    fn a_part_is_the_rectangles_pixels() {
        let img = Image { w: 4, h: 3, px: (0..12).collect() };
        let p = img.part((1, 1, 2, 2)).unwrap();
        assert_eq!((p.w, p.h, p.px), (2, 2, vec![5, 6, 9, 10]));
        assert!(img.part((3, 0, 2, 1)).is_none() && img.part((0, 0, 0, 1)).is_none() && img.part((u32::MAX, 0, 2, 1)).is_none());
    }
    use crate::testutil::TestDir;
    use std::time::Instant;

    /// Transparency kept in every kind of PNG, with the colour under it as the file has it.
    #[test]
    fn a_png_keeps_its_alpha_when_asked_to() {
        let encode = |color, depth, palette: Option<(&[u8], &[u8])>, data: &[u8]| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, 2, 1);
            enc.set_color(color);
            enc.set_depth(depth);
            if let Some((colours, alpha)) = palette {
                enc.set_palette(colours.to_vec());
                enc.set_trns(alpha.to_vec());
            }
            enc.write_header().unwrap().write_image_data(data).unwrap();
            out
        };
        use png::{BitDepth::Eight, ColorType};
        let read = |png: &[u8]| read_png_argb(png, |w, h| (w, h) == (2, 1)).map(|i| i.px);
        let rgba = encode(ColorType::Rgba, Eight, None, &[9, 8, 7, 0, 200, 100, 50, 128]);
        assert_eq!(read(&rgba), Some(vec![0x0009_0807, 0x80c8_6432]));
        assert_eq!(read(&encode(ColorType::Rgb, Eight, None, &[1, 2, 3, 4, 5, 6])), Some(vec![0xff01_0203, 0xff04_0506]));
        assert_eq!(read(&encode(ColorType::Grayscale, Eight, None, &[7, 255])), Some(vec![0xff07_0707, 0xffff_ffff]));
        assert_eq!(read(&encode(ColorType::GrayscaleAlpha, Eight, None, &[7, 3, 255, 255])), Some(vec![0x0307_0707, 0xffff_ffff]));
        assert_eq!(read(&encode(ColorType::Rgba, png::BitDepth::Sixteen, None, &[9, 0, 8, 0, 7, 0, 64, 0, 0, 0, 0, 0, 0, 0, 255, 255])), Some(vec![0x4009_0807, 0xff00_0000]));
        assert_eq!(read(&encode(ColorType::Indexed, Eight, Some((&[10, 20, 30, 40, 50, 60], &[0, 77])), &[1, 0])), Some(vec![0x4d28_323c, 0x000a_141e]));
        assert!(read_png_argb(&rgba[..], |_, _| false).is_none(), "refused by its size");
        assert!(read(&rgba[..rgba.len() - 20]).is_none(), "cut off");
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for b in bytes {
            c ^= *b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }

    /// A PNG whose header claims `w` x `h` RGB pixels, with one row of data (a few hundred bytes).
    #[test]
    fn a_picture_takes_the_shape_the_game_is_shown_at() {
        // Nestopia's frame: far wider than the 4:3 it is shown at; SNES's 256x224 narrower.
        let wide = Image { w: 602, h: 240, px: vec![0x123456; 602 * 240] };
        let s = wide.shaped(4.0 / 3.0).unwrap();
        assert_eq!((s.w, s.h), (320, 240));
        assert_eq!(s.px[0], 0x123456, "the colours stay");
        let snes = Image { w: 256, h: 224, px: vec![0; 256 * 224] };
        assert_eq!(snes.shaped(4.0 / 3.0).map(|s| (s.w, s.h)), Some((299, 224)));
        assert!(snes.shaped(256.0 / 224.0).is_none(), "already in shape");
        assert!(snes.shaped(0.0).is_none() && snes.shaped(f32::NAN).is_none(), "no aspect: as it is");
    }

    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        };
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        let row = vec![0u8; 1 + w.min(64) as usize * 3];
        chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&row, 6));
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn a_picture_claiming_absurd_dimensions_is_refused_before_anything_is_allocated() {
        // 100 x 50,000,000 made the decoder buffer 15 GB (and pocket-ui abort) from a 200-byte file.
        let dir = TestDir::new("image-n2");
        let bomb = dir.join("cover.png");
        std::fs::write(&bomb, png_claiming(100, 50_000_000)).unwrap();
        assert!(std::fs::metadata(&bomb).unwrap().len() < 300);
        assert!(png_reader(std::io::Cursor::new(png_claiming(100, 10))).is_some(), "the crafted file itself is a valid PNG");
        assert!(png_reader(std::io::Cursor::new(png_claiming(100, 50_000_000))).is_none());
        assert!(load_png(&bomb).is_none());
        assert!(load_image(&bomb).is_none());
        assert!(crate::bezel::load_png_rgba(&bomb).is_none());
        assert!(png_reader(std::io::Cursor::new(png_claiming(9000, 10))).is_none(), "an edge over 8192");
        assert!(png_reader(std::io::Cursor::new(png_claiming(5000, 5000))).is_none(), "25 MP");
        // A real one of the largest kind still loads.
        let ok = dir.join("ok.png");
        let f = std::fs::File::create(&ok).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), 4096, 2);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![9u8; 4096 * 2 * 3]).unwrap();
        let img = load_png(&ok).expect("a sane PNG");
        assert_eq!((img.w, img.h, img.px.len()), (4096, 2, 8192));
        // A JPEG header claiming 65,000 x 65,000 (SOF0, one component; no data follows).
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0, 0, 11, 8];
        jpeg.extend_from_slice(&65000u16.to_be_bytes());
        jpeg.extend_from_slice(&65000u16.to_be_bytes());
        jpeg.extend_from_slice(&[1, 1, 0x11, 0]);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        let big = dir.join("shot.jpg");
        std::fs::write(&big, jpeg).unwrap();
        assert!(load_jpeg(&big).is_none());
        // A PPM claiming more than its bytes, or more than allowed: None (it used to overflow `w * h * 3`).
        assert!(parse_ppm(b"P6\n70000 70000\n255\n\0\0\0").is_none());
        assert!(parse_ppm(b"P6\n2 2\n255\n\0\0\0").is_none());
    }

    #[test]
    fn sizes_allowed() {
        assert!(size_ok_for(1, 1, false) && size_ok_for(1240, 1080, false) && size_ok_for(4096, 4096, false) && size_ok_for(8192, 2048, false));
        assert!(!size_ok_for(0, 10, false) && !size_ok_for(8193, 1, false) && !size_ok_for(1, 8193, false) && !size_ok_for(8192, 8192, false) && !size_ok_for(100, 50_000_000, false));
        // 1 GB handheld cap: normal covers and 1080p frames fit, a 4K/64 MB spike is refused.
        assert!(size_ok_for(1, 1, true) && size_ok_for(1920, 1080, true) && size_ok_for(2048, 2048, true) && size_ok_for(4096, 1024, true));
        assert!(!size_ok_for(2049, 2048, true) && !size_ok_for(4096, 4096, true) && !size_ok_for(8192, 2048, true));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_grim_that_hangs_gives_no_picture_instead_of_a_frozen_ui() {
        let t0 = Instant::now();
        assert!(capture_via(&mut sh("sleep 5"), Duration::from_millis(200)).is_none());
        assert!(t0.elapsed() < crate::testutil::timeout(Duration::from_secs(2)), "waited {:?}", t0.elapsed());
    }

    #[test]
    fn a_grim_that_answers_in_time_gives_the_picture() {
        let img = capture_via(&mut sh("printf 'P6\\n2 1\\n255\\n\\377\\0\\0\\0\\377\\0'"), Duration::from_secs(5)).expect("a picture");
        assert_eq!((img.w, img.h), (2, 1));
        assert_eq!(img.px, vec![0xff0000, 0x00ff00]);
    }

    #[test]
    fn a_grim_returning_png_keeps_the_paused_game_picture() {
        // The standalone framebuffer's grim helper returns PNG even when PPM was requested.
        let dir = TestDir::new("grim-png");
        let path = dir.join("frame.png");
        let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        let img = capture_via(Command::new("cat").arg(&path), Duration::from_secs(5)).expect("the PNG screenshot must remain visible behind the pause menu");
        assert_eq!((img.w, img.h, img.px), (2, 1, vec![0xff0000, 0x008000]));
    }

    #[test]
    fn a_png_screenshot_with_absurd_dimensions_or_truncated_data_is_refused() {
        let dir = TestDir::new("grim-png-bounds");
        let path = dir.join("frame.png");
        for bytes in [png_claiming(100, 50_000_000), png_claiming(2, 1)[..24].to_vec()] {
            std::fs::write(&path, bytes).unwrap();
            assert!(capture_via(Command::new("cat").arg(&path), Duration::from_secs(5)).is_none());
        }
    }

    #[cfg(target_os = "linux")]
    fn png_frame() -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 2, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 255, 0]).unwrap();
        out
    }

    #[cfg(target_os = "linux")]
    fn screenshot_bridge(dir: &Path, kind: &'static str) -> (std::path::PathBuf, std::thread::JoinHandle<Option<std::path::PathBuf>>) {
        use std::io::{Read, Write};
        let socket = dir.join("bridge.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let thread = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(2);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end => std::thread::sleep(Duration::from_millis(1)),
                    _ => return None,
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut head = [0; 14];
            stream.read_exact(&mut head).unwrap();
            assert_eq!(&head[..6], b"i3-ipc");
            assert_eq!(u32::from_ne_bytes(head[10..14].try_into().unwrap()), 0);
            let mut body = vec![0; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
            stream.read_exact(&mut body).unwrap();
            let command = String::from_utf8(body).unwrap();
            let path = std::path::PathBuf::from(command.strip_prefix("pocket_grab ").unwrap());
            assert!(!path.exists(), "a capture must never reuse a previous screenshot");
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
            match kind {
                "timeout" => { std::thread::sleep(Duration::from_millis(100)); std::fs::write(&path, png_frame()).unwrap(); }
                "missing" => {}
                "oversized" => { std::fs::File::create(&path).unwrap().set_len(16 * 1024 * 1024 + 1).unwrap(); }
                "symlink" => { std::os::unix::fs::symlink("/dev/zero", &path).unwrap(); }
                "damaged" => { std::fs::write(&path, b"not a PNG").unwrap(); }
                _ => std::fs::write(&path, png_frame()).unwrap(),
            }
            let reply = if kind == "failed" { br#"[{"success":false}]"#.as_slice() } else { br#"[{"success":true}]"#.as_slice() };
            let mut message = b"i3-ipc".to_vec();
            message.extend_from_slice(&(reply.len() as u32).to_ne_bytes());
            message.extend_from_slice(&0u32.to_ne_bytes());
            message.extend_from_slice(reply);
            let _ = stream.write_all(&message);
            Some(path)
        });
        (socket, thread)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_standalone_pause_picture_uses_its_bridge_even_when_grim_is_blocked() {
        let _serial = BRIDGE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestDir::new("pause-bridge");
        let mut previous = None;
        for _ in 0..2 {
            let bridge = TestDir::new("pause-bridge-server");
            let (socket, server) = screenshot_bridge(&bridge, "good");
            let marker = dir.join("grim-started");
            let mut grim = sh("printf started > \"$1\"; sleep 2");
            grim.arg("sh").arg(&marker);
            let frame = capture_using(Some(&socket), &mut grim, Duration::from_millis(100)).expect("a running bridge must supply the paused game's picture without waiting for grim");
            assert_eq!((frame.w, frame.h, frame.px), (2, 1, vec![0xff0000, 0x00ff00]));
            assert!(!marker.exists(), "the native pause must not start the slow helper process");
            let path = server.join().unwrap().unwrap();
            assert_ne!(previous.as_ref(), Some(&path));
            assert!(!path.exists() && !path.parent().unwrap().exists(), "the private screenshot must be removed after decoding");
            previous = Some(path);
        }
    }

    /// The paused game's picture on every host: a card of our own asks pocket-fb itself, the others start `grim`.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn bridge_grab_per_host() {
        let dir = TestDir::new("grab-hosts");
        std::fs::create_dir(dir.join("bin")).unwrap();
        crate::testutil::write_executable(&dir.join("bin/grim"), "#!/bin/sh\nprintf 'P6\\n1 1\\n255\\n\\001\\002\\003'\n");
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
        crate::paperplane::check_hosts_with(|cmd, host| {
            std::fs::create_dir(dir.join(host)).unwrap();
            cmd.env("PATH", &path).env("SWAYSOCK", dir.join(host).join("bridge.sock"));
        }, |h| {
            let _serial = BRIDGE_TEST.lock().unwrap_or_else(|e| e.into_inner());
            let bridge = matches!(h, "paperplane" | "baseos" | "brick-card");
            let folder = crate::control::ipc::socket().unwrap().parent().unwrap().to_path_buf();
            let server = bridge.then(|| screenshot_bridge(&folder, "good").1);
            let frame = capture_screen(Duration::from_secs(2)).expect("a picture");
            let expected = if bridge { (2, 1, vec![0xff0000, 0x00ff00]) } else { (1, 1, vec![0x010203]) };
            assert_eq!((frame.w, frame.h, frame.px), expected);
            if let Some(server) = server { assert!(server.join().unwrap().is_some(), "pocket-fb was asked"); }
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_bridge_never_reuses_a_frame_or_starts_grim() {
        let _serial = BRIDGE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestDir::new("pause-bridge-missing");
        let marker = dir.join("grim-started");
        let mut grim = sh("printf started > \"$1\"");
        grim.arg("sh").arg(&marker);
        assert!(capture_using(Some(&dir.join("missing.sock")), &mut grim, Duration::from_millis(100)).is_none());
        assert!(!marker.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn timed_out_failed_or_unsafe_bridge_pictures_are_refused_and_cleaned_up() {
        let _serial = BRIDGE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        for kind in ["timeout", "failed", "missing", "oversized", "symlink", "damaged"] {
            let dir = TestDir::new("pause-bridge-invalid");
            let (socket, server) = screenshot_bridge(&dir, kind);
            assert!(capture_using(Some(&socket), &mut sh("exit 1"), Duration::from_millis(40)).is_none(), "{kind}");
            let path = server.join().unwrap().unwrap();
            let end = Instant::now() + Duration::from_secs(2);
            while (path.parent().unwrap().exists() || CAPTURE_PENDING.load(std::sync::atomic::Ordering::Acquire)) && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
            assert!(!path.exists() && !path.parent().unwrap().exists(), "{kind}: no stale frame or private directory");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_grim_falls_back_to_pocket_grab_with_output_flag() {
        use crate::sway_ipc_server::{listen_atomic, serve_conn, ConnState, Criteria, IpcConn, IpcHandler};
        use crate::wm_contract::ContractAction;
        let _serial = BRIDGE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestDir::new("grim-fallback-grab");
        let sock = dir.join("bridge.sock");
        let listener = listen_atomic(&sock).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            struct Grabber(std::sync::mpsc::Sender<(Option<String>, std::path::PathBuf)>);
            impl IpcHandler for Grabber {
                fn version(&self) -> serde_json::Value { serde_json::json!({}) }
                fn workspaces(&self) -> serde_json::Value { serde_json::json!([]) }
                fn outputs(&self) -> serde_json::Value { serde_json::json!([]) }
                fn tree(&self) -> serde_json::Value { serde_json::json!({}) }
                fn run_action(&mut self, _: Option<&Criteria>, action: &str, _: Option<i32>) -> bool {
                    let Some(ContractAction::PocketGrab { output, path }) = ContractAction::parse(action) else {
                        return false;
                    };
                    std::fs::write(&path, png_frame()).unwrap();
                    let _ = self.0.send((output, std::path::PathBuf::from(path)));
                    true
                }
            }
            let mut h = Grabber(tx);
            let end = Instant::now() + Duration::from_secs(3);
            let mut conns = Vec::new();
            while stop_rx.try_recv().is_err() && Instant::now() < end {
                while let Ok((s, _)) = listener.accept() { conns.push(IpcConn::new(s)); }
                conns.retain_mut(|c| serve_conn(&mut h, c) != ConnState::Closed);
                std::thread::sleep(Duration::from_millis(2));
            }
        });

        let mut missing_grim = Command::new("pocket-ui-no-such-grim");
        let img = capture_grim_or_bridge(&mut missing_grim, Some("DSI-2"), Some(&sock), Duration::from_secs(2))
            .expect("missing grim must fall back to pocket_grab over SWAYSOCK");
        assert_eq!((img.w, img.h, img.px), (2, 1, vec![0xff0000, 0x00ff00]));
        let (got_output, got_path) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let _ = stop_tx.send(());
        server.join().unwrap();
        assert_eq!(got_output.as_deref(), Some("DSI-2"));
        assert!(!got_path.exists() && !got_path.parent().unwrap().exists(), "temp capture dir must be cleaned up");
    }

    #[test]
    fn a_failing_grim_gives_none() {
        assert!(capture_via(&mut sh("exit 1"), Duration::from_secs(5)).is_none());
        assert!(capture_via(&mut Command::new("pocket-ui-no-such-grim"), Duration::from_secs(5)).is_none());
    }

    #[test]
    fn premul_u8_matches_exact_division_by_255_for_all_pairs() {
        for c in 0u8..=255 {
            for a in 0u8..=255 {
                assert_eq!(premul_u8(c, a), (c as u32 * a as u32) / 255, "c={c}, a={a}");
            }
        }
    }

    #[test]
    fn streaming_fitted_png_matches_full_decode_bit_for_bit_with_tiny_peak_buffer() {
        let dir = TestDir::new("stream-png-fit");
        // Non-trivial RGBA image with gradients and partial transparency (1024 x 768 = ~6.3 MiB full decode buffers).
        let (w, h) = (1024u32, 768u32);
        let path = dir.join("big-cover.png");
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 255) / w) as u8;
                let g = ((y * 255) / h) as u8;
                let b = (((x + y) * 127) / (w + h)) as u8;
                let a = if (x + y) % 7 == 0 { 128 } else if (x + y) % 11 == 0 { 0 } else { 255 };
                raw.extend_from_slice(&[r, g, b, a]);
            }
        }
        {
            let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
            let mut enc = png::Encoder::new(file, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&raw).unwrap();
        }
        let full = load_png(&path).unwrap();
        let full_peak = last_decode_peak_bytes();
        let (fw, fh) = full.fit(211, 173);
        let expected = full.resized(fw, fh);

        let streamed = load_image_fitted(&path, 211, 173).unwrap();
        let streamed_peak = last_decode_peak_bytes();

        assert_eq!((streamed.w, streamed.h), (expected.w, expected.h));
        assert_eq!(streamed.px, expected.px, "streaming PNG downscale must match full decode + resized bit for bit");
        // Full decode held ~6.29 MiB (raw RGBA + full 0RGB); streaming holds 1 row + 1 accumulator + output (~145 KiB).
        assert!(full_peak >= 6 * 1024 * 1024, "sanity: full decode peak was {full_peak} bytes");
        assert!(streamed_peak * 20 <= full_peak, "streaming peak ({streamed_peak} B) must be at least 20x smaller than full decode ({full_peak} B)");

        // Bounded load keeps small images at native size without upscaling.
        let small_path = dir.join("small.png");
        {
            let file = std::io::BufWriter::new(std::fs::File::create(&small_path).unwrap());
            let mut enc = png::Encoder::new(file, 32, 24);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&vec![0x42u8; 32 * 24 * 3]).unwrap();
        }
        let bounded = load_image_bounded(&small_path, 256, 256).unwrap();
        assert_eq!((bounded.w, bounded.h), (32, 24));
    }

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn baseos_uses_direct_bridge_capture_ipc() {
        assert!(use_bridge_capture(true, false));
        assert!(use_bridge_capture(false, true));
        assert!(!use_bridge_capture(false, false));
    }
}
