//! The game picture's shader, shared by both players: pocket-core's renderer on Linux (`video::Renderer`) and Android's
//! player (`android/player/src/player_graphics.rs`). One quad, one fragment pass (`shaders/video.frag`), a compile-time variant per
//! sharpness, effect and the GBA screen's colours, the effects' constants from `picture_fx`; the texture filters and
//! mipmaps a variant needs; the uniforms set the same way. A Look draws the same on a ROCKNIX card and in the APK.
//!
//! Until 18.11.2026 Android's player had a one-line shader of its own (Old TV and Scanlines as a sine, Smooth as plain
//! bilinear, no LCD grid or Bloom: `scratch/android-shared-audit/REPORT.md` #1).

use std::collections::HashMap;

use glow::HasContext;

use crate::video_basics::glsl_for;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Sharpness {
    /// Nearest neighbour.
    #[default]
    Sharp,
    /// Sharp bilinear: flat texels, one output pixel of blending at their edges, in linear light.
    Crisp,
    /// Plain bilinear.
    Soft,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Effect {
    #[default]
    None,
    Grid,
    Scanlines,
    Crt,
    /// A halo around bright parts, the picture otherwise clear (`SoftGlow` in the shader: EFFECT 4).
    SoftGlow,
    /// Rounded stair-steps on diagonal edges, flat pixel art left sharp (EFFECT 5).
    Smooth,
    /// Bright handheld LCD micro-texture with a fine non-darkening pixel grid (EFFECT 6).
    SimpleTex,
    /// Bright, flat Sony Trinitron CRT with adaptive scanlines, fine RGB aperture grille and horizontal halation (EFFECT 7).
    Trinitron,
    /// Reflective handheld LCD with paper-LCD backing transparency, subtle drop shadows and backing-filled pixel grid (EFFECT 8).
    PixelTransparency,
}

impl Sharpness {
    pub fn parse(s: &str) -> Self {
        match s {
            "crisp" => Self::Crisp,
            "soft" => Self::Soft,
            _ => Self::Sharp,
        }
    }
}

impl Effect {
    pub fn parse(s: &str) -> Self {
        match s {
            "grid" => Self::Grid,
            "scanlines" => Self::Scanlines,
            "crt" => Self::Crt,
            "softglow" => Self::SoftGlow,
            "smooth" => Self::Smooth,
            "simpletex" => Self::SimpleTex,
            "trinitron" => Self::Trinitron,
            "pixeltrans" => Self::PixelTransparency,
            _ => Self::None,
        }
    }

    /// Whether this effect combines with the Game Boy Advance screen's colour profile (`LCD_COLOUR`).
    pub fn supports_lcd_colour(self) -> bool {
        matches!(self, Self::Grid | Self::SimpleTex | Self::PixelTransparency)
    }

    /// Whether this effect samples the baked matte-paper grain tile on `GRAIN_UNIT`.
    pub fn uses_grain(self) -> bool {
        matches!(self, Self::SimpleTex | Self::PixelTransparency)
    }
}

pub(crate) const VS: &str = include_str!("shaders/video.vert");
pub(crate) const FS: &str = include_str!("shaders/video.frag");

/// Inserts `defines` after the `#version` line, which must stay first.
pub(crate) fn with_defines(src: &str, defines: &str) -> String {
    let (version, rest) = src.split_once('\n').unwrap_or((src, ""));
    format!("{version}\n{defines}{rest}")
}

/// Variant key: (sharpness, effect, the GBA screen's colours).
pub type Variant = (Sharpness, Effect, bool);
pub const PLAIN: Variant = (Sharpness::Sharp, Effect::None, false);

/// Every variant the shader has: sharpness × effect, and the handheld LCD effects with the GBA's colours.
pub fn all_variants() -> Vec<Variant> {
    let mut v = Vec::new();
    for sharpness in [Sharpness::Sharp, Sharpness::Crisp, Sharpness::Soft] {
        for effect in [Effect::None, Effect::Grid, Effect::Scanlines, Effect::Crt, Effect::SoftGlow, Effect::Smooth, Effect::SimpleTex, Effect::Trinitron, Effect::PixelTransparency] {
            v.push((sharpness, effect, false));
            if effect.supports_lcd_colour() {
                v.push((sharpness, effect, true));
            }
        }
    }
    v
}

/// Texture filters a variant needs: (magnification, minification).
pub fn filters((sharpness, effect, _): Variant) -> (u32, u32) {
    // Scanlines, CRT and Trinitron steer the texture unit across a line (crisp) and sample between rows for a 3D core's
    // groups of rows; the CRT's glow reads the mipmaps (Trinitron uses direct horizontal taps with no mipmaps).
    let mag = if sharpness != Sharpness::Sharp || matches!(effect, Effect::Scanlines | Effect::Crt | Effect::Trinitron) { glow::LINEAR } else { glow::NEAREST };
    let min = if effect == Effect::Crt {
        glow::LINEAR_MIPMAP_NEAREST
    } else if effect == Effect::SoftGlow {
        glow::LINEAR_MIPMAP_LINEAR // a fractional level blends two mip levels: a smooth halo from one fetch
    } else {
        mag
    };
    (mag, min)
}

/// The `#define`s of a variant, then the effects' constants (`picture_fx::defines`).
pub(crate) fn variant_defines((sharpness, effect, lcd_colour): Variant) -> String {
    let sharpness = match sharpness {
        Sharpness::Sharp => 0,
        Sharpness::Crisp => 1,
        Sharpness::Soft => 2,
    };
    let mut d = format!("#define SHARPNESS {sharpness}\n#define EFFECT {}\n", effect as u8);
    if lcd_colour {
        d.push_str("#define LCD_COLOUR\n");
    }
    d + &crate::picture_fx::defines()
}

/// A compiled variant and its uniform locations.
pub struct Program {
    pub program: glow::Program,
    effect: Effect,
    rect: Option<glow::UniformLocation>,
    src: Option<glow::UniformLocation>,
    inv_src: Option<glow::UniformLocation>,
    scale: Option<glow::UniformLocation>,
    inv_scale: Option<glow::UniformLocation>,
    out_size: Option<glow::UniformLocation>,
    uv_xform: Option<glow::UniformLocation>,
    uv_clamp: Option<glow::UniformLocation>,
    scan_y: Option<glow::UniformLocation>,
    swizzle: Option<glow::UniformLocation>,
    flip_y: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    rot: Option<glow::UniformLocation>,
    lines: Option<glow::UniformLocation>,
    fx_a: Option<glow::UniformLocation>,
    fx_b: Option<glow::UniformLocation>,
    /// SimpleTex's paper grain tile and its sampler, read from texture unit `GRAIN_UNIT`.
    grain: Option<(glow::Texture, Option<glow::UniformLocation>)>,
}

/// What one picture pass draws: where (NDC, `rect` = x0, y0, x1, y1), the texture's size, output pixels per texel
/// along the texture's own x and y, the quarter turns, whether the texture holds XRGB8888 as RGBA (B, G, R bytes), and
/// the scanlines' count (`picture_fx::crt_lines`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub rect: [f32; 4],
    pub src: (f32, f32),
    pub scale: (f32, f32),
    pub turns: u32,
    pub bgr: bool,
    pub lines: f32,
    pub pt: crate::picture_fx::PtProfile,
}

