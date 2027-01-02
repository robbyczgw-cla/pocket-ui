//! A film on Android's screen: the decoder's picture into a texture of our own, the look over it with the same shader as a
//! game's, and the subtitles and the page on top in the screen's own pixels. One thread, one context (`MediaSurface.java`).
//!
//! The decoder's texture is of a kind only a plain copy can read, and it comes with a matrix that turns and crops it. Both
//! are dealt with once, in [`Screen::film`]; everything after it works on an ordinary picture that stands upright.

use glow::HasContext;
use pocket_ui::pocket_media::desk::Look;
use pocket_ui::video_basics::{dest_rect, Rect, Scaling};
use pocket_ui::video_program::{prepare_texture, Effect, Pass, Programs, Sharpness, Variant};
use std::num::NonZeroU32;

const OES: u32 = 0x8D65;
/// The copy's longest side.
const MAX_SIDE: u32 = 1920;

/// Where the film stands: the whole picture's place, and the part of the screen it may be seen in. From the lower left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placed {
    pub full: (i32, i32, i32, i32),
    pub clip: (i32, i32, i32, i32),
}

/// `film` on a screen of `view`. A cut takes the middle: the sides of a wide film, or the bars above and below one that was
/// put into a 4:3 picture. A film it doesn't fit is shown whole.
pub(super) fn place(look: Look, film: (u32, u32), view: (u32, u32)) -> Placed {
    let aspect = film.0.max(1) as f32 / film.1.max(1) as f32;
    let (wide, tall) = match look {
        Look::Cut43 if aspect > 1.36 => (4.0 / 3.0 / aspect, 1.0),
        Look::Tv43 if (1.2..1.5).contains(&aspect) => (1.0, aspect * 9.0 / 16.0),
        _ => (1.0, 1.0),
    };
    let seen = dest_rect(Scaling::Aspect, view.0, view.1, film.0, film.1, aspect * wide / tall);
    let (w, h) = ((seen.w as f32 / wide).round() as i32, (seen.h as f32 / tall).round() as i32);
    let (x, y) = (seen.x as i32, view.1 as i32 - (seen.y + seen.h) as i32);
    Placed { full: (x - (w - seen.w as i32) / 2, y - (h - seen.h as i32) / 2, w, h), clip: (x, y, seen.w as i32, seen.h as i32) }
}

/// The copy's size for a film on this screen: no larger than the film, and enough for the screen to halve it cleanly.
fn copy_size(film: (u32, u32), view: (u32, u32)) -> (u32, u32) {
    let long = film.0.max(film.1).max(1);
    let to = long.min(MAX_SIDE).min(2 * view.0.max(view.1).max(1));
    let side = |s: u32| ((u64::from(s) * u64::from(to) / u64::from(long)) as u32).max(1);
    (side(film.0), side(film.1))
}

const COPY_VS: &str = "uniform mat4 at;
IN vec2 p;
OUT vec2 v;
void main() {
    v = (at * vec4(p, 0.0, 1.0)).xy;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}";
const COPY_FS: &str = "precision mediump float;
uniform samplerExternalOES film;
IN highp vec2 v;
void main() { COLOUR = vec4(TEXTURE(film, v).rgb, 1.0); }";
const FLAT_VS: &str = "#version 300 es
uniform vec4 uv;
in vec2 p;
out vec2 v;
void main() {
    v = mix(uv.xy, uv.zw, p);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}";
/// Our own pictures are 0xAARRGGBB in memory: the bytes come as blue, green, red.
const FLAT_FS: &str = "#version 300 es
precision mediump float;
uniform sampler2D tex;
uniform float bgr;
in highp vec2 v;
out vec4 colour;
void main() {
    vec4 c = texture(tex, v);
    colour = vec4(mix(c.rgb, c.bgr, bgr), c.a);
}";

