//! pocket-core's picture: uploads each core frame into a GLES 3 texture and draws it as one quad,
//! sized and filtered by the pause menu's Picture settings (scaling, sharpness, effect).
//!
//! Everything happens in one fragment shader pass; sharpness and effect select a compile-time
//! variant (see `src/shaders/video.frag`, its numbers in `picture_fx.rs`) so a plain game pays for nothing it does
//! not use. Variants are compiled on first use, which is when the menu applies a change, not per frame.

use std::path::Path;

use glow::HasContext;

use crate::libretro::{Frame, PIXEL_0RGB1555, PIXEL_XRGB8888};
use crate::options::GameSettings;


pub use crate::video_program::{Effect, Sharpness};
use crate::video_program::{Pass, Programs};

/// The shape a turned frame takes on the panel: (width, height, aspect) to scale (`dest_rect`), for a `fw`×`fh` frame
/// the core shows at `aspect`, turned `core` quarter turns by the core's request and `user` more by Screen
/// orientation. A core that turns its picture gives the aspect of the picture as it is meant to be seen, upright
/// (FBNeo's vertical games 3:4, Beetle WonderSwan's portrait mode 9:14, as RetroArch reads it), so only the user's
/// turn swaps the aspect; the frame's own sides swap with every odd turn. An aspect of 0 or less (the frame's own
/// shape) stays so and follows the swapped sides.
pub fn turned_shape(fw: u32, fh: u32, aspect: f32, core: u32, user: u32) -> (u32, u32, f32) {
    let (w, h) = if (core + user) & 1 == 1 { (fh, fw) } else { (fw, fh) };
    let aspect = if user & 1 == 1 && aspect > 0.0 { 1.0 / aspect } else { aspect };
    (w, h, aspect)
}

/// Where a point of the turned picture lies in the frame: `(x, y)` as fractions (0..1, y down) of the picture's
/// rectangle on the panel, `turns` quarter turns counter-clockwise, to fractions of the frame. The same mapping as the
/// vertex shader's (`shaders/video.vert`), for touch.
pub fn frame_point(turns: u32, x: f32, y: f32) -> (f32, f32) {
    match turns & 3 {
        1 => (1.0 - y, x),
        2 => (1.0 - x, 1.0 - y),
        3 => (y, 1.0 - x),
        _ => (x, y),
    }
}

/// A `w`×`h` picture (rows top to bottom) turned `turns` quarter turns counter-clockwise, as the renderer draws it
/// (`frame_point`): (width, height, pixels). For the pause menu's preview stand-in in snapshots.
pub fn turn_pixels<T: Copy>(w: u32, h: u32, px: &[T], turns: u32) -> (u32, u32, Vec<T>) {
    let (tw, th) = if turns & 1 == 1 { (h, w) } else { (w, h) };
    let out = (0..th)
        .flat_map(|y| (0..tw).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (fx, fy) = frame_point(turns, (x as f32 + 0.5) / tw as f32, (y as f32 + 0.5) / th as f32);
            let (sx, sy) = (((fx * w as f32) as u32).min(w - 1), ((fy * h as f32) as u32).min(h - 1));
            px[(sy * w + sx) as usize]
        })
        .collect();
    (tw, th, out)
}


pub use crate::video_basics::{dest_rect, Rect, Scaling};
pub use crate::video_settings::{FrameMode, Orientation, Placing, VideoSettings};

/// What only pocket-core's side reads: the files (`options::GameSettings`), Kids Mode, the GBA colours' rule.
impl VideoSettings {
    /// Whether the picture gets the GBA screen's colours: LCD grid or SimpleTex with LCD colours on, on the GBA, and the
    /// emulator not correcting them already.
    pub fn lcd_colours(&self, system: &str) -> bool {
        self.effect.supports_lcd_colour() && self.lcd_colour && !self.core_colour && crate::options::applies("lcd_colour", system)
    }

    /// Reads the console's settings, or the game's own file when it has one (see `options.rs`).
    /// While Kids Mode is on (`kids.json`), the picture is the kids' picture (`for_kids`).
    pub fn load(data_dir: &Path, system: &str, rom: &Path) -> Self {
        Self::load_as(data_dir, system, rom, crate::kids::Config::load(data_dir).on)
    }

    /// `load` with Kids Mode given. Only the in-memory copy changes; the saved files stay as the grown-up left them.
    pub fn load_as(data_dir: &Path, system: &str, rom: &Path, kids: bool) -> Self {
        let v = Self::from_values(&GameSettings::load(data_dir, system, rom).effective());
        if kids { v.for_kids() } else { v }
    }

}




pub use crate::video_basics::glsl_for;
#[cfg(test)]
use crate::video_basics::desktop_glsl;

pub struct Renderer {
    gl: glow::Context,
    texture: glow::Texture,
    programs: Programs,
    /// (width, height, pixel format) of the texture's current storage; width 0 until a frame came.
    tex_size: (u32, u32, u32),
    swizzle: i32,
    /// The texture's (magnification, minification) filters as last set.
    filters: Option<(u32, u32)>,
    /// The texture changed since its mipmaps were made (the CRT's glow needs them).
    mips_dirty: bool,
    /// Quarter turns counter-clockwise the core asked for (SET_ROTATION), applied when drawing with Screen
    /// orientation's (`turns`).
    rotation: u32,
    /// Screen frame behind the picture.
    bezel: crate::bezel::Layer,
    /// The last `draw` to the screen drew no frame because it is still being prepared (`set_frame_async`).
    frame_pending: bool,
    /// The Ambient frame, drawn live from the picture.
    ambient: crate::ambient::Layer,
    /// The framebuffer `draw` draws into: the screen, or the preview's offscreen one.
    target: Option<glow::Framebuffer>,
    /// Offscreen target for previews: (framebuffer, its texture, size).
    offscreen: Option<(glow::Framebuffer, glow::Texture, (u32, u32))>,
    /// Read and draw framebuffers for `copy_texture` (hardware-rendered cores).
    copy_fbos: Option<(glow::Framebuffer, glow::Framebuffer)>,
    /// GPU time of the picture pass, when asked for (`POCKET_CORE_GPU_TIMER=1`, `set_gpu_timer`).
    timer: Option<GpuTimer>,
    /// The old-TV power-on squeezes the picture into its lit part (`crt_on::picture`): (top, height) in view pixels for
    /// the next `draw`; the frame around it stays where it is.
    squeeze: Option<(f32, f32)>,
}

/// GL timer queries around the picture pass (`GL_EXT_disjoint_timer_query` on GLES, `GL_ARB_timer_query` on desktop
/// GL), read back a few frames later so nothing waits for the GPU. Debug only: `POCKET_CORE_GPU_TIMER=1` makes
/// pocket-core log "gpu picture: …" every 600 pictures.
struct GpuTimer {
    free: Vec<glow::Query>,
    pending: std::collections::VecDeque<glow::Query>,
    /// Milliseconds per picture pass since the last report.
    samples: Vec<f32>,
    /// Log a report every this many samples (0: never; the caller asks with `gpu_timer_report`).
    log_every: usize,
}

/// `GL_TIME_ELAPSED(_EXT)` and `GL_GPU_DISJOINT_EXT`.
const TIME_ELAPSED: u32 = 0x88BF;
const GPU_DISJOINT: u32 = 0x8FBB;

