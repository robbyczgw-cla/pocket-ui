//! GLES compositor for the Android player; native game pixels and a separately cached touch overlay.
use glow::HasContext;
use pocket_ui::{
    image::Image,
    libretro::{Frame, PIXEL_0RGB1555, PIXEL_XRGB8888},
    touch::Area,
};
use std::time::{Duration, Instant};
#[cfg(target_os = "android")]
#[link(name = "EGL")]
extern "C" { fn eglGetProcAddress(name: *const std::ffi::c_char) -> *const std::ffi::c_void; }
#[derive(Clone, Copy)]
#[cfg_attr(test, allow(dead_code))]
pub(super) enum GamePicture<'a> {
    Software(&'a Image),
    /// Raw libretro frame uploaded directly as RGB565 or RGBA8 (zero per-frame RGB/Image copies) only when `seq` changes.
    Raw { frame: &'a Frame, seq: u64 },
    Shared { texture: glow::Texture, size: (u32, u32), texture_size: (u32, u32), bottom_left: bool },
}

impl GamePicture<'_> {
    fn size(self) -> (u32, u32) {
        match self {
            Self::Software(image) => (image.w, image.h),
            Self::Raw { frame, .. } => (frame.width, frame.height),
            Self::Shared { size, .. } => size,
        }
    }
}

pub(super) struct Graphics {
    gl: glow::Context,
    program: glow::Program,
    solid_program: glow::Program,
    overlay_loc: Option<glow::UniformLocation>,
    tint_loc: Option<glow::UniformLocation>,
    texture: glow::Texture,
    vao: glow::VertexArray,
    size: (i32, i32),
    /// Current `TEXTURE_MIN_FILTER`/`TEXTURE_MAG_FILTER` on `self.texture` (`overlay_filter`).
    overlay_filter: u32,
    /// Double-buffered game textures so uploading a fresh frame never stalls Mali on the previous frame's sample.
    game_textures: [glow::Texture; 2],
    game_sizes: [(i32, i32, u32); 2],
    game_slot: usize,
    game_seq: u64,
    game_bgr: bool,
    rgb565_scratch: Vec<u8>,
    /// Idle (non-CPU) time spent blocked inside `glClear` on the last frame (Mali deferred `dequeueBuffer` vsync wait).
    last_clear_idle: Duration,
    // 0xRRGGBB behind the picture and in the system-bar insets: the touch pause sheet's page colour, else black.
    pub(super) backdrop: u32,
    /// The Look as Linux's shader variant (`pause_options::look_variant`): the picture pass is pocket-core's
    /// (`video_program`, `shaders/video.frag`), not a shader of the player's own.
    pub(super) variant: pocket_ui::video_program::Variant,
    /// Active Pixel Transparency strength preset (`pt_strength`).
    pub(super) pt_strength: pocket_ui::picture_fx::PtStrength,
    /// The console (its native lines for a 3D core's scanlines, `picture_fx::crt_lines`), the active core id (for
    /// `ds_dual::stacked_for`), and whether the picture comes from a 3D core rendering above them.
    pub(super) system: String,
    pub(super) core: String,
    pub(super) upscaled_3d: bool,
    picture_programs: pocket_ui::video_program::Programs,
    /// The game textures' filters as last set, and whether each slot changed since its mipmaps were made (`prepare_texture`).
    game_filters: [Option<(u32, u32)>; 2],
    game_mips_dirty: [bool; 2],
    shared_sampler: Option<glow::Sampler>,
    shared_filters: Option<(u32, u32)>,
    shared_mips_dirty: bool,
    // Linux's screen frames (`bezel::Layer`): the same frame code and the same GL layer behind the picture.
    frame: pocket_ui::bezel::Layer,
    // What the frame layer last reported (drawn or not yet), so a change is logged once: a frame that never shows must be findable.
    frame_state: Option<bool>,
    /// A DS game split over two displays (`pocket_ui::ds_dual`): the half of the stacked frame the main display shows in
    /// the picture's rectangle. None: the whole picture.
    pub(super) crop: Option<pocket_ui::ds_dual::Half>,
    /// The game's picture as last drawn, for the second display (`draw_lower`).
    last: Option<Drawn>,
    /// True when the GL thread is tearing down without a current EGL context (activity paused/replaced):
    /// skip `glDelete*` calls in `Drop` because the EGL context itself is being discarded.
    gl_detached: bool,
}