/// Texture unit of SimpleTex's grain tile; the game picture stays on unit 0.
const GRAIN_UNIT: u32 = 1;

/// Uploads SimpleTex's paper grain tile (`picture_fx::simpletex_grain_tile`) as a repeating, nearest-sampled R8 texture
/// on unit `GRAIN_UNIT`. The game texture's unit and binding and the unpack state are left as they were.
pub fn grain_texture(gl: &glow::Context) -> Result<glow::Texture, String> {
    let n = crate::picture_fx::SIMPLETEX_GRAIN_SIZE as i32;
    unsafe {
        let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
        let row_length = gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH);
        let alignment = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
        let unpack_buffer = gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING);
        let texture = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0 + GRAIN_UNIT);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R8 as i32, n, n, 0, glow::RED, glow::UNSIGNED_BYTE, Some(crate::picture_fx::simpletex_grain_tile()));
        for (param, value) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::REPEAT), (glow::TEXTURE_WRAP_T, glow::REPEAT)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
        }
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, row_length);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, alignment);
        if unpack_buffer != 0 {
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, std::num::NonZeroU32::new(unpack_buffer as u32).map(glow::NativeBuffer));
        }
        gl.active_texture(active);
        Ok(texture)
    }
}

impl Program {
    /// Compiles `variant`; SimpleTex and PixelTransparency also need `grain`, the tile from `grain_texture` (without it the variant fails).
    pub fn compile(gl: &glow::Context, variant: Variant, grain: Option<glow::Texture>) -> Result<Program, String> {
        let grain = match (variant.1.uses_grain(), grain) {
            (true, None) => return Err(format!("{:?} without its grain tile", variant.1)),
            (true, grain) => grain,
            (false, _) => None,
        };
        let defines = variant_defines(variant);
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, VS.to_string()), (glow::FRAGMENT_SHADER, with_defines(FS, &defines))] {
                let src = glsl_for(gl, &src);
                let sh = gl.create_shader(kind)?;
                gl.shader_source(sh, &src);
                gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh) {
                    let log = gl.get_shader_info_log(sh);
                    gl.delete_shader(sh);
                    gl.delete_program(program);
                    return Err(log);
                }
                gl.attach_shader(program, sh);
                shaders.push(sh);
            }
            gl.link_program(program);
            let linked = gl.get_program_link_status(program);
            for sh in shaders {
                gl.detach_shader(program, sh);
                gl.delete_shader(sh);
            }
            if !linked {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(log);
            }
            let loc = |name: &str| gl.get_uniform_location(program, name);
            let grain = grain.map(|texture| (texture, loc("grain_tex")));
            Ok(Program {
                program,
                effect: variant.1,
                rect: loc("rect"),
                src: loc("src"),
                inv_src: loc("inv_src"),
                scale: loc("scale"),
                inv_scale: loc("inv_scale"),
                out_size: loc("out_size"),
                uv_xform: loc("uv_xform"),
                uv_clamp: loc("uv_clamp"),
                scan_y: loc("scan_y"),
                swizzle: loc("swizzle"),
                flip_y: loc("flip_y"),
                tex: loc("tex"),
                rot: loc("rot"),
                lines: loc("lines"),
                fx_a: loc("fx_a"),
                fx_b: loc("fx_b"),
                grain,
            })
        }
    }

    /// Draws one pass with the texture bound to unit 0 (the caller binds it, sets the viewport and filters). Ends with
    /// unit 0 active.
    pub fn draw(&self, gl: &glow::Context, p: &Pass) {
        self.draw_region(gl, p, false, (1.0, 1.0));
    }

    /// Draw the visible region of a texture, which can have extra rows or
    /// columns and can be stored with its first row at the bottom.
    pub fn draw_region(&self, gl: &glow::Context, p: &Pass, flip_y: bool, active_uv: (f32, f32)) {
        use crate::picture_fx as fx;
        let smoothstep = |e0: f32, e1: f32, x: f32| {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (sw, sh) = (p.src.0.max(1.0), p.src.1.max(1.0));
        let (sx, sy) = (p.scale.0.max(1e-4), p.scale.1.max(1e-4));
        let lines = p.lines.max(1.0);
        let (hx, hy) = (0.5 / sw, 0.5 / sh);
        let (uv_my, uv_ay) = if flip_y { (-active_uv.1, active_uv.1) } else { (active_uv.1, 0.0) };
        let (u_lo, u_hi) = (hx * active_uv.0, (1.0 - hx) * active_uv.0);
        let (y_a, y_b) = (hy * uv_my + uv_ay, (1.0 - hy) * uv_my + uv_ay);
        let (y_lo, y_hi) = (y_a.min(y_b), y_a.max(y_b));
        let y_step = uv_my / lines;
        let y_base = 0.5 * y_step + uv_ay;
        unsafe {
            gl.use_program(Some(self.program));
            gl.uniform_4_f32(self.rect.as_ref(), p.rect[0], p.rect[1], p.rect[2], p.rect[3]);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_2_f32(self.src.as_ref(), sw, sh);
            gl.uniform_2_f32(self.inv_src.as_ref(), 1.0 / sw, 1.0 / sh);
            gl.uniform_2_f32(self.scale.as_ref(), p.scale.0, p.scale.1);
            gl.uniform_2_f32(self.inv_scale.as_ref(), 1.0 / sx, 1.0 / sy);
            gl.uniform_2_f32(self.out_size.as_ref(), sw * p.scale.0, sh * p.scale.1);
            gl.uniform_4_f32(self.uv_xform.as_ref(), active_uv.0, uv_my, 0.0, uv_ay);
            gl.uniform_4_f32(self.uv_clamp.as_ref(), u_lo, y_lo, u_hi, y_hi);
            gl.uniform_2_f32(self.scan_y.as_ref(), y_step, y_base);
            gl.uniform_1_i32(self.rot.as_ref(), (p.turns & 3) as i32);
            gl.uniform_1_i32(self.swizzle.as_ref(), i32::from(p.bgr));
            gl.uniform_1_i32(self.flip_y.as_ref(), i32::from(flip_y));
            gl.uniform_1_f32(self.lines.as_ref(), lines);
            match self.effect {
                Effect::None => {}
                Effect::Grid => {
                    let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
                    let a_gain = 1.0 + fade * (fx::LCD_GAIN - 1.0);
                    let b_dark = fade * fx::LCD_DARK * fx::LCD_GAIN;
                    gl.uniform_4_f32(self.fx_a.as_ref(), a_gain, b_dark, 0.0, 0.0);
                }
                Effect::SimpleTex => {
                    let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
                    let avg_cover = 2.0 * fx::SIMPLETEX_GAP - fx::SIMPLETEX_GAP * fx::SIMPLETEX_GAP;
                    let gain = 1.0 / (1.0 - fx::SIMPLETEX_DARK * avg_cover);
                    let a_gain = 1.0 + fade * (gain - 1.0);
                    let b_dark = fade * gain * fx::SIMPLETEX_DARK;
                    let c_paper = fade * fx::SIMPLETEX_PAPER;
                    gl.uniform_4_f32(self.fx_a.as_ref(), a_gain, b_dark, c_paper, 0.0);
                }
                Effect::Scanlines | Effect::Crt => {
                    let px = p.scale.1 * sh / lines;
                    let px_c = px.max(0.25);
                    let scan_fade = smoothstep(fx::SCAN_FADE.0, fx::SCAN_FADE.1, px);
                    let scan_k = (0.5 * px_c * scan_fade) / (2.0 * fx::BEAM_EDGE);
                    let halo_lod = (sh / fx::HALO_LINES).log2().max(0.0);
                    gl.uniform_4_f32(self.fx_a.as_ref(), 0.5 / px_c, scan_k, scan_fade, halo_lod);
                }
                Effect::SoftGlow => {
                    let lod = (sh / fx::SOFT_GLOW_LINES).log2().max(0.0);
                    gl.uniform_4_f32(self.fx_a.as_ref(), lod, 0.0, 0.0, 0.0);
                }
                Effect::Smooth => {
                    let len = (1.0 / (sx * sx) + 1.0 / (sy * sy)).sqrt().max(1e-6);
                    gl.uniform_4_f32(self.fx_a.as_ref(), 1.0 / len, 0.0, 0.0, 0.0);
                }
                Effect::Trinitron => {
                    let px = p.scale.1 * sh / lines;
                    let px_c = px.max(0.25);
                    let scan_fade = smoothstep(fx::SCAN_FADE.0, fx::SCAN_FADE.1, px);
                    let scan_k = (0.5 * px_c * scan_fade) / (2.0 * fx::TRINITRON_BEAM_EDGE);
                    let h_sharp = p.scale.0.min(fx::TRINITRON_H_SHARP).max(1.0);
                    let mfade = smoothstep(fx::TRINITRON_MASK_FADE.0, fx::TRINITRON_MASK_FADE.1, p.scale.0.min(p.scale.1));
                    let m = fx::TRINITRON_MASK * mfade;
                    let mg = 1.0 / (1.0 - (2.0 / 3.0) * m);
                    let moff = (1.0 - m) * mg;
                    gl.uniform_4_f32(self.fx_a.as_ref(), 0.5 / px_c, scan_k, scan_fade, h_sharp);
                    gl.uniform_4_f32(self.fx_b.as_ref(), mg, moff, fx::TRINITRON_HALO_DX / sw * active_uv.0, 0.0);
                }
                Effect::PixelTransparency => {
                    let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
                    let tint = p.pt.backing_tint();
                    gl.uniform_4_f32(self.fx_a.as_ref(), tint[0], tint[1], tint[2], fade * fx::PT_GRID_OPACITY);
                    gl.uniform_4_f32(self.fx_b.as_ref(), p.pt.white_threshold(), p.pt.bezel_scale(), fade * fx::PT_GRAIN, fade * fx::PT_SHADOW_OPACITY);
                }
            }
            if let Some((grain, sampler)) = &self.grain {
                gl.uniform_1_i32(sampler.as_ref(), GRAIN_UNIT as i32);
                gl.active_texture(glow::TEXTURE0 + GRAIN_UNIT);
                gl.bind_texture(glow::TEXTURE_2D, Some(*grain));
                gl.active_texture(glow::TEXTURE0);
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}

/// The variants compiled so far: compiled on first use (when the menu applies a change, not per frame); one the driver
/// rejects falls back to the plain one (Crisp then shows as Sharp).
pub struct Programs {
    map: HashMap<Variant, Option<Program>>,
    /// SimpleTex's grain tile, uploaded with the first SimpleTex variant; `Err` remembers a failed upload.
    grain: Option<Result<glow::Texture, String>>,
}

impl Programs {
    /// Compiles the plain variant; an error carries the shader log.
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let mut map = HashMap::new();
        map.insert(PLAIN, Some(Program::compile(gl, PLAIN, None)?));
        Ok(Programs { map, grain: None })
    }

    /// Compiles `variant`, uploading the grain tile first if it needs it and it isn't there yet.
    fn compile(&mut self, gl: &glow::Context, variant: Variant) -> Result<Program, String> {
        let grain = if variant.1.uses_grain() { Some(self.grain.get_or_insert_with(|| grain_texture(gl)).clone()?) } else { None };
        Program::compile(gl, variant, grain)
    }

    /// Deletes every program and the grain tile; the context must be current.
    pub fn delete(&mut self, gl: &glow::Context) {
        unsafe {
            for program in self.map.drain().filter_map(|(_, p)| p) {
                gl.delete_program(program.program);
            }
            if let Some(Ok(grain)) = self.grain.take() {
                gl.delete_texture(grain);
            }
        }
    }

    /// Compiles `variant` if it isn't yet; a failure is logged once and remembered.
    pub fn warm(&mut self, gl: &glow::Context, variant: Variant) {
        if !self.map.contains_key(&variant) {
            let compiled = self.compile(gl, variant);
            if let Err(log) = &compiled {
                eprintln!("video: shader variant {variant:?} failed, using the plain one: {log}");
            }
            self.map.insert(variant, compiled.ok());
        }
    }

    /// The program for `variant`, compiled now if it isn't yet.
    pub fn get(&mut self, gl: &glow::Context, variant: Variant) -> &Program {
        self.warm(gl, variant);
        match self.map.get(&variant) {
            Some(Some(_)) => self.map[&variant].as_ref().unwrap(),
            _ => self.map[&PLAIN].as_ref().expect("the plain variant"),
        }
    }

    /// Compiles every variant that isn't yet, for tests: the number, or the first one the driver rejects with its log.
    pub fn check_all(&mut self, gl: &glow::Context) -> Result<usize, String> {
        let all = all_variants();
        for v in &all {
            if !matches!(self.map.get(v), Some(Some(_))) {
                let p = self.compile(gl, *v).map_err(|log| format!("{v:?}: {log}"))?;
                self.map.insert(*v, Some(p));
            }
        }
        Ok(all.len())
    }
}

/// Highest mip level `Effect::Crt` or `Effect::SoftGlow` samples for a texture `height` rows tall.
/// Capping `TEXTURE_MAX_LEVEL` keeps `glGenerateMipmap` from running extra passes for tiny levels nothing reads.
pub fn max_mip_level(height: u32) -> i32 {
    let min_lines = crate::picture_fx::HALO_LINES.min(crate::picture_fx::SOFT_GLOW_LINES);
    (height.max(1) as f32 / min_lines).log2().ceil().max(0.0) as i32
}

/// The bound texture's state for a variant: its filters, and fresh mipmaps where the variant reads them (CRT, Bloom).
/// `last` is the filters as last set, `mips_dirty` that the texture changed since its mipmaps were made.
pub fn prepare_texture(gl: &glow::Context, variant: Variant, last: &mut Option<(u32, u32)>, mips_dirty: &mut bool) {
    let f = filters(variant);
    unsafe {
        if matches!(f.1, glow::LINEAR_MIPMAP_NEAREST | glow::LINEAR_MIPMAP_LINEAR) && *mips_dirty {
            gl.generate_mipmap(glow::TEXTURE_2D);
            *mips_dirty = false;
        }
        if *last != Some(f) {
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, f.0 as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, f.1 as i32);
            *last = Some(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_go_after_the_version_line() {
        let s = with_defines("#version 300 es\nvoid main() {}", "#define A 1\n");
        assert!(s.starts_with("#version 300 es\n#define A 1\n"));
    }

    #[test]
    fn every_variant_is_listed_once() {
        let v = all_variants();
        assert_eq!(v.len(), 3 * 9 + 3 * 3);
        assert!(v.contains(&PLAIN));
        assert!(v.iter().filter(|x| x.2).all(|x| x.1.supports_lcd_colour()), "the GBA's colours with the handheld LCD effects only");
    }
}