impl GpuTimer {
    fn new(gl: &glow::Context, log_every: usize) -> Option<Self> {
        let ext = gl.supported_extensions();
        if !(ext.contains("GL_EXT_disjoint_timer_query") || ext.contains("GL_ARB_timer_query") || (!gl.version().is_embedded && gl.version().major >= 4)) {
            eprintln!("video: no timer queries on this GL ({}), GPU timing is off", unsafe { gl.get_parameter_string(glow::RENDERER) });
            return None;
        }
        let free = (0..6).filter_map(|_| unsafe { gl.create_query().ok() }).collect();
        Some(GpuTimer { free, pending: Default::default(), samples: Vec::new(), log_every })
    }

    /// Reads the results that are in, oldest first, without waiting.
    fn collect(&mut self, gl: &glow::Context, wait: bool) {
        unsafe {
            // A disjoint event (the GPU's clock changed) spoils the results in flight.
            let disjoint = gl.version().is_embedded && gl.get_parameter_i32(GPU_DISJOINT) != 0;
            while let Some(&q) = self.pending.front() {
                if !wait && gl.get_query_parameter_u32(q, glow::QUERY_RESULT_AVAILABLE) == 0 {
                    break;
                }
                let ns = gl.get_query_parameter_u32(q, glow::QUERY_RESULT);
                if !disjoint {
                    self.samples.push(ns as f32 / 1e6);
                }
                self.free.push(self.pending.pop_front().unwrap());
            }
        }
    }

    fn report(&self) -> Option<String> {
        if self.samples.is_empty() {
            return None;
        }
        let mut v = self.samples.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        Some(format!("gpu picture: {:.3} ms mean, median {:.3}, p99 {:.3} ({} passes)", mean, v[v.len() / 2], v[(v.len() * 99 / 100).min(v.len() - 1)], v.len()))
    }
}

/// `tex_size` format of a frame copied from a hardware-rendered core (RGBA8).
const FORMAT_HW: u32 = 0x1000;