/// The copy's shader in the language this driver takes an outside picture in: the new one, else the old one.
fn copy_source(new: bool) -> (String, String) {
    let (head, ext, words): (_, _, [(&str, &str); 4]) = if new {
        ("#version 300 es\n", "#extension GL_OES_EGL_image_external_essl3 : require\n", [("IN ", "in "), ("OUT ", "out "), ("COLOUR", "colour"), ("TEXTURE(", "texture(")])
    } else {
        ("#version 100\n", "#extension GL_OES_EGL_image_external : require\n", [("IN ", "attribute "), ("OUT ", "varying "), ("COLOUR", "gl_FragColor"), ("TEXTURE(", "texture2D(")])
    };
    let put = |src: &str| words.iter().fold(src.to_string(), |s, (from, to)| s.replace(from, to));
    let fs = if new { COPY_FS.replace("void main", "out vec4 colour;\nvoid main") } else { COPY_FS.replace("IN ", "varying ") };
    (format!("{head}{}", put(COPY_VS)), format!("{head}{ext}{}", put(&fs)))
}

unsafe fn program(gl: &glow::Context, vs: &str, fs: &str) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let shader = gl.create_shader(kind)?;
        gl.shader_source(shader, src);
        gl.compile_shader(shader);
        let ok = gl.get_shader_compile_status(shader);
        let log = if ok { String::new() } else { gl.get_shader_info_log(shader) };
        if ok {
            gl.attach_shader(program, shader);
        }
        gl.delete_shader(shader);
        if !ok {
            gl.delete_program(program);
            return Err(log);
        }
    }
    gl.bind_attrib_location(program, 0, "p");
    gl.link_program(program);
    if gl.get_program_link_status(program) {
        return Ok(program);
    }
    let log = gl.get_program_info_log(program);
    gl.delete_program(program);
    Err(log)
}

struct Copy {
    program: glow::Program,
    at: Option<glow::UniformLocation>,
}

/// The film's picture, upright, its first row at the bottom.
struct Picture {
    frame: glow::Framebuffer,
    texture: glow::Texture,
    size: (u32, u32),
    filters: Option<(u32, u32)>,
    mips_dirty: bool,
}

#[derive(Default)]
struct Sheet {
    texture: Option<glow::Texture>,
    size: (i32, i32),
}

pub(super) struct Screen {
    gl: glow::Context,
    square: glow::VertexArray,
    /// The shared look shader makes its own corners and wants no list of them.
    nothing: glow::VertexArray,
    copy: Option<Copy>,
    flat: glow::Program,
    flat_uv: Option<glow::UniformLocation>,
    flat_bgr: Option<glow::UniformLocation>,
    looks: Option<Programs>,
    picture: Option<Picture>,
    /// This driver makes no picture of its own to draw into: the film goes to the screen as it is.
    direct: bool,
    film: Option<glow::Texture>,
    matrix: [f32; 16],
    film_size: (u32, u32),
    seen: bool,
    words: Sheet,
    page: Sheet,
}

extern "C" {
    fn eglGetProcAddress(name: *const std::ffi::c_char) -> *const std::ffi::c_void;
}

impl Screen {
    /// For the context that is current on this thread. Names of an earlier context are simply forgotten with their `Screen`.
    pub(super) fn new() -> Result<Screen, String> {
        // SAFETY: a context is current on this thread, which is GLSurfaceView's drawing thread.
        unsafe {
            let gl = glow::Context::from_loader_function_cstr(|name| eglGetProcAddress(name.as_ptr()));
            Screen::on(gl)
        }
    }