/// The game's picture as `draw_picture` last drew it: its texture and how it is sampled.
#[derive(Clone, Copy)]
struct Drawn {
    texture: glow::Texture,
    shared: bool,
    size: (f32, f32),
    bgr: bool,
    flip_y: bool,
    active_uv: (f32, f32),
    lines: f32,
    pt: pocket_ui::picture_fx::PtProfile,
    pt_strength: pocket_ui::picture_fx::PtStrength,
    variant: pocket_ui::video_program::Variant,
}
impl Graphics {
    #[cfg(target_os = "android")]
    pub(super) fn new(shared: bool) -> Result<Self, String> {
        let gl = unsafe { glow::Context::from_loader_function_cstr(|name| eglGetProcAddress(name.as_ptr())) };
        Self::init(gl, shared)
    }
    #[cfg(test)]
    pub(super) fn from_context(gl: glow::Context) -> Result<Self, String> {
        Self::init(gl, true)
    }
    // Takes ownership of the frontend's current context.
    fn init(gl: glow::Context, shared: bool) -> Result<Self, String> {
        let program_cache = pocket_ui::video_program::ProgramCache::for_context(&gl);
        let program = program_cache.compile_or_load(
            &gl,
            "#version 300 es\nout vec2 uv;void main(){vec2 p=vec2(float((gl_VertexID<<1)&2),float(gl_VertexID&2));uv=vec2(p.x,1.0-p.y);gl_Position=vec4(p*2.0-1.0,0.0,1.0);}",
            "#version 300 es\nprecision mediump float;in vec2 uv;uniform sampler2D image;uniform bool overlay;out vec4 color;void main(){vec4 t=texture(image,uv);vec3 c=t.bgr;float a=overlay?(t.a>0.0?t.a:float(any(notEqual(c,vec3(0.0))))):1.0;color=vec4(c,a);}",
        )?;
        let solid_program = program_cache.compile_or_load(
            &gl,
            "#version 300 es\nvoid main(){vec2 p=vec2(float((gl_VertexID<<1)&2),float(gl_VertexID&2));gl_Position=vec4(p*2.0-1.0,0.0,1.0);}",
            "#version 300 es\nprecision mediump float;uniform vec4 tint;out vec4 color;void main(){color=tint;}",
        )?;
        unsafe {
            let overlay_loc = gl.get_uniform_location(program, "overlay");
            let tint_loc = gl.get_uniform_location(solid_program, "tint");
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let mut game_textures = Vec::with_capacity(2);
            for _ in 0..2 {
                let t = gl.create_texture()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
                game_textures.push(t);
            }
            let game_textures = [game_textures[0], game_textures[1]];
            let shared_sampler = shared.then(|| gl.create_sampler().ok()).flatten();
            if let Some(sampler) = shared_sampler {
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            }
            let picture_programs = pocket_ui::video_program::Programs::new_with_cache(&gl, program_cache)?;
            let vao = gl.create_vertex_array()?;
            #[cfg(target_os = "android")]
            log::info!(
                "player EGL: {} / {}",
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION)
            );
            Ok(Self {
                gl,
                program,
                solid_program,
                overlay_loc,
                tint_loc,
                texture,
                vao,
                size: (0, 0),
                overlay_filter: glow::NEAREST,
                game_textures,
                game_sizes: [(0, 0, u32::MAX); 2],
                game_slot: 0,
                game_seq: 0,
                game_bgr: true,
                rgb565_scratch: Vec::new(),
                last_clear_idle: Duration::ZERO,
                backdrop: 0,
                variant: pocket_ui::video_program::PLAIN,
                pt_strength: pocket_ui::picture_fx::PtStrength::Authentic,
                system: String::new(),
                core: String::new(),
                upscaled_3d: false,
                picture_programs,
                game_filters: [None; 2],
                game_mips_dirty: [true; 2],
                shared_sampler,
                shared_filters: None,
                shared_mips_dirty: true,
                frame_state: None,
                crop: None,
                last: None,
                gl_detached: false,
                frame: {
                    // A frame that is not ready is drawn on a thread: the picture never waits for it (`Layer::set_async`).
                    let mut layer = pocket_ui::bezel::Layer::new();
                    layer.set_async(true);
                    layer
                },
            })
        }
    }
    /// Marks this compositor as detached from a current EGL context so `Drop` skips GL object deletes.
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn detach_without_context(&mut self) {
        self.gl_detached = true;
    }
    /// A state was saved: the frame's power light flashes (frames without a light ignore it).
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn flash_frame_light(&mut self) {
        self.frame.flash_light();
    }
    /// Whether a frame still to be drawn is drawn on a thread (the player) or waited for (tests that compare it).
    #[cfg(test)]
    pub(super) fn frame_in_background(&mut self, on: bool) {
        self.frame.set_async(on);
    }
    /// Hands what is drawn so far to the GPU, without waiting for it.
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn flush(&self) {
        // SAFETY: glFlush has no arguments and no other effect; the window's context is current on this thread.
        unsafe { self.gl.flush() };
    }
    /// Non-CPU idle time blocked inside `glClear` on the last `present_frame` (e.g. Mali deferred `dequeueBuffer` wait).
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn last_clear_idle(&self) -> Duration {
        self.last_clear_idle
    }

    unsafe fn upload_raw(
        gl: &glow::Context,
        frame: &Frame,
        previous: &mut (i32, i32, u32),
        scratch: &mut Vec<u8>,
    ) -> bool {
        let (w, h) = (frame.width as i32, frame.height as i32);
        if w <= 0 || h <= 0 {
            return false;
        }
        let (bpp, internal, format, kind, bgr) = match frame.format {
            PIXEL_XRGB8888 => (4usize, glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, true),
            _ => (2usize, glow::RGB565, glow::RGB, glow::UNSIGNED_SHORT_5_6_5, false),
        };
        let (data, row_len): (&[u8], i32) = if frame.format == PIXEL_0RGB1555 {
            let row_bytes = frame.width as usize * 2;
            scratch.clear();
            scratch.resize(row_bytes * frame.height as usize, 0);
            let copy_bytes = row_bytes.min(frame.pitch) & !1;
            for y in 0..frame.height as usize {
                let start = y * frame.pitch;
                let avail = frame.data.len().saturating_sub(start).min(copy_bytes) & !1;
                if avail == 0 {
                    continue;
                }
                let dst = &mut scratch[y * row_bytes..y * row_bytes + avail];
                for (d, px) in dst.chunks_exact_mut(2).zip(frame.data[start..start + avail].chunks_exact(2)) {
                    let v = u16::from_le_bytes([px[0], px[1]]);
                    let (r, g, b) = ((v >> 10) & 0x1f, (v >> 5) & 0x1f, v & 0x1f);
                    d.copy_from_slice(&(r << 11 | (g << 1 | g >> 4) << 5 | b).to_le_bytes());
                }
            }
            (scratch.as_slice(), w)
        } else {
            let need = frame.height.saturating_sub(1) as usize * frame.pitch + frame.width as usize * bpp;
            if frame.pitch < frame.width as usize * bpp || frame.pitch % bpp != 0 || frame.data.len() < need {
                // Malformed or unaligned pitch: clamp each row to `pitch.min(row_bytes)` so row `y` never reads into row `y + 1`.
                let row_bytes = frame.width as usize * bpp;
                let copy_bytes = row_bytes.min(frame.pitch);
                scratch.clear();
                scratch.resize(row_bytes * frame.height as usize, 0);
                for y in 0..frame.height as usize {
                    let start = y * frame.pitch;
                    let avail = frame.data.len().saturating_sub(start).min(copy_bytes);
                    if avail > 0 {
                        scratch[y * row_bytes..y * row_bytes + avail].copy_from_slice(&frame.data[start..start + avail]);
                    }
                }
                (scratch.as_slice(), w)
            } else {
                (&frame.data, (frame.pitch / bpp) as i32)
            }
        };
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, if row_len == w { 0 } else { row_len });
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, if bpp == 4 { 4 } else { 2 });
            let key = (w, h, internal);
            if *previous != key {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w, h, 0, format, kind, Some(data));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, pocket_ui::video_program::max_mip_level(h as u32));
                *previous = key;
            } else {
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w, h, format, kind, glow::PixelUnpackData::Slice(data));
            }
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        }
        bgr
    }

    unsafe fn upload(gl: &glow::Context, pixels: &[u32], size: (i32, i32), previous: &mut (i32, i32)) {
        // SAFETY: tightly packed u32 pixels cover exactly this texture; GLES consumes the slice synchronously.
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len() * 4) };
        unsafe {
            if *previous != size {
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    size.0,
                    size.1,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    Some(bytes),
                );
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, pocket_ui::video_program::max_mip_level(size.1.max(1) as u32));
                *previous = size;
            } else {
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    size.0,
                    size.1,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(bytes),
                );
            }
        }
    }
    #[cfg(target_os = "android")]
    pub(super) fn can_sample_shared(&self) -> bool {
        self.shared_sampler.is_some()
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn shared_picture_changed(&mut self) {
        self.shared_mips_dirty = true;
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn present(
        &mut self,
        pixels: &[u32],
        size: (i32, i32),
        view: (i32, i32, i32, i32),
        game: Option<(&Image, Area)>,
        dirty: bool,
        crt: &[pocket_ui::crt_on::Quad],
        frame: Option<&pocket_ui::bezel::Placed>,
        // The size and viewport the picture, its switch-on and its frame are in (`picture::Space`); the overlay is in
        // `size` on `view`.
        picture: ((i32, i32), (i32, i32, i32, i32)),
    ) {
        self.present_frame(pixels, size, view, game.map(|(image, rect)| (GamePicture::Software(image), rect)), if dirty { Upload::All } else { Upload::None }, crt, frame, picture);
    }

    #[allow(clippy::too_many_arguments)]
    /// `upload`: what of the overlay `pixels` changed since the last frame (nothing, everything, or a band of rows).
    pub(super) fn present_frame(
        &mut self,
        pixels: &[u32],
        size: (i32, i32),
        view: (i32, i32, i32, i32),
        game: Option<(GamePicture<'_>, Area)>,
        upload: Upload,
        crt: &[pocket_ui::crt_on::Quad],
        frame: Option<&pocket_ui::bezel::Placed>,
        picture: ((i32, i32), (i32, i32, i32, i32)),
    ) {
        let backdrop = self.backdrop;
        self.draw_picture(backdrop, game, crt, frame, picture);
        if upload == Upload::Empty && game.is_some() {
            return;
        }
        unsafe {
            let gl = &self.gl;
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            let filter = overlay_filter(size, (view.2, view.3));
            if self.overlay_filter != filter {
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter as i32);
                self.overlay_filter = filter;
            }
            match upload {
                Upload::Rows(y0, y1) if self.size == size && 0 <= y0 && y0 < y1 && y1 <= size.1 => {
                    // Only the band of rows the pressed touch controls changed (`Player::pad_changed`).
                    // SAFETY: tightly packed u32 rows y0..y1 of the overlay already uploaded at this size; GLES consumes them at once.
                    let rows = &pixels[(y0 * size.0) as usize..(y1 * size.0) as usize];
                    let bytes = std::slice::from_raw_parts(rows.as_ptr().cast::<u8>(), rows.len() * 4);
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, y0, size.0, y1 - y0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(bytes));
                }
                Upload::None | Upload::Empty if self.size == size => {}
                _ => Self::upload(gl, pixels, size, &mut self.size),
            }
            gl.uniform_1_i32(self.overlay_loc.as_ref(), i32::from(game.is_some()));
            gl.viewport(view.0, view.1, view.2, view.3);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }
    /// The picture as the game shows it: the cleared screen in `backdrop`, the frame around it, the game with its look
    /// (`variant`), the frame's inlay, the switch-on. Returns whether a frame asked for was drawn (one still being made on its
    /// thread is not).
    fn draw_picture(
        &mut self,
        backdrop: u32,
        game: Option<(GamePicture<'_>, Area)>,
        crt: &[pocket_ui::crt_on::Quad],
        frame: Option<&pocket_ui::bezel::Placed>,
        picture: ((i32, i32), (i32, i32, i32, i32)),
    ) -> bool {
        let (pic_size, pic_view) = picture;
        let mut frame_drawn = true;
        unsafe {
            let gl = &self.gl;
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            // The game's texture and pass before anything goes to the screen: a split look does its per-game-pixel
            // part first (`Programs::prepare`).
            let missing_sampler = self.shared_sampler.is_none() && matches!(game, Some((GamePicture::Shared { .. }, _)));
            let staged = 'stage: {
                let Some((image, rect)) = game else { break 'stage None };
                // Compute destination viewport and scale before texture preparation so integer-scale Crisp bypasses to Sharp.
                let (x, y, w, h) = (
                    pic_view.0 + rect.x * pic_view.2 / pic_size.0,
                    pic_view.1 + pic_view.3 - (rect.y + rect.h) * pic_view.3 / pic_size.1,
                    rect.w * pic_view.2 / pic_size.0,
                    rect.h * pic_view.3 / pic_size.1,
                );
                let (iw_u, ih_u) = image.size();
                let crop = self.crop.and_then(|half| pocket_ui::ds_dual::profile_for(&self.core, (iw_u, ih_u)).map(|profile| (profile, half)));
                let (vx, vy, vw, vh) = match crop {
                    Some((profile, half)) => {
                        let v = pocket_ui::ds_dual::stacked_viewport_for(profile, pocket_ui::ds_dual::Rect::new(x, y, w, h), half);
                        (v.x, v.y, v.w, v.h)
                    }
                    None => (x, y, w, h),
                };
                let (iw, ih) = (iw_u.max(1) as f32, ih_u.max(1) as f32);
                let (sx, sy) = (vw as f32 / iw, vh as f32 / ih);
                let mut variant = (pocket_ui::video_program::effective_sharpness(self.variant.0, self.variant.1, sx, sy), self.variant.1, self.variant.2);
                let (bgr, flip_y, active_uv) = match image {
                    GamePicture::Raw { frame, seq } => {
                        if seq != self.game_seq || self.game_sizes[self.game_slot].0 == 0 {
                            self.game_slot ^= 1;
                            let slot = self.game_slot;
                            gl.bind_texture(glow::TEXTURE_2D, Some(self.game_textures[slot]));
                            self.game_bgr = Self::upload_raw(gl, frame, &mut self.game_sizes[slot], &mut self.rgb565_scratch);
                            self.game_seq = seq;
                            self.game_mips_dirty[slot] = true;
                        } else {
                            gl.bind_texture(glow::TEXTURE_2D, Some(self.game_textures[self.game_slot]));
                        }
                        let slot = self.game_slot;
                        pocket_ui::video_program::prepare_texture(gl, variant, &mut self.game_filters[slot], &mut self.game_mips_dirty[slot]);
                        (self.game_bgr, false, (1.0, 1.0))
                    }
                    GamePicture::Software(image) => {
                        self.game_slot ^= 1;
                        let slot = self.game_slot;
                        gl.bind_texture(glow::TEXTURE_2D, Some(self.game_textures[slot]));
                        let mut prev = if self.game_sizes[slot].2 == glow::RGBA8 {
                            (self.game_sizes[slot].0, self.game_sizes[slot].1)
                        } else {
                            (0, 0)
                        };
                        Self::upload(gl, &image.px, (image.w as i32, image.h as i32), &mut prev);
                        self.game_sizes[slot] = (prev.0, prev.1, glow::RGBA8);
                        self.game_seq = 0;
                        self.game_bgr = true;
                        self.game_mips_dirty[slot] = true;
                        pocket_ui::video_program::prepare_texture(gl, variant, &mut self.game_filters[slot], &mut self.game_mips_dirty[slot]);
                        (true, false, (1.0, 1.0))
                    }
                    GamePicture::Shared { texture, size, texture_size, bottom_left } => {
                        let Some(sampler) = self.shared_sampler else { break 'stage None };
                        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                        let mut filters = pocket_ui::video_program::filters(variant);
                        if self.shared_mips_dirty && matches!(filters.1, glow::LINEAR_MIPMAP_NEAREST | glow::LINEAR_MIPMAP_LINEAR) {
                            gl.generate_mipmap(glow::TEXTURE_2D);
                            if gl.get_error() == glow::NO_ERROR {
                                self.shared_mips_dirty = false;
                            } else {
                                variant = (variant.0, pocket_ui::video_program::Effect::None, false);
                                filters = pocket_ui::video_program::filters(variant);
                            }
                        }
                        if self.shared_filters != Some(filters) {
                            gl.sampler_parameter_i32(sampler, glow::TEXTURE_MAG_FILTER, filters.0 as i32);
                            gl.sampler_parameter_i32(sampler, glow::TEXTURE_MIN_FILTER, filters.1 as i32);
                            self.shared_filters = Some(filters);
                        }
                        (false, bottom_left, (
                            size.0 as f32 / texture_size.0 as f32,
                            size.1 as f32 / texture_size.1 as f32,
                        ))
                    }
                };
                let lines = pocket_ui::picture_fx::crt_lines(ih as u32, self.upscaled_3d, pocket_ui::picture_fx::native_lines(&self.system));
                let pt = pocket_ui::picture_fx::pt_profile(&self.system);
                let pt_strength = self.pt_strength;
                let pass = pocket_ui::video_program::Pass { rect: [-1.0, -1.0, 1.0, 1.0], src: (iw, ih), scale: (sx, sy), turns: 0, bgr, lines, pt, pt_strength, tint: [1.0; 3] };
                let shared = matches!(image, GamePicture::Shared { .. });
                let texture = match image {
                    GamePicture::Shared { texture, .. } => texture,
                    _ => self.game_textures[self.game_slot],
                };
                let sampler = self.shared_sampler.filter(|_| shared);
                gl.bind_sampler(0, sampler);
                let prepared = self.picture_programs.prepare(gl, variant, &pass, !shared);
                gl.bind_sampler(0, None);
                let drawn = Drawn { texture, shared, size: (iw, ih), bgr, flip_y, active_uv, lines, pt, pt_strength, variant };
                Some((drawn, pass, prepared, sampler, (x, y, w, h), (vx, vy, vw, vh), crop.is_some()))
            };
            let channel = |shift: u32| ((backdrop >> shift) & 0xff) as f32 / 255.0;
            gl.clear_color(channel(16), channel(8), channel(0), 1.0);
            let clear_wall0 = Instant::now();
            let clear_cpu0 = pocket_ui::run_ahead::thread_cpu_ms();
            gl.clear(glow::COLOR_BUFFER_BIT);
            let clear_wall = clear_wall0.elapsed();
            let clear_cpu = Duration::from_secs_f64((pocket_ui::run_ahead::thread_cpu_ms() - clear_cpu0).max(0.0) / 1000.0);
            self.last_clear_idle = clear_wall.saturating_sub(clear_cpu);
            // The frame first, on the cleared screen: it draws only the bands around the picture, never a pixel of it, and
            // never outside its room, which lies inside `view` (the system bars' insets stay clear).
            if let Some(f) = frame {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                let (x, y, w, h) = f.room;
                gl.viewport(pic_view.0 + x, pic_view.1 + y, w as i32, h as i32);
                self.frame.set_origin(pic_view.0 + x, pic_view.1 + y);
                let drawn = self.frame.draw(gl, w, h, f.hole, f.px, Some(f.style));
                frame_drawn = drawn;
                if self.frame_state != Some(drawn) {
                    self.frame_state = Some(drawn);
                    #[cfg(target_os = "android")]
                    log::info!("player frame: drawn={drawn} style={:?} room={:?} hole={:?} px={:.2} gl_error={:#x} shader_error={:?}", f.style, f.room, f.hole, f.px, gl.get_error(), self.frame.shader_error);
                }
                gl.active_texture(glow::TEXTURE0);
            }
            if missing_sampler {
                return frame_drawn;
            }
            if let Some((drawn, pass, prepared, sampler, (x, y, w, h), (vx, vy, vw, vh), cropped)) = staged {
                // Opaque game picture: disabling blend avoids tile-buffer readback on Mali GPUs.
                gl.disable(glow::BLEND);
                gl.bind_texture(glow::TEXTURE_2D, Some(drawn.texture));
                if sampler.is_some() {
                    gl.bind_sampler(0, sampler);
                }
                if cropped {
                    gl.enable(glow::SCISSOR_TEST);
                    gl.scissor(x, y, w, h);
                }
                gl.viewport(vx, vy, vw, vh);
                self.picture_programs.draw(gl, drawn.variant, prepared, &pass, drawn.flip_y, drawn.active_uv);
                if cropped {
                    gl.disable(glow::SCISSOR_TEST);
                }
                self.last = Some(drawn);
                if sampler.is_some() {
                    gl.bind_sampler(0, None);
                }
            }
            // A frame's inlay (the DS frame's hinge in the gap between its screens) goes over the picture, as on Linux.
            if let Some(f) = frame {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                let (x, y, w, h) = f.room;
                gl.viewport(pic_view.0 + x, pic_view.1 + y, w as i32, h as i32);
                self.frame.draw_inlay(gl, w, h, f.hole);
            }
            // Shared CRT geometry over the game only; GPU quads keep the normal native-size upload path.
            if !crt.is_empty() {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.use_program(Some(self.solid_program));
                for quad in crt {
                    let (x, y, w, h) = quad.rect;
                    let (sx, sy) = (pic_view.2 as f32 / pic_size.0 as f32, pic_view.3 as f32 / pic_size.1 as f32);
                    let x0 = (x * sx).floor() as i32;
                    let x1 = ((x + w) * sx).ceil() as i32;
                    let y0 = (y * sy).floor() as i32;
                    let y1 = ((y + h) * sy).ceil() as i32;
                    gl.viewport(pic_view.0 + x0, pic_view.1 + pic_view.3 - y1, x1 - x0, y1 - y0);
                    let [r, g, b] = quad.rgb_f32();
                    gl.uniform_4_f32(self.tint_loc.as_ref(), r, g, b, quad.alpha);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
        }
        frame_drawn
    }
    pub(super) fn has_last(&self) -> bool {
        self.last.is_some()
    }

    /// The second display of a DS game split over two (`pocket_ui::ds_dual`), with its surface current: black, and `half`
    /// of the game's picture as last drawn, as large as it fits and centred. None, or a picture that isn't the two screens
    /// stacked (yet): black only.
    pub(super) fn draw_lower(&mut self, surface: (i32, i32), half: Option<pocket_ui::ds_dual::Half>) {
        unsafe {
            let gl = &self.gl;
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, surface.0, surface.1);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            let (Some(half), Some(last)) = (half, self.last) else { return };
            let frame = (last.size.0 as u32, last.size.1 as u32);
            let Some(profile) = pocket_ui::ds_dual::profile_for(&self.core, frame) else {
                return;
            };
            let rect = pocket_ui::ds_dual::fit(surface, pocket_ui::ds_dual::screen_size(frame, half)).gl(surface.1);
            let v = pocket_ui::ds_dual::stacked_viewport_for(profile, rect, half);
            gl.disable(glow::BLEND);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(rect.x, rect.y, rect.w, rect.h);
            gl.viewport(v.x, v.y, v.w, v.h);
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(last.texture));
            let sampler = self.shared_sampler.filter(|_| last.shared);
            if sampler.is_some() {
                gl.bind_sampler(0, sampler);
            }
            let (iw, ih) = last.size;
            let pass = pocket_ui::video_program::Pass { rect: [-1.0, -1.0, 1.0, 1.0], src: (iw, ih), scale: (v.w as f32 / iw, v.h as f32 / ih), turns: 0, bgr: last.bgr, lines: last.lines, pt: last.pt, pt_strength: last.pt_strength, tint: [1.0; 3] };
            self.picture_programs.get(gl, last.variant).draw_region(gl, &pass, last.flip_y, last.active_uv);
            if sampler.is_some() {
                gl.bind_sampler(0, None);
            }
            gl.disable(glow::SCISSOR_TEST);
        }
    }
    /// The Picture page's live preview (Linux: pocket-core's `preview`, `preview::from_screen`): the game drawn as it is
    /// played with the Picture choices as they are now (`variant`, `frame`, the place in `picture`, and `crop` when a
    /// dual-screen split is active), offscreen at the window's size, read back as RGBA rows top to bottom of the `view`
    /// (the window less the system bars). None when GLES can't make the offscreen picture; the bool says whether a frame
    /// asked for was drawn (one still being made on its thread is not yet: ask again).
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn render_preview(
        &mut self,
        window: (i32, i32),
        view: (i32, i32, i32, i32),
        game: (&Image, Area),
        frame: Option<&pocket_ui::bezel::Placed>,
        picture: ((i32, i32), (i32, i32, i32, i32)),
        crop: Option<pocket_ui::ds_dual::Half>,
    ) -> Option<(Vec<u8>, bool)> {
        let (ww, wh) = (window.0.max(1), window.1.max(1));
        let (vx, vy, vw, vh) = view;
        if vw <= 0 || vh <= 0 {
            return None;
        }
        unsafe {
            let fbo = self.gl.create_framebuffer().ok()?;
            let Ok(target) = self.gl.create_texture() else {
                self.gl.delete_framebuffer(fbo);
                return None;
            };
            self.gl.bind_texture(glow::TEXTURE_2D, Some(target));
            self.gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, ww, wh, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(target), 0);
            let complete = self.gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            let mut out = None;
            if complete {
                // Match what the main display shows in play: cropped to the active half while a dual-screen split is active.
                self.gl.disable(glow::SCISSOR_TEST);
                self.gl.viewport(0, 0, ww, wh);
                let prev_crop = self.crop;
                let last = self.last;
                self.crop = crop;
                let drawn = self.draw_picture(0, Some((GamePicture::Software(game.0), game.1)), &[], frame, picture);
                (self.crop, self.last) = (prev_crop, last);
                let mut rgba = vec![0u8; (vw * vh * 4) as usize];
                self.gl.read_pixels(vx, vy, vw, vh, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut rgba));
                // GL's rows go bottom to top; the preview's top to bottom.
                let row = (vw * 4) as usize;
                let flipped: Vec<u8> = rgba.chunks_exact(row).rev().flatten().copied().collect();
                out = Some((flipped, drawn));
            }
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.delete_framebuffer(fbo);
            self.gl.delete_texture(target);
            out
        }
    }
}
impl Drop for Graphics {
    fn drop(&mut self) {
        if self.gl_detached {
            return;
        }
        unsafe {
            self.gl.delete_texture(self.texture);
            for t in self.game_textures {
                self.gl.delete_texture(t);
            }
            if let Some(sampler) = self.shared_sampler { self.gl.delete_sampler(sampler); }
            self.gl.delete_program(self.program);
            self.gl.delete_program(self.solid_program);
            self.picture_programs.delete(&self.gl);
            self.gl.delete_vertex_array(self.vao);
        }
    }
}

/// What of the overlay goes to the GPU again for a frame (`present_frame`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Upload {
    /// The overlay has no visible content: skip both upload and the full-screen blended draw call.
    Empty,
    /// The cached overlay as it is.
    None,
    All,
    /// Rows `y0..y1` (pressed touch controls changed, nothing else).
    Rows(i32, i32),
}

/// Texture filter for the overlay texture (`size`) drawn into `view_size`:
/// - Exact 1:1 (including 2:1 native `Canvas::screen` pause menus) and exact integer upscales keep `GL_NEAREST` so
///   every pixel lands cleanly on whole physical pixels.
/// - Any downscale (e.g. 1440x1440 -> 720x720) or fractional scale (e.g. density-scaled touch overlays or non-integer
///   ratios) uses `GL_LINEAR` so `GL_NEAREST` never drops rows/columns or mangles thin strokes.
pub(super) fn overlay_filter(size: (i32, i32), view_size: (i32, i32)) -> u32 {
    let exact_integer_upscale = size.0 > 0
        && size.1 > 0
        && view_size.0 >= size.0
        && view_size.1 >= size.1
        && view_size.0 % size.0 == 0
        && view_size.1 % size.1 == 0;
    if exact_integer_upscale {
        glow::NEAREST
    } else {
        glow::LINEAR
    }
}