impl Renderer {
    /// Compiles the plain variant (sharp, no effect) and creates the texture. The context must be
    /// current. An error carries the shader log.
    pub fn new(gl: glow::Context) -> Result<Self, String> {
        let texture = unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            texture
        };
        // Desktop OpenGL (for a core that renders with it, see `hw_render.rs`): the core profile
        // draws nothing without a vertex array object bound, even when no attribute is used.
        if !gl.version().is_embedded {
            unsafe {
                let vao = gl.create_vertex_array()?;
                gl.bind_vertex_array(Some(vao));
            }
        }
        let programs = Programs::new(&gl)?;
        Ok(Renderer {
            gl,
            texture,
            programs,
            tex_size: (0, 0, u32::MAX),
            swizzle: 0,
            filters: None,
            mips_dirty: true,
            rotation: 0,
            bezel: Default::default(),
            frame_pending: false,
            ambient: Default::default(),
            target: None,
            offscreen: None,
            copy_fbos: None,
            timer: None,
            squeeze: None,
        })
        .map(|mut r: Renderer| {
            if std::env::var_os("POCKET_CORE_GPU_TIMER").is_some() {
                r.timer = GpuTimer::new(&r.gl, 600);
            }
            r
        })
    }

    /// Measures the GPU time of every picture pass from now on (or stops). For tools; pocket-core uses
    /// `POCKET_CORE_GPU_TIMER=1`.
    pub fn set_gpu_timer(&mut self, on: bool) {
        self.timer = if on { GpuTimer::new(&self.gl, 0) } else { None };
    }

    /// Forgets the timings so far.
    pub fn gpu_timer_reset(&mut self) {
        if let Some(t) = self.timer.as_mut() {
            t.collect(&self.gl, true);
            t.samples.clear();
        }
    }

    /// The timings since the last reset, waiting for those still in flight; None without timer queries.
    pub fn gpu_timer_report(&mut self) -> Option<String> {
        let t = self.timer.as_mut()?;
        t.collect(&self.gl, true);
        t.report()
    }

    /// Compiles every variant (sharpness × effect, and the LCD grid with the GBA's colours) that isn't yet, for
    /// tests: the number compiled, or the first one the driver rejects with its log.
    pub fn check_variants(&mut self) -> Result<usize, String> {
        self.programs.check_all(&self.gl)
    }

    /// Compiles the variant `settings` will draw with, if it isn't yet, so the first picture doesn't wait for the driver (the Brick's
    /// `brick_picture`). A variant the driver rejects is remembered as such, as `draw` does.
    #[cfg(feature = "brick")]
    pub fn warm(&mut self, settings: &VideoSettings) {
        let variant = (settings.sharpness, settings.effect, settings.lcd_colours(self.bezel.system()));
        self.programs.warm(&self.gl, variant);
    }

    /// Turns the picture by `quarter_turns` x 90 degrees counter-clockwise, as the core asked (SET_ROTATION: vertical
    /// arcade games, WonderSwan's portrait mode).
    pub fn set_rotation(&mut self, quarter_turns: u32) {
        self.rotation = quarter_turns & 3;
    }

    /// The console being played (picks the frame style) and the folders frame packs are read from (`bezel::frame_dirs`).
    pub fn set_frame_source(&mut self, system: &str, frames_dirs: &[std::path::PathBuf]) {
        self.bezel.set_source(system, frames_dirs);
    }

    /// Prepare a frame that isn't ready on a thread and draw the picture without it meanwhile (`bezel::Layer::set_async`):
    /// pocket-core's first moments. Previews (`render_offscreen`) always wait for theirs.
    pub fn set_frame_async(&mut self, on: bool) {
        self.bezel.set_async(on);
    }

    /// The last frame drawn to the screen lacked its screen frame, which is still being prepared on a thread.
    pub fn frame_pending(&self) -> bool {
        self.frame_pending
    }

    /// Draws exactly what `draw` would put on a `view_w`×`view_h` screen into an offscreen buffer
    /// and reads it back: RGBA, rows top to bottom. For the pause menu's preview.
    pub fn render_offscreen(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) -> Vec<u8> {
        self.render_offscreen_over(view_w, view_h, aspect, settings, &mut |_| {})
    }

    /// `render_offscreen` with `over` drawing into the buffer after the picture, before it is read back (the overlay's
    /// pieces over the game, in tools and tests).
    pub fn render_offscreen_over(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings, over: &mut dyn FnMut(&glow::Context)) -> Vec<u8> {
        let (w, h) = (view_w.max(1), view_h.max(1));
        let mut out = vec![0u8; (w * h * 4) as usize];
        if !self.draw_offscreen(w, h, aspect, settings) {
            return out;
        }
        unsafe {
            let (fb, _, _) = self.offscreen.unwrap();
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            self.gl.viewport(0, 0, w as i32, h as i32);
            over(&self.gl);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            self.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut out));
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        // GL rows run bottom to top.
        let row = (w * 4) as usize;
        for y in 0..(h as usize / 2) {
            let (a, b) = out.split_at_mut((h as usize - 1 - y) * row);
            a[y * row..(y + 1) * row].swap_with_slice(&mut b[..row]);
        }
        out
    }

    /// Draws what `draw` would put on a `view_w`×`view_h` screen into the offscreen buffer, without reading it back
    /// (`render_offscreen`, and timing the shaders in tools). False when the buffer can't be made.
    pub fn draw_offscreen(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) -> bool {
        self.draw_offscreen_as(view_w, view_h, aspect, settings, true)
    }

    /// The Brick's direct way (`brick_gles`) before it takes the screen: the picture drawn as the screen would get it, into the
    /// offscreen buffer, with a frame that is still being prepared left to its thread. True when nothing was missing (the frame
    /// is there, the shaders compiled): the first picture on the screen then looks like the bridge's last one.
    #[cfg(feature = "brick")]
    pub fn ready_offscreen(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) -> bool {
        let was_pending = self.frame_pending;
        let drawn = self.draw_offscreen_as(view_w, view_h, aspect, settings, false);
        let ready = drawn && !self.frame_pending;
        self.frame_pending = was_pending;
        ready
    }

    fn draw_offscreen_as(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings, wait_for_frame: bool) -> bool {
        let (w, h) = (view_w.max(1), view_h.max(1));
        unsafe {
            if let Some((fb, tex, size)) = self.offscreen {
                if size != (w, h) {
                    self.gl.delete_framebuffer(fb);
                    self.gl.delete_texture(tex);
                    self.offscreen = None;
                }
            }
            if self.offscreen.is_none() {
                let (Ok(fb), Ok(tex)) = (self.gl.create_framebuffer(), self.gl.create_texture()) else { return false };
                self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                self.gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                self.gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
                self.offscreen = Some((fb, tex, (w, h)));
            }
            let (fb, _, _) = self.offscreen.unwrap();
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            // A preview shows the Ambient frame of this very picture, not an average with older ones.
            self.ambient.reset();
            self.target = Some(fb);
            // A preview waits for its frame; what the screen showed last stays what `frame_pending` says.
            if wait_for_frame {
                let (was_async, was_pending) = (self.bezel.set_async(false), self.frame_pending);
                self.draw(w, h, aspect, settings);
                self.bezel.set_async(was_async);
                self.frame_pending = was_pending;
            } else {
                self.draw(w, h, aspect, settings);
            }
            self.target = None;
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        true
    }

    /// The GL context, for things drawn on top of the picture (see `overlay`).
    /// What has been drawn for the screen so far (the window's own buffer, before it is swapped): RGBA, rows bottom to
    /// top as GL reads them. For a frame dump (`frame_dump`).
    pub fn read_screen(&self, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w * h * 4) as usize];
        // SAFETY: reads into a buffer of exactly w * h RGBA pixels with rows packed 4-aligned.
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            self.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut out));
        }
        out
    }

    pub fn gl(&self) -> &glow::Context {
        &self.gl
    }

    /// Width and height of the last frame (a 3D core's internal resolution); (0, 0) before the first.
    pub fn frame_size(&self) -> (u32, u32) {
        (self.tex_size.0, self.tex_size.1)
    }

    /// True once a frame has been uploaded.
    pub fn has_frame(&self) -> bool {
        self.tex_size.0 > 0
    }

    /// Copies a core frame into the texture (RGB565, XRGB8888 or 0RGB1555).
    pub fn upload(&mut self, frame: &Frame) {
        self.upload_pixels(frame.width, frame.height, frame.pitch, frame.format, &frame.data);
    }

    /// Copies borrowed pixel bytes directly into the texture without allocating a `Frame`.
    pub fn upload_pixels(&mut self, width: u32, height: u32, pitch: usize, format: u32, raw: &[u8]) {
        let gl = &self.gl;
        let prep = prepare_upload(width, height, pitch, format, raw);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, prep.row_length);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, prep.alignment);
            let size = (width, height, format);
            if self.tex_size != size {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, prep.internal as i32, width as i32, height as i32, 0, prep.gl_format, prep.kind, Some(&prep.data));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, crate::video_program::max_mip_level(height));
                self.tex_size = size;
            } else {
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, width as i32, height as i32, prep.gl_format, prep.kind, glow::PixelUnpackData::Slice(&prep.data));
            }
            self.swizzle = prep.swizzle;
        }
        self.mips_dirty = true;
    }

    /// Takes a frame from a hardware-rendered core: copies the `w`×`h` corner of its framebuffer
    /// texture `src` into the frame texture, turned upright when the core drew it bottom-up
    /// (OpenGL's own origin; libretro cores usually render top-down).
    pub fn copy_texture(&mut self, src: glow::Texture, w: u32, h: u32, bottom_left_origin: bool) {
        let gl = &self.gl;
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            if self.tex_size != (w, h, FORMAT_HW) {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, crate::video_program::max_mip_level(h));
                self.tex_size = (w, h, FORMAT_HW);
            }
            let (read, draw) = match self.copy_fbos {
                Some(f) => f,
                None => match (gl.create_framebuffer(), gl.create_framebuffer()) {
                    (Ok(r), Ok(d)) => *self.copy_fbos.insert((r, d)),
                    _ => return,
                },
            };
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(src), 0);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
            gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(self.texture), 0);
            let (y0, y1) = if bottom_left_origin { (h as i32, 0) } else { (0, h as i32) };
            gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, y0, w as i32, y1, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        self.swizzle = 0;
        self.mips_dirty = true;
    }

    /// The frame texture with its size when it holds a hardware-rendered core's frame (`copy_texture`), for a copy on the GPU (the
    /// Brick's direct way keeps one every 2 s for a moment's photo).
    #[cfg(feature = "brick")]
    pub fn hw_texture(&self) -> Option<(glow::Texture, u32, u32)> {
        let (w, h, format) = self.tex_size;
        (w > 0 && format == FORMAT_HW).then_some((self.texture, w, h))
    }

    /// The frame texture read back as an XRGB8888 `Frame` (save-state previews of hardware-rendered
    /// cores, which deliver no frame in memory).
    pub fn read_frame(&self) -> Option<Frame> {
        let (w, h, format) = self.tex_size;
        if w == 0 || format != FORMAT_HW {
            return None;
        }
        let (read, _) = self.copy_fbos?;
        let gl = &self.gl;
        let mut data = vec![0u8; (w * h * 4) as usize];
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(self.texture), 0);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut data));
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        // RGBA bytes to XRGB8888's B, G, R, X.
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Some(Frame { width: w, height: h, pitch: w as usize * 4, format: PIXEL_XRGB8888, data })
    }

    /// Quarter turns counter-clockwise the picture is drawn with: the core's request (SET_ROTATION) and Screen
    /// orientation's.
    pub fn turns(&self, settings: &VideoSettings) -> u32 {
        (self.rotation + settings.orientation.turns()) & 3
    }

    /// Where `draw` puts the last frame, in view pixels, and whether it is turned by a quarter (SET_ROTATION, Screen
    /// orientation); `None` before the first frame.
    pub fn placement(&self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) -> Option<(Rect, bool)> {
        let (fw, fh, _) = self.tex_size;
        if fw == 0 {
            return None;
        }
        let (dw, dh, aspect) = turned_shape(fw, fh, aspect, self.rotation, settings.orientation.turns());
        let (view_w, view_h) = (view_w.max(1), view_h.max(1));
        let placing = Placing { pack: self.pack_window(view_w, view_h, settings), ..settings.placing(self.bezel.system()) };
        Some((placing.rect(view_w, view_h, dw, dh, aspect), self.turns(settings) & 1 == 1))
    }

    /// The pack frame Auto draws on a `view_w`×`view_h` screen, which places the picture in its hole
    /// (`bezel::pack_rect`); None for other frames or when the pack's picture can't be read.
    fn pack_window(&self, view_w: u32, view_h: u32, settings: &VideoSettings) -> Option<crate::bezel::PackWindow> {
        settings.draws_packs().then(|| self.bezel.pack_window((view_w, view_h))).flatten()
    }

    /// The picture on screen for touch input: its rectangle, the frame's size and how it is turned. `None` before
    /// the first frame.
    pub fn picture(&self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) -> Option<crate::touch::Picture> {
        let (r, _) = self.placement(view_w, view_h, aspect, settings)?;
        let (fw, fh, _) = self.tex_size;
        Some(crate::touch::Picture { x: r.x as f32, y: r.y as f32, w: r.w as f32, h: r.h as f32, frame_w: fw, frame_h: fh, turns: self.turns(settings) })
    }

    /// The picture of the following `draw`s squeezed to (top, height) in view pixels (`crt_on::picture`), or as placed.
    pub fn set_squeeze(&mut self, squeeze: Option<(f32, f32)>) {
        self.squeeze = squeeze;
    }

    /// Clears the viewport to black and draws the last uploaded frame. `aspect` is the core's
    /// display aspect ratio (0: the frame's own).
    pub fn draw(&mut self, view_w: u32, view_h: u32, aspect: f32, settings: &VideoSettings) {
        let (view_w, view_h) = (view_w.max(1), view_h.max(1));
        self.frame_pending = false;
        let placement = self.placement(view_w, view_h, aspect, settings);
        let variant = (settings.sharpness, settings.effect, settings.lcd_colours(self.bezel.system()));
        // Sharp samples texels as they are; Soft and the scanline effects need the hardware's bilinear (they
        // steer where they sample); Crisp fetches texels itself; the CRT's and Soft glow's halo read the mipmaps, made here
        // from each new picture (a few µs for a 2D console's picture).
        if placement.is_some() {
            unsafe { self.gl.bind_texture(glow::TEXTURE_2D, Some(self.texture)) };
            crate::video_program::prepare_texture(&self.gl, variant, &mut self.filters, &mut self.mips_dirty);
        }
        // Ambient samples the picture into its own small images first, then comes back here.
        let ambient = settings.shows_frame() && settings.frame == FrameMode::Ambient;
        if let (true, Some((r, _))) = (ambient, placement) {
            self.ambient.update(&self.gl, self.target, view_w, view_h, r, self.texture, self.swizzle, self.turns(settings));
        }
        unsafe {
            self.gl.viewport(0, 0, view_w as i32, view_h as i32);
            self.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        let (fw, fh, _) = self.tex_size;
        let turns = self.turns(settings);
        let Some((r, turned)) = placement else { return };
        let dh = if turned { fw } else { fh };
        if ambient {
            self.ambient.show(&self.gl, view_w, view_h, r);
        } else if settings.shows_frame() {
            let fixed = settings.fixed_style(self.bezel.system());
            let pack = self.pack_window(view_w, view_h, settings);
            self.frame_pending = !self.bezel.draw(&self.gl, view_w, view_h, r, r.h as f32 / dh as f32, fixed);
            // The pack's picture turned out unreadable: the built-in frame instead, around the picture placed as
            // without a pack (once: the pack is gone now).
            if pack.is_some() && self.pack_window(view_w, view_h, settings).is_none() {
                return self.draw(view_w, view_h, aspect, settings);
            }
        }

        // The old-TV power-on: the picture squeezed into what is lit, the frame around it as placed.
        let r = match self.squeeze {
            Some((top, height)) => Rect { y: top.round().max(0.0) as u32, h: (height.round() as u32).max(1), ..r },
            None => r,
        };
        let gl = &self.gl;
        // The GPU timer (debug) brackets the picture pass alone, not the frame around it or the HUD.
        let timed = self.timer.as_mut().and_then(|t| t.free.pop());
        if let Some(q) = timed {
            unsafe { gl.begin_query(TIME_ELAPSED, q) };
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
        }
        // Pixel rectangle (top-left origin) to NDC (bottom-left, -1..1).
        let (vw, vh) = (view_w as f32, view_h as f32);
        let ndc = |px: u32, total: f32| px as f32 / total * 2.0 - 1.0;
        // Output pixels per source texel along the source's own x and y.
        let (sx, sy) = if turned { (r.h as f32 / fw as f32, r.w as f32 / fh as f32) } else { (r.w as f32 / fw as f32, r.h as f32 / fh as f32) };
        let upscaled_3d = self.tex_size.2 == FORMAT_HW;
        let lines = crate::picture_fx::crt_lines(fh, upscaled_3d, crate::picture_fx::native_lines(self.bezel.system()));
        let pass = Pass { rect: [ndc(r.x, vw), -ndc(r.y + r.h, vh), ndc(r.x + r.w, vw), -ndc(r.y, vh)], src: (fw as f32, fh as f32), scale: (sx, sy), turns, bgr: self.swizzle == 1, lines };
        self.programs.get(&self.gl, variant).draw(&self.gl, &pass);
        if let (Some(q), Some(t)) = (timed, self.timer.as_mut()) {
            unsafe { gl.end_query(TIME_ELAPSED) };
            t.pending.push_back(q);
            t.collect(gl, false);
            if t.log_every > 0 && t.samples.len() >= t.log_every {
                if let Some(r) = t.report() {
                    eprintln!("{r}");
                }
                t.samples.clear();
            }
        }
        // A frame may draw over a strip of the picture that holds no game (the Twin frame's hinge in
        // the gap between the DS screens). Not while a new frame is still being drawn: the old one's strip may lie where the
        // new picture has game.
        if settings.shows_frame() && !ambient && !self.frame_pending {
            self.bezel.draw_inlay(&self.gl, view_w, view_h, r);
        }
    }

    /// A state was saved: the frame's power light flashes.
    pub fn flash_frame_light(&mut self) {
        self.bezel.flash_light();
    }
}