    unsafe fn on(gl: glow::Context) -> Result<Screen, String> {
        let nothing = gl.create_vertex_array()?;
        let square = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(square));
        let corners = gl.create_buffer()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
        let points: Vec<u8> = [0f32, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0].iter().flat_map(|p| p.to_ne_bytes()).collect();
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &points, glow::STATIC_DRAW);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
        gl.enable_vertex_attrib_array(0);
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        let flat = program(&gl, FLAT_VS, FLAT_FS)?;
        let copy = [true, false].into_iter().find_map(|new| {
            let (vs, fs) = copy_source(new);
            match program(&gl, &vs, &fs) {
                Ok(program) => Some(Copy { at: gl.get_uniform_location(program, "at"), program }),
                Err(log) => {
                    log::warn!("film: copy shader (new: {new}): {log}");
                    None
                }
            }
        });
        let looks = Programs::new(&gl).map_err(|e| log::warn!("film: looks: {e}")).ok();
        Ok(Screen {
            flat_uv: gl.get_uniform_location(flat, "uv"), flat_bgr: gl.get_uniform_location(flat, "bgr"), square, nothing, copy, flat, looks, picture: None,
            direct: false, film: None, matrix: [0.0; 16], film_size: (0, 0), seen: false, words: Sheet::default(), page: Sheet::default(), gl,
        })
    }

    /// A name for the next player's pictures.
    pub(super) fn texture(&mut self) -> u32 {
        let gl = &self.gl;
        // SAFETY: this screen's context is current (as in every call below).
        unsafe {
            let Ok(texture) = gl.create_texture() else { return 0 };
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(OES, Some(texture));
            for (what, how) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(OES, what, how as i32);
            }
            gl.bind_texture(OES, None);
            self.film = Some(texture);
            texture.0.get()
        }
    }

    pub(super) fn untexture(&mut self, name: u32) {
        let Some(name) = NonZeroU32::new(name).map(glow::NativeTexture) else { return };
        if self.film == Some(name) {
            self.film = None;
        }
        // SAFETY: as above.
        unsafe { self.gl.delete_texture(name) };
    }

    /// The next title has no picture yet.
    pub(super) fn forget(&mut self) {
        self.seen = false;
        self.film_size = (0, 0);
        self.matrix = [0.0; 16];
    }

    /// Whether there is a film to look at.
    pub(super) fn seen(&self) -> bool {
        self.seen
    }

    /// Whether the looks can be drawn at all.
    pub(super) fn plain(&self) -> bool {
        self.direct || self.looks.is_none()
    }

    /// Takes the decoder's picture over: a new one (`matrix`), or the last one again when only now its size is known. False:
    /// this device can't show it in any way.
    pub(super) fn film(&mut self, matrix: Option<[f32; 16]>, size: (u32, u32), view: (u32, u32)) -> bool {
        let known = size.0 > 0 && size.1 > 0;
        if let Some(matrix) = matrix {
            self.matrix = matrix;
            self.seen = false;
        }
        if matrix.is_some() && (self.film.is_none() || self.copy.is_none() || self.matrix[15] == 0.0) {
            return false;
        }
        if self.film.is_none() || !known || self.matrix[15] == 0.0 || self.seen && size == self.film_size {
            return true;
        }
        // What went wrong before is not this picture's.
        self.sound();
        self.film_size = size;
        self.seen = true;
        if !self.direct && !self.take(copy_size(size, view)) {
            log::warn!("film: no picture of its own, shown as it comes");
            self.direct = true;
        }
        true
    }

    /// Whether nothing went wrong since this was asked last. What a driver refused isn't on the screen.
    pub(super) fn sound(&self) -> bool {
        let mut well = true;
        // SAFETY: as above. A context that is gone may say the same error for ever.
        for _ in 0..8 {
            if unsafe { self.gl.get_error() } == glow::NO_ERROR {
                break;
            }
            well = false;
        }
        well
    }

    /// The decoder's texture through its matrix into our own picture: the one place where the matrix counts.
    fn take(&mut self, size: (u32, u32)) -> bool {
        let gl = &self.gl;
        // SAFETY: as above.
        unsafe {
            if self.picture.as_ref().is_none_or(|p| p.size != size) {
                if let Some(old) = self.picture.take() {
                    gl.delete_framebuffer(old.frame);
                    gl.delete_texture(old.texture);
                }
                let (Ok(texture), Ok(frame)) = (gl.create_texture(), gl.create_framebuffer()) else { return false };
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0 as i32, size.1 as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
                for (what, how) in [(glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_MIN_FILTER, glow::LINEAR)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE && gl.get_error() == glow::NO_ERROR;
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.bind_texture(glow::TEXTURE_2D, None);
                if !whole {
                    gl.delete_framebuffer(frame);
                    gl.delete_texture(texture);
                    return false;
                }
                self.picture = Some(Picture { frame, texture, size, filters: None, mips_dirty: true });
            }
            let Some(picture) = self.picture.as_mut() else { return false };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(picture.frame));
            self.outside((0, 0, size.0 as i32, size.1 as i32));
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if let Some(picture) = self.picture.as_mut() {
                picture.mips_dirty = true;
            }
        }
        true
    }

    /// Draws the decoder's texture into `to` of what is bound.
    unsafe fn outside(&self, to: (i32, i32, i32, i32)) {
        let (gl, Some(copy)) = (&self.gl, &self.copy) else { return };
        gl.disable(glow::BLEND);
        gl.disable(glow::SCISSOR_TEST);
        gl.viewport(to.0, to.1, to.2, to.3);
        gl.use_program(Some(copy.program));
        gl.uniform_matrix_4_f32_slice(copy.at.as_ref(), false, &self.matrix);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_sampler(0, None);
        gl.bind_texture(OES, self.film);
        gl.bind_vertex_array(Some(self.square));
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_vertex_array(None);
        gl.bind_texture(OES, None);
        gl.use_program(None);
    }

    /// The film with its look on a black screen.
    pub(super) fn show(&mut self, look: Look, view: (u32, u32), dark: bool) {
        // SAFETY: as above.
        unsafe {
            let gl = &self.gl;
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, view.0 as i32, view.1 as i32);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            if dark || !self.seen {
                return;
            }
            let look = if self.plain() { Look::Whole } else { look };
            let at = place(look, self.film_size, view);
            let (x, y, w, h) = at.full;
            if self.direct {
                return self.outside(at.full);
            }
            let Some(picture) = self.picture.as_mut() else { return };
            let size = (picture.size.0 as f32, picture.size.1 as f32);
            let Some(looks) = self.looks.as_mut() else {
                let texture = picture.texture;
                return self.sheet(texture, at.full, [0.0, 0.0, 1.0, 1.0], false);
            };
            let effect = if look == Look::Crt { Effect::Crt } else { Effect::None };
            let variant: Variant = (Sharpness::Soft, effect, false);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(at.clip.0, at.clip.1, at.clip.2, at.clip.3);
            gl.viewport(x, y, w, h);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_sampler(0, None);
            gl.bind_vertex_array(Some(self.nothing));
            gl.bind_texture(glow::TEXTURE_2D, Some(picture.texture));
            prepare_texture(gl, variant, &mut picture.filters, &mut picture.mips_dirty);
            let lines = pocket_ui::video::film_lines(Rect { x: 0, y: 0, w: at.clip.2 as u32, h: at.clip.3 as u32 }, view, false);
            let pass = Pass {
                rect: [-1.0, -1.0, 1.0, 1.0], src: size, scale: (w as f32 / size.0, h as f32 / size.1), turns: 0, bgr: false, lines: lines as f32,
                pt: pocket_ui::picture_fx::pt_profile(""), pt_strength: Default::default(), tint: [1.0; 3],
            };
            looks.get(gl, variant).draw_region(gl, &pass, true, (1.0, 1.0));
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.disable(glow::SCISSOR_TEST);
            gl.use_program(None);
        }
    }

    /// One texture into `to`; `uv` names its lower left and upper right corner.
    unsafe fn sheet(&self, texture: glow::Texture, to: (i32, i32, i32, i32), uv: [f32; 4], ours: bool) {
        let gl = &self.gl;
        gl.viewport(to.0, to.1, to.2, to.3);
        gl.use_program(Some(self.flat));
        gl.uniform_4_f32(self.flat_uv.as_ref(), uv[0], uv[1], uv[2], uv[3]);
        gl.uniform_1_f32(self.flat_bgr.as_ref(), f32::from(u8::from(ours)));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_sampler(0, None);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.bind_vertex_array(Some(self.square));
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.use_program(None);
    }

    fn put(gl: &glow::Context, sheet: &mut Sheet, px: &[u32], size: (i32, i32)) {
        assert_eq!(px.len(), size.0 as usize * size.1 as usize);
        let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
        // SAFETY: as above, and `bytes` holds four for each pixel.
        unsafe {
            if sheet.texture.is_none() {
                sheet.texture = gl.create_texture().ok();
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, sheet.texture);
            for (what, how) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
            }
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0, size.1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&bytes));
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        sheet.size = size;
    }

    /// New subtitles, their coverage in the top byte.
    pub(super) fn set_words(&mut self, px: &[u32], size: (i32, i32)) {
        Self::put(&self.gl, &mut self.words, px, size);
    }

    /// The page, as large as the screen.
    pub(super) fn set_page(&mut self, px: &[u32], size: (i32, i32)) {
        Self::put(&self.gl, &mut self.page, px, size);
    }

    /// The subtitles, centred, their lower edge `bottom` pixels from the top.
    pub(super) fn show_words(&self, bottom: i32, view: (u32, u32)) {
        let (Some(texture), (w, h)) = (self.words.texture, self.words.size) else { return };
        // SAFETY: as above.
        unsafe {
            self.gl.enable(glow::BLEND);
            self.gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.sheet(texture, ((view.0 as i32 - w) / 2, view.1 as i32 - bottom, w, h), [0.0, 1.0, 1.0, 0.0], true);
            self.gl.disable(glow::BLEND);
        }
    }

    /// The page's rows `from` to `to`, counted from the top.
    pub(super) fn show_page(&self, from: i32, to: i32) {
        let (Some(texture), (w, h)) = (self.page.texture, self.page.size) else { return };
        if to <= from {
            return;
        }
        let v = |row: i32| row as f32 / h as f32;
        // SAFETY: as above.
        unsafe {
            self.gl.disable(glow::BLEND);
            self.sheet(texture, (0, h - to, w, to - from), [0.0, v(to), 1.0, v(from)], true);
        }
    }

    /// The film as it stands, without its look, as a small picture for the library: RGB565, the first row on top.
    pub(super) fn still(&self) -> Option<(u16, u16, Vec<u16>)> {
        let picture = self.picture.as_ref().filter(|_| self.seen && !self.direct)?;
        let to = dest_rect(Scaling::Aspect, 320, 180, picture.size.0, picture.size.1, 0.0);
        let (w, h) = (to.w.clamp(1, 320) as i32, to.h.clamp(1, 180) as i32);
        let gl = &self.gl;
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        // SAFETY: as above, and `bytes` holds four for each pixel read.
        unsafe {
            let (texture, frame) = (gl.create_texture().ok()?, gl.create_framebuffer().ok()?);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, None);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);
            // Read through its smaller copies, else single pixels of a large picture would stand for all around them.
            gl.bind_texture(glow::TEXTURE_2D, Some(picture.texture));
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            if whole {
                gl.disable(glow::BLEND);
                gl.disable(glow::SCISSOR_TEST);
                // Upside down, so that the first row read is the top one.
                self.sheet(picture.texture, (0, 0, w, h), [0.0, 1.0, 1.0, 0.0], false);
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
                gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut bytes));
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            let min = picture.filters.map_or(glow::LINEAR, |f| f.1);
            gl.bind_texture(glow::TEXTURE_2D, Some(picture.texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, min as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.delete_framebuffer(frame);
            gl.delete_texture(texture);
            whole.then_some(())?;
        }
        let px = bytes.chunks_exact(4).map(|p| u16::from(p[0] >> 3) << 11 | u16::from(p[1] >> 2) << 5 | u16::from(p[2] >> 3)).collect();
        Some((w as u16, h as u16, px))
    }
}