struct UploadSpec<'a> {
    internal: u32,
    gl_format: u32,
    kind: u32,
    swizzle: i32,
    row_length: i32,
    alignment: i32,
    data: std::borrow::Cow<'a, [u8]>,
}

fn prepare_upload<'a>(width: u32, height: u32, pitch: usize, format: u32, raw: &'a [u8]) -> UploadSpec<'a> {
    let (bpp, internal, gl_format, kind, swizzle) = match format {
        PIXEL_XRGB8888 => (4, glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, 1),
        _ => (2, glow::RGB565, glow::RGB, glow::UNSIGNED_SHORT_5_6_5, 0),
    };
    let data = if format == PIXEL_0RGB1555 {
        std::borrow::Cow::Owned(rgb1555_slice_to_565(width, height, pitch, raw))
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    let row_length = if format == PIXEL_0RGB1555 { width as i32 } else { (pitch / bpp) as i32 };
    let alignment = if bpp == 4 { 4 } else { 2 };
    UploadSpec { internal, gl_format, kind, swizzle, row_length, alignment, data }
}

/// 0RGB1555 has no GL upload format; widen the 5-bit green to 6 bits and use RGB565.
pub fn rgb1555_to_565(frame: &Frame) -> Vec<u8> {
    rgb1555_slice_to_565(frame.width, frame.height, frame.pitch, &frame.data)
}

fn rgb1555_slice_to_565(width: u32, height: u32, pitch: usize, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 2) as usize);
    for y in 0..height as usize {
        let row = &data[y * pitch..y * pitch + width as usize * 2];
        for px in row.chunks_exact(2) {
            let v = u16::from_le_bytes([px[0], px[1]]);
            let (r, g, b) = ((v >> 10) & 0x1f, (v >> 5) & 0x1f, v & 0x1f);
            out.extend_from_slice(&(r << 11 | (g << 1 | g >> 4) << 5 | b).to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    #[test]
    fn kids_mode_picks_aspect_over_any_saved_scaling_and_frame() {
        for sc in ["native", "integer-smaller", "fullscreen", "aspect"] {
            let mut v = VideoSettings::default();
            v.set("scaling", sc);
            v.set("frame", "shell");
            let k = v.for_kids();
            assert_eq!((k.scaling, k.frame), (Scaling::Aspect, FrameMode::None), "{sc}");
        }
        assert_eq!(dest_rect(Scaling::Aspect, 640, 480, 240, 160, 1.5), Rect { x: 0, y: 26, w: 640, h: 427 });
    }

    #[test]
    fn kids_mode_leaves_saved_settings_alone() {
        let dir = crate::testutil::TestDir::new("kids-aspect");
        let rom = std::path::Path::new("/roms/gba/Game.gba");
        let mut gs = GameSettings::load(&dir, "gba", rom);
        gs.values.insert("scaling".into(), "integer".into());
        gs.values.insert("frame".into(), "shell".into());
        assert!(gs.save_for_console());
        gs.values.insert("scaling".into(), "integer-smaller".into());
        assert!(gs.save_for_game());
        let off = VideoSettings::load_as(&dir, "gba", rom, false);
        assert_eq!((off.scaling, off.frame), (Scaling::IntegerSmaller, FrameMode::Shell), "off: the per-game value, as saved");
        let on = VideoSettings::load_as(&dir, "gba", rom, true);
        assert_eq!((on.scaling, on.frame), (Scaling::Aspect, FrameMode::None));
        let again = VideoSettings::load_as(&dir, "gba", rom, false);
        assert_eq!(again, off, "leaving Kids Mode brings the saved picture back");
    }

    use super::*;
    use crate::testutil::TestDir;

    const R: fn(u32, u32, u32, u32) -> Rect = |x, y, w, h| Rect { x, y, w, h };

    #[test]
    fn native_game_boy_is_7x_centered() {
        let r = dest_rect(Scaling::Native, 1240, 1080, 160, 144, 160.0 / 144.0);
        assert_eq!(r, R(60, 36, 1120, 1008));
    }

    #[test]
    fn native_snes_has_whole_height_in_4_3() {
        let r = dest_rect(Scaling::Native, 1240, 1080, 256, 224, 4.0 / 3.0);
        assert_eq!((r.h, r.h % 224), (896, 0));
        assert_eq!(r.w, 1195);
        assert_eq!((r.x, r.y), (22, 92));
    }

    #[test]
    fn native_steps_down_until_the_width_fits() {
        // NES 256x240 in 4:3: 4x would be 960 tall but 1280 wide, wider than the screen.
        let r = dest_rect(Scaling::Native, 1240, 1080, 256, 240, 4.0 / 3.0);
        assert_eq!((r.w, r.h), (960, 720));
        // A very wide frame: 2x is the largest that fits.
        let r = dest_rect(Scaling::Native, 1240, 1080, 480, 144, 480.0 / 144.0);
        assert_eq!((r.w, r.h), (960, 288));
    }

    #[test]
    fn native_falls_back_to_aspect_when_1x_does_not_fit() {
        let r = dest_rect(Scaling::Native, 1240, 1080, 1920, 1080, 16.0 / 9.0);
        assert_eq!(r, dest_rect(Scaling::Aspect, 1240, 1080, 1920, 1080, 16.0 / 9.0));
        assert_eq!((r.w, r.h), (1240, 698));
    }

    #[test]
    fn on_a_tv_the_picture_scales_by_whole_numbers_to_1080_and_2160_lines() {
        // TV mode asks for 1920x1080, 1280x720 on the small chips (`display_out::choose_mode_for`); pocket-core draws at its window's size each frame.
        // (system, frame, aspect, scale on the panel, on a 1080p TV, on a 4K output)
        let cases = [
            ("GB", (160, 144), 160.0 / 144.0, 7, 7, 15),
            ("GBA", (240, 160), 1.5, 5, 6, 13),
            ("NES", (256, 240), 4.0 / 3.0, 3, 4, 9),
            ("SNES", (256, 224), 4.0 / 3.0, 4, 4, 9),
            ("Mega Drive", (320, 224), 4.0 / 3.0, 4, 4, 9),
            ("PlayStation", (320, 240), 4.0 / 3.0, 3, 4, 9),
            ("PS1 480i, N64 hi-res", (640, 480), 4.0 / 3.0, 1, 2, 4),
        ];
        for (name, (w, h), aspect, panel, tv, uhd) in cases {
            for ((vw, vh), n) in [((1240, 1080), panel), ((1920, 1080), tv), ((3840, 2160), uhd)] {
                let r = dest_rect(Scaling::Native, vw, vh, w, h, aspect);
                assert_eq!((r.h, r.h / h), (h * n, n), "{name} on {vw}x{vh}");
                assert!(r.w <= vw && r.x + r.w <= vw && r.y + r.h <= vh, "{name} on {vw}x{vh}");
            }
        }
        // GBA on a 1080p TV: 1440x960 in the middle.
        assert_eq!(dest_rect(Scaling::Native, 1920, 1080, 240, 160, 1.5), R(240, 60, 1440, 960));
    }

    /// A 720p TV, what the small chips (the Anbernic H700s) ask for (`display_out::tv_lines`): 240-line consoles at 3x
    /// fill the 720 lines, the Game Boy 5x, the GBA 4x, a 480-line picture 1x.
    #[test]
    fn on_a_720p_tv_the_picture_scales_by_whole_numbers() {
        let cases = [
            ("GB", (160, 144), 160.0 / 144.0, 5),
            ("GBA", (240, 160), 1.5, 4),
            ("NES", (256, 240), 4.0 / 3.0, 3),
            ("SNES", (256, 224), 4.0 / 3.0, 3),
            ("Mega Drive", (320, 224), 4.0 / 3.0, 3),
            ("PlayStation", (320, 240), 4.0 / 3.0, 3),
            ("PS1 480i, N64 hi-res", (640, 480), 4.0 / 3.0, 1),
        ];
        for (name, (w, h), aspect, n) in cases {
            let r = dest_rect(Scaling::Native, 1280, 720, w, h, aspect);
            assert_eq!((r.h, r.h / h), (h * n, n), "{name} on 1280x720");
            assert!(r.w <= 1280 && r.x + r.w <= 1280 && r.y + r.h <= 720, "{name} on 1280x720");
        }
        // PlayStation: the whole height, 960 wide in the middle.
        assert_eq!(dest_rect(Scaling::Native, 1280, 720, 320, 240, 4.0 / 3.0), R(160, 0, 960, 720));
    }

    /// The experimental SM8250 siblings (docs/DEVICES.md): the Pocket 5 and Flip 2 at 1920x1080 scale as a 1080p TV
    /// does (320x240 at 4x, as 3x on the Mini V2); the Mini V1's 1280x960 fills the whole screen with 320x240 and
    /// 640x480 games and gives the Game Boy 6x.
    #[test]
    fn on_the_pocket_5_and_the_mini_v1_the_picture_scales_by_whole_numbers() {
        // (system, frame, aspect, scale at 1920x1080, at 1280x960)
        let cases = [
            ("GB", (160, 144), 160.0 / 144.0, 7, 6),
            ("GBA", (240, 160), 1.5, 6, 5),
            ("NES", (256, 240), 4.0 / 3.0, 4, 4),
            ("SNES", (256, 224), 4.0 / 3.0, 4, 4),
            ("PlayStation", (320, 240), 4.0 / 3.0, 4, 4),
            ("PS1 480i, N64 hi-res", (640, 480), 4.0 / 3.0, 2, 2),
            ("PSP", (480, 272), 480.0 / 272.0, 3, 2),
        ];
        for (name, (w, h), aspect, rp5, mini) in cases {
            for ((vw, vh), n) in [((1920, 1080), rp5), ((1280, 960), mini)] {
                let r = dest_rect(Scaling::Native, vw, vh, w, h, aspect);
                assert_eq!((r.h, r.h / h), (h * n, n), "{name} on {vw}x{vh}");
                assert!(r.w <= vw && r.x + r.w <= vw && r.y + r.h <= vh, "{name} on {vw}x{vh}");
            }
        }
        // 320x240 on the Mini V1: the whole screen, nothing left for a frame.
        assert_eq!(dest_rect(Scaling::Native, 1280, 960, 320, 240, 4.0 / 3.0), R(0, 0, 1280, 960));
        // GB on the Pocket 5: 7x in the middle, 400 px either side.
        assert_eq!(dest_rect(Scaling::Native, 1920, 1080, 160, 144, 160.0 / 144.0), R(400, 36, 1120, 1008));
    }

    #[test]
    fn integer_smaller_is_one_whole_step_below_integer() {
        // GBA 5x -> 4x: 960x640, room for a frame on every side.
        assert_eq!(dest_rect(Scaling::IntegerSmaller, 1240, 1080, 240, 160, 1.5), R(140, 220, 960, 640));
        assert_eq!(dest_rect(Scaling::IntegerSmaller, 1240, 1080, 160, 144, 160.0 / 144.0), R(140, 108, 960, 864));
        // SNES 4x -> 3x: the height stays a whole multiple.
        assert_eq!(dest_rect(Scaling::IntegerSmaller, 1240, 1080, 256, 224, 4.0 / 3.0), R(172, 204, 896, 672));
        // NES is 3x at Integer (4x is too wide), so 2x.
        assert_eq!(dest_rect(Scaling::IntegerSmaller, 1240, 1080, 256, 240, 4.0 / 3.0), R(300, 300, 640, 480));
        // Never below 1x, and a picture too big even for 1x is scaled to fit as with Integer.
        for (w, h, a) in [(640, 480, 4.0 / 3.0), (1920, 1080, 16.0 / 9.0)] {
            assert_eq!(dest_rect(Scaling::IntegerSmaller, 1240, 1080, w, h, a), dest_rect(Scaling::Native, 1240, 1080, w, h, a));
        }
        assert_eq!(Scaling::parse("integer-smaller"), Scaling::IntegerSmaller);
    }

    #[test]
    fn every_frame_shows_whenever_the_picture_leaves_room() {
        use FrameMode::*;
        for frame in [Auto, Ambient, Shell, Crt, Arcade, Glow] {
            for (scaling, shows) in [(Scaling::Native, true), (Scaling::IntegerSmaller, true), (Scaling::Aspect, true), (Scaling::Fullscreen, false)] {
                let s = VideoSettings { frame, scaling, ..Default::default() };
                assert_eq!(s.shows_frame(), shows, "{frame:?} {scaling:?}");
            }
        }
        assert!(!VideoSettings { frame: None, ..Default::default() }.shows_frame());
    }

    #[test]
    fn frame_settings_parse_and_pick_the_built_in_style() {
        use crate::bezel::{Cabinet, Colourway, Style};
        let mut m = BTreeMap::new();
        for (k, v) in [("frame", "shell"), ("frame_colour", "atomic-purple"), ("frame_tv", "wood"), ("scaling", "integer-smaller")] {
            m.insert(k.to_string(), v.to_string());
        }
        let mut s = VideoSettings::from_values(&m);
        assert_eq!((s.frame, s.frame_colour, s.frame_tv, s.scaling), (FrameMode::Shell, Colourway::AtomicPurple, Cabinet::Wood, Scaling::IntegerSmaller));
        assert_eq!(s.fixed_style("gba"), Some(Style::Shell(Colourway::AtomicPurple)));
        assert!(s.set("frame", "crt") && s.fixed_style("snes") == Some(Style::Crt(Cabinet::Wood)));
        assert!(s.set("frame", "glow") && s.fixed_style("gbc") == Some(Style::Glow(0x2e8c9a)), "the shelf's stripe colour");
        assert!(s.set("frame", "arcade") && s.fixed_style("nes") == Some(Style::Arcade));
        for (v, mode) in [("auto", FrameMode::Auto), ("ambient", FrameMode::Ambient), ("none", FrameMode::None), ("bogus", FrameMode::None)] {
            assert!(s.set("frame", v));
            assert_eq!((s.frame, s.fixed_style("gba")), (mode, None));
        }
        assert!(!s.set("hk_save", "on"), "not a Picture setting");
        use crate::bezel::{BrickColour, ClamFinish, SlimFinish};
        for (k, v) in [("frame_brick", "yellow"), ("frame_pocket", "clear"), ("frame_clamshell", "cobalt")] {
            assert!(s.set(k, v), "{k}");
        }
        for (v, style) in [
            ("brick", Style::Brick(BrickColour::Yellow)),
            ("pocket", Style::PocketSlim(SlimFinish::Clear)),
            ("clamshell", Style::Clamshell(ClamFinish::Cobalt)),
            ("wide", Style::Wide),
            ("twin", Style::Twin),
            ("gloss", Style::Gloss),
            ("studio", Style::Studio),
            ("portable-tv", Style::PortableTv),
            ("woodgrain", Style::Woodgrain),
        ] {
            assert!(s.set("frame", v));
            assert_eq!(s.fixed_style("gb"), Some(style), "{v}");
        }
        // A settings file from before these frames: the finishes take their first value.
        let old = VideoSettings::from_values(&[("frame".to_string(), "brick".to_string())].into_iter().collect());
        assert_eq!(old.fixed_style("gb"), Some(Style::Brick(BrickColour::Grey)));
        assert_eq!((Colourway::parse("x"), Cabinet::parse("x")), (Colourway::Grey, Cabinet::Plastic));
    }

    /// What the renderer does for a frame: its shape turned (`turned_shape`), then scaled.
    fn turned_rect(scaling: Scaling, fw: u32, fh: u32, aspect: f32, core: u32, user: Orientation) -> Rect {
        let (w, h, a) = turned_shape(fw, fh, aspect, core, user.turns());
        dest_rect(scaling, 1240, 1080, w, h, a)
    }

    #[test]
    fn orientation_parses_and_turns_the_picture_against_the_pocket() {
        let parsed = ["left", "right", "", "up"].map(Orientation::parse);
        assert_eq!(parsed, [Orientation::Left, Orientation::Right, Orientation::Normal, Orientation::Normal]);
        // Held turned right, the Pocket turns its picture clockwise for the player: drawn a quarter counter-clockwise.
        assert_eq!((Orientation::Normal.turns(), Orientation::Right.turns(), Orientation::Left.turns()), (0, 1, 3));
        let mut s = VideoSettings::default();
        assert!(s.set("orientation", "right") && s.orientation == Orientation::Right);
        let m: BTreeMap<String, String> = [("orientation".to_string(), "left".to_string())].into_iter().collect();
        assert_eq!(VideoSettings::from_values(&m).orientation, Orientation::Left);
        assert_eq!(VideoSettings::from_values(&BTreeMap::new()).orientation, Orientation::Normal, "a file from before: Normal");
    }

    #[test]
    fn frame_points_follow_the_vertex_shader() {
        // The shader's mapping for the four corners of the rectangle (0..1, y down) at each turn: the frame's top-left
        // texel lands top-left (0), bottom-left (1, a quarter counter-clockwise), bottom-right (2), top-right (3).
        let corner_of_top_left = |turns| [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)].into_iter().find(|&(x, y)| frame_point(turns, x, y) == (0.0, 0.0));
        assert_eq!([0, 1, 2, 3].map(corner_of_top_left), [Some((0.0, 0.0)), Some((0.0, 1.0)), Some((1.0, 1.0)), Some((1.0, 0.0))]);
        assert_eq!(frame_point(1, 0.25, 0.5), (0.5, 0.25));
        assert_eq!(frame_point(5, 0.25, 0.5), frame_point(1, 0.25, 0.5));
        // Each turn undone by its opposite.
        for t in 0..4 {
            let (x, y) = frame_point(t, 0.3, 0.8);
            let back = frame_point((4 - t) % 4, x, y);
            assert!((back.0 - 0.3).abs() < 1e-6 && (back.1 - 0.8).abs() < 1e-6, "{t}: {back:?}");
        }
        let vs = VS.replace(' ', "");
        assert!(vs.contains("if(rot==1)v=vec2(1.0-d.y,d.x);") && vs.contains("elseif(rot==3)v=vec2(d.y,1.0-d.x);"), "the shader still maps as frame_point");
    }

    #[test]
    fn turned_pixels_match_the_frame_points() {
        // 3x2: a b c / d e f. A quarter counter-clockwise: c f / b e / a d.
        let px = ['a', 'b', 'c', 'd', 'e', 'f'];
        assert_eq!(turn_pixels(3, 2, &px, 1), (2, 3, vec!['c', 'f', 'b', 'e', 'a', 'd']));
        assert_eq!(turn_pixels(3, 2, &px, 3), (2, 3, vec!['d', 'a', 'e', 'b', 'f', 'c']));
        assert_eq!(turn_pixels(3, 2, &px, 2), (3, 2, vec!['f', 'e', 'd', 'c', 'b', 'a']));
        assert_eq!(turn_pixels(3, 2, &px, 0).2, px);
    }

    #[test]
    fn a_turned_vertical_game_scales_by_whole_numbers_and_gets_much_larger() {
        // A vertical game delivered upright, 224x288 in 3:4: Normal is 3x (864 tall, 648 wide); turned, its 224
        // columns run down the panel at 4x: 896 tall and 1195 wide, nearly twice the area.
        let normal = turned_rect(Scaling::Native, 224, 288, 0.75, 0, Orientation::Normal);
        assert_eq!(normal, R(296, 108, 648, 864));
        for o in [Orientation::Left, Orientation::Right] {
            let r = turned_rect(Scaling::Native, 224, 288, 0.75, 0, o);
            assert_eq!(r, R(22, 92, 1195, 896), "{o:?}");
            assert!(r.w * r.h > normal.w * normal.h * 19 / 10, "nearly twice the area");
            assert_eq!(r.h % 224, 0, "whole multiples of the frame's columns");
            let smaller = turned_rect(Scaling::IntegerSmaller, 224, 288, 0.75, 0, o);
            assert_eq!((smaller.w, smaller.h), (896, 672), "one whole step down: 3x");
        }
        // 224x256 at square pixels: 4x either way, but turned both sides are whole multiples and it is wider.
        assert_eq!(turned_rect(Scaling::Native, 224, 256, 0.0, 0, Orientation::Normal), R(172, 28, 896, 1024));
        assert_eq!(turned_rect(Scaling::Native, 224, 256, 0.0, 0, Orientation::Right), R(108, 92, 1024, 896));
        // Aspect: as large as fits in the turned shape (the game's 3:4 lying down is 4:3).
        let r = turned_rect(Scaling::Aspect, 224, 288, 0.75, 0, Orientation::Left);
        assert_eq!((r.w, r.h), (1240, 930));
        // Fullscreen fills the panel whatever the turn.
        assert_eq!(turned_rect(Scaling::Fullscreen, 224, 288, 0.75, 0, Orientation::Right), R(0, 0, 1240, 1080));
    }

    #[test]
    fn a_turned_handheld_picture_is_its_shape_lying_down() {
        // Game Boy 160x144 turned: 144 wide, 160 tall, 6x (960 tall) in its own aspect turned (0.9).
        let r = turned_rect(Scaling::Native, 160, 144, 160.0 / 144.0, 0, Orientation::Right);
        assert_eq!((r.w, r.h), (864, 960));
        // A WonderSwan game (224x144) held upright: the frame stands 144 wide, 224 tall: 4x, 576x896.
        let r = turned_rect(Scaling::Native, 224, 144, 14.0 / 9.0, 0, Orientation::Left);
        assert_eq!((r.w, r.h), (576, 896));
    }

    #[test]
    fn a_cores_own_turn_keeps_the_aspect_it_gives_for_the_upright_picture() {
        // FBNeo's vertical games: the frame as the board draws it, 288x224 lying down, turned by SET_ROTATION, with
        // the aspect of the picture seen upright (3:4). Drawn as the same 224x288 picture as one delivered upright.
        let core_turned = turned_rect(Scaling::Native, 288, 224, 0.75, 1, Orientation::Normal);
        assert_eq!(core_turned, turned_rect(Scaling::Native, 224, 288, 0.75, 0, Orientation::Normal));
        assert_eq!(turned_shape(288, 224, 0.75, 1, 0), (224, 288, 0.75));
        assert_eq!(turned_shape(288, 224, 0.75, 3, 0), (224, 288, 0.75));
        // Beetle WonderSwan's portrait mode (SET_ROTATION 1, aspect 9:14): upright on the panel, 4x tall.
        assert_eq!(turned_rect(Scaling::Native, 224, 144, 9.0 / 14.0, 1, Orientation::Normal), R(332, 92, 576, 896));
        // Held turned on top of it (Turned left undoes the core's quarter turn): the frame lies as it is, its aspect
        // turned with the Pocket, so the picture is the large one, 5x: 1120x720 instead of 576x896.
        let r = turned_rect(Scaling::Native, 224, 144, 9.0 / 14.0, 1, Orientation::Left);
        let (w, h, a) = turned_shape(224, 144, 9.0 / 14.0, 1, 3);
        assert!((w, h) == (224, 144) && (a - 14.0 / 9.0).abs() < 1e-5, "{w}x{h} {a}");
        assert_eq!(r, R(60, 180, 1120, 720));
        // The frame's own shape (aspect 0) follows the turned sides.
        assert_eq!(turned_shape(320, 240, 0.0, 1, 0), (240, 320, 0.0));
        assert_eq!(turned_shape(320, 240, 0.0, 1, 1), (320, 240, 0.0));
        assert_eq!(turned_shape(320, 240, 4.0 / 3.0, 2, 2), (320, 240, 4.0 / 3.0), "upside down twice is upright");
    }

    #[test]
    fn turned_pictures_keep_only_frames_without_an_up_and_down() {
        for (frame, shows) in [(FrameMode::Ambient, true), (FrameMode::Glow, true), (FrameMode::Auto, false), (FrameMode::Shell, false), (FrameMode::Arcade, false)] {
            let s = VideoSettings { frame, orientation: Orientation::Left, ..Default::default() };
            assert_eq!(s.shows_frame(), shows, "{frame:?}");
            assert!(VideoSettings { orientation: Orientation::Normal, ..s }.shows_frame(), "{frame:?} upright");
        }
    }

    #[test]
    fn aspect_fills_the_limiting_side() {
        // Game Boy (1.111) is narrower than the screen (1.148), so the height limits.
        assert_eq!(dest_rect(Scaling::Aspect, 1240, 1080, 160, 144, 160.0 / 144.0), R(20, 0, 1200, 1080));
        // 16:9 is wider than the screen, so the width limits.
        assert_eq!(dest_rect(Scaling::Aspect, 1240, 1080, 320, 180, 16.0 / 9.0), R(0, 191, 1240, 698));
    }

    #[test]
    fn aspect_zero_uses_the_frame_shape() {
        assert_eq!(dest_rect(Scaling::Aspect, 1240, 1080, 160, 144, 0.0), dest_rect(Scaling::Aspect, 1240, 1080, 160, 144, 160.0 / 144.0));
        assert_eq!(dest_rect(Scaling::Native, 1240, 1080, 160, 144, -1.0), R(60, 36, 1120, 1008));
    }

    #[test]
    fn fullscreen_fills_the_viewport() {
        assert_eq!(dest_rect(Scaling::Fullscreen, 1240, 1080, 160, 144, 160.0 / 144.0), R(0, 0, 1240, 1080));
    }

    #[test]
    fn tiny_or_degenerate_viewports_do_not_panic() {
        for s in [Scaling::Native, Scaling::IntegerSmaller, Scaling::Aspect, Scaling::Fullscreen] {
            let r = dest_rect(s, 0, 0, 160, 144, 1.1);
            assert!(r.w >= 1 && r.h >= 1);
            let r = dest_rect(s, 100, 50, 160, 144, 1.1);
            assert!(r.x + r.w <= 100 && r.y + r.h <= 50, "{s:?} {r:?}");
        }
    }

    #[test]
    fn settings_parse_values_and_default_unknown() {
        let mut m = BTreeMap::new();
        assert_eq!(VideoSettings::from_values(&m), VideoSettings::default());
        for (k, v) in [("scaling", "aspect-screen"), ("sharpness", "crisp"), ("effect", "crt")] {
            m.insert(k.to_string(), v.to_string());
        }
        let s = VideoSettings::from_values(&m);
        assert_eq!((s.scaling, s.sharpness, s.effect), (Scaling::Fullscreen, Sharpness::Crisp, Effect::Crt), "aspect-screen reads as Fullscreen");
        for (k, v) in [("scaling", "bogus"), ("sharpness", ""), ("effect", "CRT")] {
            m.insert(k.to_string(), v.to_string());
        }
        assert_eq!(VideoSettings::from_values(&m), VideoSettings::default());
        assert_eq!(
            (Scaling::parse("aspect"), Scaling::parse("fullscreen"), Sharpness::parse("soft"), Effect::parse("grid"), Effect::parse("scanlines"), Effect::parse("trinitron")),
            (Scaling::Aspect, Scaling::Fullscreen, Sharpness::Soft, Effect::Grid, Effect::Scanlines, Effect::Trinitron)
        );
    }

    #[test]
    fn settings_load_game_file_over_console_file() {
        let dir = TestDir::new("video");
        let rom = Path::new("/roms/gb/Tetris.gb");
        std::fs::create_dir_all(dir.join("game-settings/gb")).unwrap();
        std::fs::write(dir.join("game-settings/gb.json"), r#"{"scaling":"aspect","effect":"grid"}"#).unwrap();
        let s = VideoSettings::load(&dir, "gb", rom);
        assert_eq!((s.scaling, s.effect), (Scaling::Aspect, Effect::Grid));
        std::fs::write(dir.join("game-settings/gb/Tetris.json"), r#"{"sharpness":"soft"}"#).unwrap();
        // The game file replaces the console file; unset keys fall back to the defaults (no effect, no frame).
        assert_eq!(VideoSettings::load(&dir, "gb", rom), VideoSettings { sharpness: Sharpness::Soft, ..Default::default() });
        assert_eq!(VideoSettings::load(&dir, "snes", rom), VideoSettings::default(), "no files: a clean picture");
    }

    use crate::video_program::{with_defines, FS, VS};

    #[test]
    fn defines_go_after_the_version_line() {
        let s = with_defines("#version 300 es\nvoid main() {}", "#define A 1\n");
        assert_eq!(s, "#version 300 es\n#define A 1\nvoid main() {}");
        assert!(FS.starts_with("#version 300 es\n") && VS.starts_with("#version 300 es\n"));
    }

    #[test]
    fn desktop_gl_gets_glsl_330_with_defines_kept() {
        let s = desktop_glsl(&with_defines(FS, "#define EFFECT 1\n"));
        assert!(s.starts_with("#version 330 core\n#define EFFECT 1\n"), "{}", &s[..40]);
        assert!(!s.contains("300 es"));
        for src in [VS, crate::bezel::FS, crate::overlay::VS, crate::overlay::FS, crate::ambient::SAMPLE_FS, crate::ambient::BLUR_FS, crate::ambient::SHOW_FS, crate::ambient::BLIT_FS] {
            assert!(desktop_glsl(src).starts_with("#version 330 core\n"));
        }
    }

    #[test]
    fn rgb1555_widens_green_and_honors_the_pitch() {
        // Two pixels per row plus 2 bytes of padding: white, then pure green (5 bits all set).
        let px = |v: u16| v.to_le_bytes();
        let mut data = Vec::new();
        for _ in 0..2 {
            data.extend_from_slice(&px(0x7fff));
            data.extend_from_slice(&px(0x03e0));
            data.extend_from_slice(&[0xaa, 0xaa]);
        }
        let frame = Frame { width: 2, height: 2, pitch: 6, format: PIXEL_0RGB1555, data };
        let out = rgb1555_to_565(&frame);
        assert_eq!(out.len(), 8);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0xffff);
        assert_eq!(u16::from_le_bytes([out[2], out[3]]), 0x07e0);
    }

    #[test]
    fn xrgb_and_rgb565_upload_borrows_caller_pixels_without_copying() {
        let xrgb = vec![0x11u8; 320 * 240 * 4];
        let spec = prepare_upload(320, 240, 320 * 4, PIXEL_XRGB8888, &xrgb);
        assert!(matches!(spec.data, std::borrow::Cow::Borrowed(s) if s.as_ptr() == xrgb.as_ptr()));
        assert_eq!((spec.row_length, spec.alignment, spec.swizzle), (320, 4, 1));

        let rgb565 = vec![0x22u8; 256 * 224 * 2];
        let spec565 = prepare_upload(256, 224, 256 * 2, crate::libretro::PIXEL_RGB565, &rgb565);
        assert!(matches!(spec565.data, std::borrow::Cow::Borrowed(s) if s.as_ptr() == rgb565.as_ptr()));
        assert_eq!((spec565.row_length, spec565.alignment, spec565.swizzle), (256, 2, 0));

        // 0RGB1555 still converts into an owned RGB565 buffer.
        let src1555 = [0xffu8, 0x7f, 0xe0, 0x03];
        let spec1555 = prepare_upload(2, 1, 4, PIXEL_0RGB1555, &src1555);
        assert!(matches!(spec1555.data, std::borrow::Cow::Owned(_)));
        assert_eq!(u16::from_le_bytes([spec1555.data[0], spec1555.data[1]]), 0xffff);
        assert_eq!(u16::from_le_bytes([spec1555.data[2], spec1555.data[3]]), 0x07e0);
    }
}
