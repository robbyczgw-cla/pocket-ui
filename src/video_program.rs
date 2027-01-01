//! The game picture's shader, shared by both players: pocket-core's renderer on Linux (`video::Renderer`) and Android's
//! player (`android/player/src/player_graphics.rs`). One quad, one fragment pass (`shaders/video.frag`), a compile-time variant per
//! sharpness, effect and the GBA screen's colours, the effects' constants from `picture_fx`; the texture filters and
//! mipmaps a variant needs; the uniforms set the same way. A Look draws the same on a ROCKNIX card and in the APK.
//!
//! Until 18.11.2026 Android's player had a one-line shader of its own (Old TV and Scanlines as a sine, Smooth as plain
//! bilinear, no LCD grid or Bloom: `scratch/android-shared-audit/REPORT.md` #1).

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use glow::HasContext;
use sha2::{Digest, Sha256};

use crate::video_basics::glsl_for;

const CACHE_MAGIC: &[u8; 8] = b"PUISHB01";
const CACHE_HEADER_LEN: usize = 8 + 32 + 4 + 4 + 32;
/// Reject unreasonably large cached binaries so a corrupt length field cannot trigger huge allocations.
const MAX_BINARY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum total size of the on-disk shader binary cache directory.
const CACHE_DIR_LIMIT: u64 = 32 * 1024 * 1024;

/// Default persistent folder for compiled GL program binaries (`<data>/shader-cache`).
pub fn default_cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "emscripten")]
    {
        return None;
    }
    #[cfg(target_os = "android")]
    {
        let base = crate::platform::data_dir();
        if base.as_os_str().is_empty() {
            return None;
        }
        return Some(base.join("shader-cache"));
    }
    #[cfg(all(not(target_os = "android"), not(target_os = "emscripten")))]
    {
        if let Some(data) = std::env::var_os("POCKETUI_DATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(data).join("shader-cache"));
        }
        if let Some(state) = std::env::var_os("BRICK_STATE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(state).join("shader-cache"));
        }
        let standard = Path::new("/storage/.config/pocket-ui");
        if standard.is_dir() {
            return Some(standard.join("shader-cache"));
        }
        if let Some(cache) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(cache).join("pocket-ui").join("shader-cache"));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(home).join(".cache").join("pocket-ui").join("shader-cache"));
        }
        None
    }
}

/// Checks whether the GL context exposes `glProgramBinary` / `glGetProgramBinary` safely.
fn supports_program_binary(gl: &glow::Context) -> bool {
    let v = gl.version();
    if v.is_embedded {
        v.major >= 3
    } else {
        v.major > 4
            || (v.major == 4 && v.minor >= 1)
            || gl.supported_extensions().contains("GL_ARB_get_program_binary")
    }
}

/// Driver identity used to partition shader binary cache keys across GPUs, driver updates, and binary formats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverIdentity {
    pub vendor: String,
    pub renderer: String,
    pub version: String,
    pub glsl_version: String,
    pub binary_formats: Vec<u32>,
}

impl DriverIdentity {
    /// Queries the current GL context for its vendor, renderer, version, and supported program binary formats.
    pub fn from_gl(gl: &glow::Context) -> (Self, bool) {
        let supported_api = supports_program_binary(gl);
        unsafe {
            let vendor = gl.get_parameter_string(glow::VENDOR);
            let renderer = gl.get_parameter_string(glow::RENDERER);
            let version = gl.get_parameter_string(glow::VERSION);
            let glsl_version = gl.get_parameter_string(glow::SHADING_LANGUAGE_VERSION);
            let mut binary_formats = Vec::new();
            if supported_api {
                let count = gl.get_parameter_i32(glow::NUM_PROGRAM_BINARY_FORMATS);
                if count > 0 && count <= 256 {
                    let mut raw = vec![0i32; count as usize];
                    gl.get_parameter_i32_slice(glow::PROGRAM_BINARY_FORMATS, &mut raw);
                    binary_formats = raw.into_iter().map(|f| f as u32).collect();
                    binary_formats.sort_unstable();
                    binary_formats.dedup();
                }
            }
            let supported = supported_api && !binary_formats.is_empty();
            (Self { vendor, renderer, version, glsl_version, binary_formats }, supported)
        }
    }

    fn key_hash(&self, vertex_src: &str, fragment_src: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"pocket-ui-shader-cache-v1\0");
        h.update(self.vendor.as_bytes());
        h.update(b"\0");
        h.update(self.renderer.as_bytes());
        h.update(b"\0");
        h.update(self.version.as_bytes());
        h.update(b"\0");
        h.update(self.glsl_version.as_bytes());
        h.update(b"\0");
        h.update((self.binary_formats.len() as u32).to_le_bytes());
        for &fmt in &self.binary_formats {
            h.update(fmt.to_le_bytes());
        }
        h.update(b"\0");
        h.update(vertex_src.as_bytes());
        h.update(b"\0");
        h.update(fragment_src.as_bytes());
        h.finalize().into()
    }
}

fn payload_hash(format: u32, buffer: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(format.to_le_bytes());
    h.update((buffer.len() as u32).to_le_bytes());
    h.update(buffer);
    h.finalize().into()
}

fn encode_cached_binary(key: &[u8; 32], format: u32, buffer: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(CACHE_HEADER_LEN + buffer.len());
    out.extend_from_slice(CACHE_MAGIC);
    out.extend_from_slice(key);
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&(buffer.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload_hash(format, buffer));
    out.extend_from_slice(buffer);
    out
}

fn decode_cached_binary(bytes: &[u8], expected_key: &[u8; 32], allowed_formats: &[u32]) -> Option<(u32, Vec<u8>)> {
    if bytes.len() < CACHE_HEADER_LEN || &bytes[..8] != CACHE_MAGIC {
        return None;
    }
    if &bytes[8..40] != expected_key {
        return None;
    }
    let format = u32::from_le_bytes(bytes[40..44].try_into().ok()?);
    if !allowed_formats.contains(&format) {
        return None;
    }
    let len = u32::from_le_bytes(bytes[44..48].try_into().ok()?) as usize;
    if len == 0 || len > MAX_BINARY_BYTES || bytes.len() != CACHE_HEADER_LEN + len {
        return None;
    }
    let stored_hash = &bytes[48..80];
    let payload = &bytes[CACHE_HEADER_LEN..];
    if payload_hash(format, payload).as_slice() != stored_hash {
        return None;
    }
    Some((format, payload.to_vec()))
}

fn hex_prefix(hash: &[u8; 32]) -> String {
    let mut s = String::with_capacity(32);
    for &b in &hash[..16] {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Persistent disk cache of compiled GLSL program binaries (`glGetProgramBinary` / `glProgramBinary`).
#[derive(Clone, Debug)]
pub struct ProgramCache {
    dir: Option<PathBuf>,
    identity: DriverIdentity,
    supported: bool,
}

trait BinaryBackend {
    type Program;
    fn load_binary(&mut self, format: u32, data: &[u8]) -> Option<Self::Program>;
    fn compile_source(&mut self, vertex: &str, fragment: &str, retrievable: bool) -> Result<Self::Program, String>;
    fn get_binary(&mut self, program: &Self::Program) -> Option<(u32, Vec<u8>)>;
}

struct GlBackend<'a>(&'a glow::Context);

impl BinaryBackend for GlBackend<'_> {
    type Program = glow::Program;

    fn load_binary(&mut self, format: u32, data: &[u8]) -> Option<glow::Program> {
        let gl = self.0;
        unsafe {
            let program = gl.create_program().ok()?;
            while gl.get_error() != glow::NO_ERROR {}
            let binary = glow::ProgramBinary { buffer: data.to_vec(), format };
            gl.program_binary(program, &binary);
            let ok = gl.get_error() == glow::NO_ERROR && gl.get_program_link_status(program);
            if ok {
                Some(program)
            } else {
                gl.delete_program(program);
                None
            }
        }
    }

    fn compile_source(&mut self, vertex: &str, fragment: &str, retrievable: bool) -> Result<glow::Program, String> {
        let gl = self.0;
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)] {
                let sh = gl.create_shader(kind)?;
                gl.shader_source(sh, src);
                gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh) {
                    let log = gl.get_shader_info_log(sh);
                    gl.delete_shader(sh);
                    for prev in shaders {
                        gl.detach_shader(program, prev);
                        gl.delete_shader(prev);
                    }
                    gl.delete_program(program);
                    return Err(log);
                }
                gl.attach_shader(program, sh);
                shaders.push(sh);
            }
            if retrievable {
                gl.program_binary_retrievable_hint(program, true);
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
            Ok(program)
        }
    }

    fn get_binary(&mut self, program: &glow::Program) -> Option<(u32, Vec<u8>)> {
        let gl = self.0;
        unsafe {
            while gl.get_error() != glow::NO_ERROR {}
            let bin = gl.get_program_binary(*program)?;
            if bin.buffer.is_empty() || bin.buffer.len() > MAX_BINARY_BYTES {
                return None;
            }
            Some((bin.format, bin.buffer))
        }
    }
}

impl ProgramCache {
    /// Creates a cache for `gl` backed by [`default_cache_dir`].
    pub fn for_context(gl: &glow::Context) -> Self {
        Self::with_dir(gl, default_cache_dir())
    }

    /// Creates a cache for `gl` backed by `dir` (`None` disables disk caching).
    pub fn with_dir(gl: &glow::Context, dir: Option<PathBuf>) -> Self {
        let (identity, supported) = DriverIdentity::from_gl(gl);
        Self::from_parts(dir, identity, supported)
    }

    fn from_parts(dir: Option<PathBuf>, identity: DriverIdentity, supported: bool) -> Self {
        let dir = dir.filter(|d| {
            std::fs::create_dir_all(d).is_ok()
                && std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir())
        });
        Self { dir, identity, supported }
    }

    /// Whether the active GL driver supports retrieving and loading program binaries.
    pub fn is_supported(&self) -> bool {
        self.supported && self.dir.is_some()
    }

    /// Path of the cache file for `(vertex_src, fragment_src)` (already preprocessed for the target GLSL version).
    pub fn entry_path(&self, vertex_src: &str, fragment_src: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let key = self.identity.key_hash(vertex_src, fragment_src);
        Some(dir.join(format!("{}.bin", hex_prefix(&key))))
    }

    /// Loads a cached binary for `(vertex_src, fragment_src)` or compiles and links from source, persisting the
    /// resulting binary atomically when the driver supports `glGetProgramBinary`.
    pub fn compile_or_load(&self, gl: &glow::Context, vertex_src: &str, fragment_src: &str) -> Result<glow::Program, String> {
        let vs = glsl_for(gl, vertex_src);
        let fs = glsl_for(gl, fragment_src);
        self.compile_with_backend(&mut GlBackend(gl), &vs, &fs)
    }

    fn compile_with_backend<B: BinaryBackend>(&self, backend: &mut B, vs: &str, fs: &str) -> Result<B::Program, String> {
        let cache_active = self.supported && self.dir.is_some();
        let key = if cache_active { Some(self.identity.key_hash(vs, fs)) } else { None };
        let path = key.as_ref().and_then(|k| self.dir.as_ref().map(|d| d.join(format!("{}.bin", hex_prefix(k)))));

        if let (Some(key), Some(path)) = (key.as_ref(), path.as_ref()) {
            // Bound the file on the open descriptor before allocation and cap reads if it grows.
            let limit = (CACHE_HEADER_LEN + MAX_BINARY_BYTES) as u64;
            let bytes = crate::fsutil::dirfd::DirFd::open_root_no_follow(path.parent().unwrap())
                .and_then(|dir| dir.read_file_bounded(path.file_name().unwrap(), limit));
            if let Ok(bytes) = bytes {
                match decode_cached_binary(&bytes, key, &self.identity.binary_formats) {
                    Some((format, buffer)) => {
                        if let Some(program) = backend.load_binary(format, &buffer) {
                            return Ok(program);
                        }
                        std::fs::remove_file(path).ok();
                    }
                    None => {
                        std::fs::remove_file(path).ok();
                    }
                }
            }
        }

        let program = backend.compile_source(vs, fs, cache_active)?;

        if let (Some(key), Some(path), Some(dir)) = (key.as_ref(), path.as_ref(), self.dir.as_ref()) {
            if let Some((format, buffer)) = backend.get_binary(&program) {
                if self.identity.binary_formats.contains(&format) {
                    let encoded = encode_cached_binary(key, format, &buffer);
                    if crate::fsutil::replace_file(path, &encoded).is_ok() {
                        trim_cache_dir(dir, path, CACHE_DIR_LIMIT);
                    }
                }
            }
        }
        Ok(program)
    }
}

fn trim_cache_dir(dir: &Path, keep: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("bin") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let len = meta.len();
        total = total.saturating_add(len);
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        files.push((modified, len, path));
    }
    if total <= limit {
        return;
    }
    files.sort_by_key(|(m, _, _)| *m);
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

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
    /// Lightweight single-tap CRT look with parabolic scanlines and energy-neutral phosphor mask (EFFECT 9).
    CrtPhosphor,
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
            "phosphor" => Self::CrtPhosphor,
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

/// Effective sharpness for a draw at `(sx, sy)` output pixels per source texel.
/// At exact whole-number scales >= 1x, `Crisp` sharp-bilinear produces the same texels as `Sharp` (`GL_NEAREST`) for
/// effects that only sample `tex` at the current texel (`None`, `Grid`, `SimpleTex`, `Smooth`, `CrtPhosphor`), avoiding
/// per-fragment `floor`/`clamp` coordinate maths and enabling non-dependent reads. Effects with fractional secondary
/// taps on `tex` (`SoftGlow` blur when `lod == 0`, `PixelTransparency` optical drop-shadow offset) stay `Crisp` (`GL_LINEAR`).
pub fn effective_sharpness(sharpness: Sharpness, effect: Effect, sx: f32, sy: f32) -> Sharpness {
    if sharpness == Sharpness::Crisp
        && matches!(effect, Effect::None | Effect::Grid | Effect::SimpleTex | Effect::Smooth | Effect::CrtPhosphor)
        && sx >= 1.0
        && sy >= 1.0
        && (sx - sx.round()).abs() < 1e-3
        && (sy - sy.round()).abs() < 1e-3
    {
        Sharpness::Sharp
    } else {
        sharpness
    }
}

/// Whether a picture can be drawn in two parts (`shaders/video.frag`, Pixel Transparency) and stay the same picture:
/// Sharp, where every output pixel shows exactly one game pixel, at 2x and up, where doing its share once pays. Crisp
/// and Soft filter between game pixels before the look's maths, and filtering its results instead draws other pixels
/// (Mali does so even at whole-number scales).
///
/// Only for a picture from the CPU (`from_cpu`), never for one a core rendered with GL: that one may be drawn on the
/// core's own context, where the texture units the parts are read from hold the core's textures.
pub fn splits((sharpness, effect, _): Variant, (sx, sy): (f32, f32), from_cpu: bool) -> bool {
    from_cpu && effect == Effect::PixelTransparency && sharpness == Sharpness::Sharp && sx >= 2.0 && sy >= 2.0
}

/// Which part of its variant a program draws: all of it, or one of the two parts of a split look (`splits`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Stage {
    Whole,
    /// Once per game pixel, into `Texels`.
    Texels,
    /// The picture, reading `Texels`.
    FromTexels,
}

/// Variant key: (sharpness, effect, the GBA screen's colours).
pub type Variant = (Sharpness, Effect, bool);
pub const PLAIN: Variant = (Sharpness::Sharp, Effect::None, false);

/// Every variant the shader has: sharpness × effect, and the handheld LCD effects with the GBA's colours.
pub fn all_variants() -> Vec<Variant> {
    let mut v = Vec::new();
    for sharpness in [Sharpness::Sharp, Sharpness::Crisp, Sharpness::Soft] {
        for effect in [Effect::None, Effect::Grid, Effect::Scanlines, Effect::Crt, Effect::SoftGlow, Effect::Smooth, Effect::SimpleTex, Effect::Trinitron, Effect::PixelTransparency, Effect::CrtPhosphor] {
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

/// Last-uploaded uniform values for a [`Program`], compared by bit-pattern to avoid redundant `glUniform*` calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct UniformState {
    initialized: bool,
    rect: [u32; 4],
    src: [u32; 2],
    scale: [u32; 2],
    uv_xform: [u32; 4],
    uv_clamp: [u32; 4],
    scan_y: [u32; 2],
    rot: i32,
    swizzle: i32,
    flip_y: i32,
    lines: u32,
    tint: [u32; 3],
    fx_a: [u32; 4],
    fx_b: [u32; 4],
    fx_c: [u32; 4],
}

/// Bitmask of uniforms that changed relative to the previous draw on the same [`Program`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct UniformDirty {
    samplers: bool,
    rect: bool,
    src: bool,
    scale: bool,
    out_size: bool,
    uv_xform: bool,
    uv_clamp: bool,
    scan_y: bool,
    rot: bool,
    swizzle: bool,
    flip_y: bool,
    lines: bool,
    tint: bool,
    fx_a: bool,
    fx_b: bool,
    fx_c: bool,
}

impl UniformDirty {
    #[cfg(test)]
    fn count(self) -> usize {
        usize::from(self.samplers)
            + usize::from(self.rect)
            + usize::from(self.src) * 2
            + usize::from(self.scale) * 2
            + usize::from(self.out_size)
            + usize::from(self.uv_xform)
            + usize::from(self.uv_clamp)
            + usize::from(self.scan_y)
            + usize::from(self.rot)
            + usize::from(self.swizzle)
            + usize::from(self.flip_y)
            + usize::from(self.lines)
            + usize::from(self.tint)
            + usize::from(self.fx_a)
            + usize::from(self.fx_b)
            + usize::from(self.fx_c)
    }
}

impl UniformState {
    fn diff(&self, next: &Self, has_fx_a: bool, has_fx_b: bool, has_fx_c: bool) -> UniformDirty {
        let first = !self.initialized;
        let src = first || self.src != next.src;
        let scale = first || self.scale != next.scale;
        UniformDirty {
            samplers: first,
            rect: first || self.rect != next.rect,
            src,
            scale,
            out_size: src || scale,
            uv_xform: first || self.uv_xform != next.uv_xform,
            uv_clamp: first || self.uv_clamp != next.uv_clamp,
            scan_y: first || self.scan_y != next.scan_y,
            rot: first || self.rot != next.rot,
            swizzle: first || self.swizzle != next.swizzle,
            flip_y: first || self.flip_y != next.flip_y,
            lines: first || self.lines != next.lines,
            tint: first || self.tint != next.tint,
            fx_a: has_fx_a && (first || self.fx_a != next.fx_a),
            fx_b: has_fx_b && (first || self.fx_b != next.fx_b),
            fx_c: has_fx_c && (first || self.fx_c != next.fx_c),
        }
    }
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
    fx_c: Option<glow::UniformLocation>,
    u_tint: Option<glow::UniformLocation>,
    /// SimpleTex's paper grain tile and its sampler, read from texture unit `GRAIN_UNIT`.
    grain: Option<(glow::Texture, Option<glow::UniformLocation>)>,
    /// Baked 32x32x32 3D LUT for `LCD_COLOUR` variants, read from texture unit `GBA_LUT_UNIT`.
    gba_lut: Option<(glow::Texture, Option<glow::UniformLocation>)>,
    /// The samplers of `Texels`, from texture unit `TEXELS_UNIT` on (`Stage::FromTexels` only).
    texels: [Option<glow::UniformLocation>; 3],
    /// Cached per-program uniform state so steady-state frames issue zero redundant `glUniform*` calls.
    uniforms: Cell<UniformState>,
}

/// What one picture pass draws: where (NDC, `rect` = x0, y0, x1, y1), the texture's size, output pixels per texel
/// along the texture's own x and y, the quarter turns, whether the texture holds XRGB8888 as RGBA (B, G, R bytes),
/// the scanlines' count (`picture_fx::crt_lines`), Pixel Transparency profile and strength, and RGB tint multiplier (`[1.0; 3]` neutral).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub rect: [f32; 4],
    pub src: (f32, f32),
    pub scale: (f32, f32),
    pub turns: u32,
    pub bgr: bool,
    pub lines: f32,
    pub pt: crate::picture_fx::PtProfile,
    pub pt_strength: crate::picture_fx::PtStrength,
    pub tint: [f32; 3],
}

/// Texture unit of SimpleTex's grain tile; the game picture stays on unit 0.
const GRAIN_UNIT: u32 = 1;
/// Texture unit of the 32x32x32 GBA colour 3D LUT (`LCD_COLOUR`).
const GBA_LUT_UNIT: u32 = 2;
/// The first of the three texture units of `Texels`.
const TEXELS_UNIT: u32 = 3;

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

/// Uploads the 32x32x32 GBA colour 3D LUT (`picture_fx::gba_lut_table`) as a trilinear, clamped RGBA8 `TEXTURE_3D`
/// on unit `GBA_LUT_UNIT`. Restores the active texture unit and all unpack pixel-store state.
pub fn gba_lut_texture(gl: &glow::Context) -> Result<glow::Texture, String> {
    let n = crate::picture_fx::GBA_LUT_SIZE as i32;
    unsafe {
        let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
        let row_length = gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH);
        let alignment = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
        let image_height = gl.get_parameter_i32(glow::UNPACK_IMAGE_HEIGHT);
        let skip_images = gl.get_parameter_i32(glow::UNPACK_SKIP_IMAGES);
        let unpack_buffer = gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING);
        let texture = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0 + GBA_LUT_UNIT);
        gl.bind_texture(glow::TEXTURE_3D, Some(texture));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.pixel_store_i32(glow::UNPACK_IMAGE_HEIGHT, 0);
        gl.pixel_store_i32(glow::UNPACK_SKIP_IMAGES, 0);
        gl.tex_image_3d(glow::TEXTURE_3D, 0, glow::RGBA8 as i32, n, n, n, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(crate::picture_fx::gba_lut_table()));
        for (param, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_R, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_3D, param, value as i32);
        }
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, row_length);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, alignment);
        gl.pixel_store_i32(glow::UNPACK_IMAGE_HEIGHT, image_height);
        gl.pixel_store_i32(glow::UNPACK_SKIP_IMAGES, skip_images);
        if unpack_buffer != 0 {
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, std::num::NonZeroU32::new(unpack_buffer as u32).map(glow::NativeBuffer));
        }
        gl.active_texture(active);
        Ok(texture)
    }
}

impl Program {
    /// Compiles `variant`; SimpleTex and PixelTransparency need `grain`, and `LCD_COLOUR` variants need `gba_lut`.
    pub fn compile(gl: &glow::Context, variant: Variant, grain: Option<glow::Texture>, gba_lut: Option<glow::Texture>) -> Result<Program, String> {
        let cache = ProgramCache::for_context(gl);
        Self::compile_cached(gl, &cache, variant, grain, gba_lut)
    }

    /// Compiles or loads `variant` through `cache`.
    pub fn compile_cached(
        gl: &glow::Context,
        cache: &ProgramCache,
        variant: Variant,
        grain: Option<glow::Texture>,
        gba_lut: Option<glow::Texture>,
    ) -> Result<Program, String> {
        Self::compile_stage(gl, cache, variant, Stage::Whole, grain, gba_lut)
    }

    fn compile_stage(
        gl: &glow::Context,
        cache: &ProgramCache,
        variant: Variant,
        stage: Stage,
        grain: Option<glow::Texture>,
        gba_lut: Option<glow::Texture>,
    ) -> Result<Program, String> {
        let grain = match (variant.1.uses_grain() && stage != Stage::Texels, grain) {
            (true, None) => return Err(format!("{:?} without its grain tile", variant.1)),
            (true, grain) => grain,
            (false, _) => None,
        };
        let gba_lut = match (variant.2, gba_lut) {
            (true, None) => return Err(format!("{:?} without its GBA 3D LUT", variant)),
            (true, lut) => lut,
            (false, _) => None,
        };
        let defines = variant_defines(variant)
            + match stage {
                Stage::Whole => "",
                Stage::Texels => "#define PT_TEXELS\n",
                Stage::FromTexels => "#define PT_FROM_TEXELS\n",
            };
        let vs = with_defines(VS, &defines);
        let fs = with_defines(FS, &defines);
        let program = cache.compile_or_load(gl, &vs, &fs)?;
        unsafe {
            let loc = |name: &str| gl.get_uniform_location(program, name);
            let grain = grain.map(|texture| (texture, loc("grain_tex")));
            let gba_lut = gba_lut.map(|texture| (texture, loc("gba_lut_tex")));
            let texels = [loc("pt_pix"), loc("pt_backing"), loc("pt_shade")];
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
                fx_c: loc("fx_c"),
                u_tint: loc("u_tint"),
                grain,
                gba_lut,
                texels,
                uniforms: Cell::new(UniformState::default()),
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
        let cu = compute_uniforms(self.effect, p, flip_y, active_uv);
        let next = cu.state;
        let dirty = self.uniforms.get().diff(&next, cu.has_fx_a, cu.has_fx_b, cu.has_fx_c);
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
            if dirty.samplers {
                gl.uniform_1_i32(self.tex.as_ref(), 0);
                if let Some((_, sampler)) = &self.grain {
                    gl.uniform_1_i32(sampler.as_ref(), GRAIN_UNIT as i32);
                }
                if let Some((_, sampler)) = &self.gba_lut {
                    gl.uniform_1_i32(sampler.as_ref(), GBA_LUT_UNIT as i32);
                }
                for (unit, sampler) in (TEXELS_UNIT..).zip(&self.texels) {
                    if sampler.is_some() {
                        gl.uniform_1_i32(sampler.as_ref(), unit as i32);
                    }
                }
            }
            if dirty.rect {
                gl.uniform_4_f32(self.rect.as_ref(), p.rect[0], p.rect[1], p.rect[2], p.rect[3]);
            }
            if dirty.src {
                gl.uniform_2_f32(self.src.as_ref(), sw, sh);
                gl.uniform_2_f32(self.inv_src.as_ref(), 1.0 / sw, 1.0 / sh);
            }
            if dirty.scale {
                gl.uniform_2_f32(self.scale.as_ref(), p.scale.0, p.scale.1);
                gl.uniform_2_f32(self.inv_scale.as_ref(), 1.0 / sx, 1.0 / sy);
            }
            if dirty.out_size {
                gl.uniform_2_f32(self.out_size.as_ref(), sw * p.scale.0, sh * p.scale.1);
            }
            if dirty.uv_xform {
                gl.uniform_4_f32(self.uv_xform.as_ref(), active_uv.0, uv_my, 0.0, uv_ay);
            }
            if dirty.uv_clamp {
                gl.uniform_4_f32(self.uv_clamp.as_ref(), u_lo, y_lo, u_hi, y_hi);
            }
            if dirty.scan_y {
                gl.uniform_2_f32(self.scan_y.as_ref(), y_step, y_base);
            }
            if dirty.rot {
                gl.uniform_1_i32(self.rot.as_ref(), next.rot);
            }
            if dirty.swizzle {
                gl.uniform_1_i32(self.swizzle.as_ref(), next.swizzle);
            }
            if dirty.flip_y {
                gl.uniform_1_i32(self.flip_y.as_ref(), next.flip_y);
            }
            if dirty.lines {
                gl.uniform_1_f32(self.lines.as_ref(), lines);
            }
            if dirty.tint {
                gl.uniform_3_f32(self.u_tint.as_ref(), p.tint[0], p.tint[1], p.tint[2]);
            }
            if dirty.fx_a {
                gl.uniform_4_f32(self.fx_a.as_ref(), cu.fx_a[0], cu.fx_a[1], cu.fx_a[2], cu.fx_a[3]);
            }
            if dirty.fx_b {
                gl.uniform_4_f32(self.fx_b.as_ref(), cu.fx_b[0], cu.fx_b[1], cu.fx_b[2], cu.fx_b[3]);
            }
            if dirty.fx_c {
                gl.uniform_4_f32(self.fx_c.as_ref(), cu.fx_c[0], cu.fx_c[1], cu.fx_c[2], cu.fx_c[3]);
            }
            self.uniforms.set(next);
            if let Some((grain, _)) = &self.grain {
                gl.active_texture(glow::TEXTURE0 + GRAIN_UNIT);
                gl.bind_texture(glow::TEXTURE_2D, Some(*grain));
            }
            if let Some((lut, _)) = &self.gba_lut {
                gl.active_texture(glow::TEXTURE0 + GBA_LUT_UNIT);
                gl.bind_texture(glow::TEXTURE_3D, Some(*lut));
            }
            if self.grain.is_some() || self.gba_lut.is_some() {
                gl.active_texture(glow::TEXTURE0);
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}

struct ComputedUniforms {
    state: UniformState,
    fx_a: [f32; 4],
    fx_b: [f32; 4],
    fx_c: [f32; 4],
    has_fx_a: bool,
    has_fx_b: bool,
    has_fx_c: bool,
}

fn compute_uniforms(effect: Effect, p: &Pass, flip_y: bool, active_uv: (f32, f32)) -> ComputedUniforms {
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
    let (fx_a, fx_b, fx_c, has_fx_a, has_fx_b, has_fx_c) = match effect {
        Effect::None => ([0.0; 4], [0.0; 4], [0.0; 4], false, false, false),
        Effect::Grid => {
            let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
            let a_gain = 1.0 + fade * (fx::LCD_GAIN - 1.0);
            let b_dark = fade * fx::LCD_DARK * fx::LCD_GAIN;
            ([a_gain, b_dark, 0.0, 0.0], [0.0; 4], [0.0; 4], true, false, false)
        }
        Effect::SimpleTex => {
            let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
            let avg_cover = 2.0 * fx::SIMPLETEX_GAP - fx::SIMPLETEX_GAP * fx::SIMPLETEX_GAP;
            let gain = 1.0 / (1.0 - fx::SIMPLETEX_DARK * avg_cover);
            let a_gain = 1.0 + fade * (gain - 1.0);
            let b_dark = fade * gain * fx::SIMPLETEX_DARK;
            let c_paper = fade * fx::SIMPLETEX_PAPER;
            ([a_gain, b_dark, c_paper, 0.0], [0.0; 4], [0.0; 4], true, false, false)
        }
        Effect::Scanlines | Effect::Crt => {
            let px = p.scale.1 * sh / lines;
            let px_c = px.max(0.25);
            let scan_fade = smoothstep(fx::SCAN_FADE.0, fx::SCAN_FADE.1, px);
            let scan_k = (0.5 * px_c * scan_fade) / (2.0 * fx::BEAM_EDGE);
            let halo_lod = (sh / fx::HALO_LINES).log2().max(0.0);
            ([0.5 / px_c, scan_k, scan_fade, halo_lod], [0.0; 4], [0.0; 4], true, false, false)
        }
        Effect::SoftGlow => {
            let lod = (sh / fx::SOFT_GLOW_LINES).log2().max(0.0);
            ([lod, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], true, false, false)
        }
        Effect::Smooth => {
            let len = (1.0 / (sx * sx) + 1.0 / (sy * sy)).sqrt().max(1e-6);
            ([1.0 / len, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], true, false, false)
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
            (
                [0.5 / px_c, scan_k, scan_fade, h_sharp],
                [mg, moff, fx::TRINITRON_HALO_DX / sw * active_uv.0, 0.0],
                [0.0; 4],
                true,
                true,
                false,
            )
        }
        Effect::PixelTransparency => {
            let fade = smoothstep(fx::LCD_FADE.0, fx::LCD_FADE.1, p.scale.0.min(p.scale.1));
            let tint = p.pt.backing_tint();
            let pr = p.pt_strength.params();
            (
                [tint[0], tint[1], tint[2], fade * pr.grid_opacity],
                [p.pt.white_threshold(), p.pt.bezel_scale(), fade * pr.grain, fade * pr.shadow_opacity],
                [pr.base_alpha, pr.white_alpha, pr.bezel_shadow, pr.colour_mix],
                true,
                true,
                true,
            )
        }
        Effect::CrtPhosphor => {
            let out_w = sw * p.scale.0;
            let px = p.scale.1 * sh / lines;
            let scan_fade = smoothstep(fx::PHOS_SCAN_FADE.0, fx::PHOS_SCAN_FADE.1, px);
            let mfade = smoothstep(fx::PHOS_MASK_FADE.0, fx::PHOS_MASK_FADE.1, p.scale.0.min(p.scale.1));
            let three_px = out_w >= fx::PHOS_MASK_3PX_MIN_W;
            let (mg, moff) = if three_px {
                let m = fx::PHOS_MASK_3 * mfade;
                let g = 1.0 / (1.0 - (2.0 / 3.0) * m);
                (g, (1.0 - m) * g)
            } else {
                let m = fx::PHOS_MASK_2 * mfade;
                let g = 1.0 / (1.0 - 0.5 * m);
                (g, (1.0 - m) * g)
            };
            ([scan_fade, mg, moff, if three_px { 1.0 } else { 0.0 }], [0.0; 4], [0.0; 4], true, false, false)
        }
    };
    let state = UniformState {
        initialized: true,
        rect: p.rect.map(f32::to_bits),
        src: [sw.to_bits(), sh.to_bits()],
        scale: [p.scale.0.to_bits(), p.scale.1.to_bits()],
        uv_xform: [active_uv.0.to_bits(), uv_my.to_bits(), 0.0f32.to_bits(), uv_ay.to_bits()],
        uv_clamp: [u_lo.to_bits(), y_lo.to_bits(), u_hi.to_bits(), y_hi.to_bits()],
        scan_y: [y_step.to_bits(), y_base.to_bits()],
        rot: (p.turns & 3) as i32,
        swizzle: i32::from(p.bgr),
        flip_y: i32::from(flip_y),
        lines: lines.to_bits(),
        tint: p.tint.map(f32::to_bits),
        fx_a: fx_a.map(f32::to_bits),
        fx_b: fx_b.map(f32::to_bits),
        fx_c: fx_c.map(f32::to_bits),
    };
    ComputedUniforms { state, fx_a, fx_b, fx_c, has_fx_a, has_fx_b, has_fx_c }
}

/// What a split look works out once per game pixel (`Stage::Texels`): three textures of the game picture's size in a
/// framebuffer of their own, nearest-sampled as Sharp samples the game's texture.
struct Texels {
    fbo: glow::Framebuffer,
    textures: [glow::Texture; 3],
    size: (i32, i32),
}

impl Texels {
    fn new(gl: &glow::Context, size: (i32, i32)) -> Result<Texels, String> {
        unsafe {
            let fbo = gl.create_framebuffer()?;
            let textures = [gl.create_texture()?, gl.create_texture()?, gl.create_texture()?];
            let previous = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            let formats = [(glow::RGBA8, glow::RGBA), (glow::RGBA8, glow::RGBA), (glow::RG8, glow::RG)];
            for (i, (texture, (internal, format))) in textures.into_iter().zip(formats).enumerate() {
                gl.active_texture(glow::TEXTURE0 + TEXELS_UNIT + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, size.0, size.1, 0, format, glow::UNSIGNED_BYTE, None);
                for (param, value) in [
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                    (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
                }
                gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0 + i as u32, glow::TEXTURE_2D, Some(texture), 0);
            }
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1, glow::COLOR_ATTACHMENT2]);
            let status = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, previous);
            gl.active_texture(glow::TEXTURE0);
            let texels = Texels { fbo, textures, size };
            if status != glow::FRAMEBUFFER_COMPLETE {
                texels.delete(gl);
                return Err(format!("framebuffer status {status:#x}"));
            }
            Ok(texels)
        }
    }

    /// Binds the textures from unit `TEXELS_UNIT` on; unit 0 is active afterwards.
    fn bind(&self, gl: &glow::Context) {
        unsafe {
            for (unit, texture) in (TEXELS_UNIT..).zip(self.textures) {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            }
            gl.active_texture(glow::TEXTURE0);
        }
    }

    fn delete(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            for texture in self.textures {
                gl.delete_texture(texture);
            }
        }
    }
}

/// The variants compiled so far: compiled on first use (when the menu applies a change, not per frame); one the driver
/// rejects falls back to the plain one (Crisp then shows as Sharp).
pub struct Programs {
    map: HashMap<Variant, Option<Program>>,
    cache: ProgramCache,
    /// SimpleTex's grain tile, uploaded with the first SimpleTex variant; `Err` remembers a failed upload.
    grain: Option<Result<glow::Texture, String>>,
    /// Baked 32x32x32 GBA colour 3D LUT, uploaded with the first `LCD_COLOUR` variant.
    gba_lut: Option<Result<glow::Texture, String>>,
    /// The programs of split looks, by stage and the GBA's colours (`part`); None: the driver rejected it.
    parts: HashMap<(Stage, bool), Option<Program>>,
    texels: Option<Texels>,
    /// Off: every picture is drawn whole (`set_split`).
    split: bool,
}

/// The key and variant of one stage of a split look (always Sharp): the picture part finds the GBA's colours already
/// mixed in by the per-game-pixel part.
fn part(stage: Stage, (sharpness, effect, lcd_colour): Variant) -> ((Stage, bool), Variant) {
    let lcd_colour = lcd_colour && stage == Stage::Texels;
    ((stage, lcd_colour), (sharpness, effect, lcd_colour))
}

impl Programs {
    /// Compiles the plain variant; an error carries the shader log.
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        Self::new_with_cache(gl, ProgramCache::for_context(gl))
    }

    /// Compiles the plain variant using an explicit [`ProgramCache`].
    pub fn new_with_cache(gl: &glow::Context, cache: ProgramCache) -> Result<Self, String> {
        let mut map = HashMap::new();
        map.insert(PLAIN, Some(Program::compile_cached(gl, &cache, PLAIN, None, None)?));
        Ok(Programs { map, cache, grain: None, gba_lut: None, parts: HashMap::new(), texels: None, split: true })
    }

    /// Compiles `variant`, uploading the grain tile and/or GBA 3D LUT first if needed.
    fn compile(&mut self, gl: &glow::Context, variant: Variant) -> Result<Program, String> {
        let grain = if variant.1.uses_grain() { Some(self.grain.get_or_insert_with(|| grain_texture(gl)).clone()?) } else { None };
        let gba_lut = if variant.2 { Some(self.gba_lut.get_or_insert_with(|| gba_lut_texture(gl)).clone()?) } else { None };
        Program::compile_cached(gl, &self.cache, variant, grain, gba_lut)
    }

    /// Deletes every program, the grain tile, and the GBA 3D LUT; the context must be current.
    pub fn delete(&mut self, gl: &glow::Context) {
        unsafe {
            for program in self.map.drain().filter_map(|(_, p)| p).chain(self.parts.drain().filter_map(|(_, p)| p)) {
                gl.delete_program(program.program);
            }
            if let Some(texels) = self.texels.take() {
                texels.delete(gl);
            }
            if let Some(Ok(grain)) = self.grain.take() {
                gl.delete_texture(grain);
            }
            if let Some(Ok(lut)) = self.gba_lut.take() {
                gl.delete_texture(lut);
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
        if variant.1 == Effect::PixelTransparency && variant.0 == Sharpness::Sharp {
            for stage in [Stage::Texels, Stage::FromTexels] {
                self.warm_part(gl, stage, variant);
            }
        }
    }

    /// `warm` for one stage of a split variant; true when its program is there.
    fn warm_part(&mut self, gl: &glow::Context, stage: Stage, variant: Variant) -> bool {
        let (key, of) = part(stage, variant);
        if !self.parts.contains_key(&key) {
            let compiled = self.compile_part(gl, stage, of);
            if let Err(log) = &compiled {
                eprintln!("video: shader part {stage:?} of {of:?} failed, drawing the look whole: {log}");
            }
            self.parts.insert(key, compiled.ok());
        }
        self.parts[&key].is_some()
    }

    fn compile_part(&mut self, gl: &glow::Context, stage: Stage, variant: Variant) -> Result<Program, String> {
        let grain = if stage == Stage::FromTexels { Some(self.grain.get_or_insert_with(|| grain_texture(gl)).clone()?) } else { None };
        let gba_lut = if variant.2 { Some(self.gba_lut.get_or_insert_with(|| gba_lut_texture(gl)).clone()?) } else { None };
        Program::compile_stage(gl, &self.cache, variant, stage, grain, gba_lut)
    }

    /// Off: every picture is drawn whole, as `splits` pictures were before; for tests and tools to compare the two.
    pub fn set_split(&mut self, on: bool) {
        self.split = on;
    }

    /// Does the part of the next picture that is done once per game pixel, for a look and size that have one
    /// (`splits`), into a framebuffer of its own; the answer goes to `draw`. Call it with the game texture bound on
    /// unit 0 and before anything is drawn into the framebuffer in use (which is bound again): a tiling GPU pays a
    /// store and a load for a switch in the middle of a picture. Changes the viewport; unit 0 is active afterwards.
    pub fn prepare(&mut self, gl: &glow::Context, variant: Variant, p: &Pass, from_cpu: bool) -> bool {
        if !self.split || !splits(variant, p.scale, from_cpu) {
            return false;
        }
        self.warm(gl, variant);
        if !(self.warm_part(gl, Stage::Texels, variant) && self.warm_part(gl, Stage::FromTexels, variant)) {
            return false;
        }
        let size = (p.src.0.max(1.0) as i32, p.src.1.max(1.0) as i32);
        if self.texels.as_ref().is_none_or(|t| t.size != size) {
            if let Some(old) = self.texels.take() {
                old.delete(gl);
            }
            match Texels::new(gl, size) {
                Ok(texels) => self.texels = Some(texels),
                Err(e) => {
                    eprintln!("video: no framebuffer for the per-pixel part, drawing the look whole: {e}");
                    self.split = false;
                    return false;
                }
            }
        }
        let (Some(texels), Some(Some(program))) = (&self.texels, self.parts.get(&(Stage::Texels, variant.2))) else {
            return false;
        };
        unsafe {
            let previous = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            // The values are data: nothing may blend or cut them.
            let was = [glow::BLEND, glow::SCISSOR_TEST].map(|cap| (cap, gl.is_enabled(cap)));
            for (cap, _) in was {
                gl.disable(cap);
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(texels.fbo));
            gl.viewport(0, 0, size.0, size.1);
            // Every texel is written: a tiling GPU need not load the old ones.
            gl.clear(glow::COLOR_BUFFER_BIT);
            program.draw_region(gl, &Pass { rect: [-1.0, -1.0, 1.0, 1.0], turns: 0, ..*p }, false, (1.0, 1.0));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, previous);
            for (cap, on) in was {
                if on {
                    gl.enable(cap);
                }
            }
        }
        true
    }

    /// The picture pass (`Program::draw_region`) with `variant`'s program; `prepared` is what `prepare` returned for
    /// this very pass.
    pub fn draw(&mut self, gl: &glow::Context, variant: Variant, prepared: bool, p: &Pass, flip_y: bool, active_uv: (f32, f32)) {
        if prepared {
            if let (Some(texels), Some(Some(program))) = (&self.texels, self.parts.get(&(Stage::FromTexels, false))) {
                texels.bind(gl);
                program.draw_region(gl, p, flip_y, active_uv);
                return;
            }
        }
        self.get(gl, variant).draw_region(gl, p, flip_y, active_uv);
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
            if v.1 == Effect::PixelTransparency && v.0 == Sharpness::Sharp {
                for stage in [Stage::Texels, Stage::FromTexels] {
                    let (key, of) = part(stage, *v);
                    let p = self.compile_part(gl, stage, of).map_err(|log| format!("{stage:?} of {of:?}: {log}"))?;
                    if let Some(Some(old)) = self.parts.insert(key, Some(p)) {
                        unsafe { gl.delete_program(old.program) };
                    }
                }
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
        assert_eq!(v.len(), 3 * 10 + 3 * 3);
        assert!(v.contains(&PLAIN));
        assert!(v.iter().filter(|x| x.2).all(|x| x.1.supports_lcd_colour()), "the GBA's colours with the handheld LCD effects only");
        // CRT Phosphor never requests mipmaps under any sharpness.
        for sharpness in [Sharpness::Sharp, Sharpness::Crisp, Sharpness::Soft] {
            let (mag, min) = filters((sharpness, Effect::CrtPhosphor, false));
            assert_eq!(mag, min, "CRT Phosphor must never request mipmaps");
            assert!(!matches!(min, glow::LINEAR_MIPMAP_NEAREST | glow::LINEAR_MIPMAP_LINEAR));
        }
    }

    #[test]
    fn effective_sharpness_bypasses_crisp_to_sharp_at_integer_scales_only() {
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::None, 4.0, 4.0), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::SimpleTex, 3.0, 4.0), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::Grid, 1.0, 1.0), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::Smooth, 4.0, 4.0), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::CrtPhosphor, 2.0, 2.0), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::CrtPhosphor, 3.2, 3.2), Sharpness::Crisp);
        // Effects with fractional secondary taps on `tex` keep Crisp (GL_LINEAR): SoftGlow blur & PixelTransparency shadow.
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::SoftGlow, 4.0, 4.0), Sharpness::Crisp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::PixelTransparency, 5.0, 5.0), Sharpness::Crisp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::PixelTransparency, 4.0, 4.0), Sharpness::Crisp);
        // Fractional scales keep Crisp sharp-bilinear steering.
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::None, 3.84, 3.84), Sharpness::Crisp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::PixelTransparency, 4.2667, 4.2667), Sharpness::Crisp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::None, 4.0, 4.5), Sharpness::Crisp);
        assert_eq!(effective_sharpness(Sharpness::Crisp, Effect::None, 0.5, 0.5), Sharpness::Crisp);
        // Sharp and Soft stay unchanged at every scale.
        assert_eq!(effective_sharpness(Sharpness::Sharp, Effect::None, 3.5, 3.5), Sharpness::Sharp);
        assert_eq!(effective_sharpness(Sharpness::Soft, Effect::None, 4.0, 4.0), Sharpness::Soft);
    }

    struct MockBackend {
        format: u32,
        reject_binary: bool,
        compiles: usize,
        binary_loads: usize,
        binary_retrievals: usize,
    }

    impl MockBackend {
        fn new(format: u32) -> Self {
            Self { format, reject_binary: false, compiles: 0, binary_loads: 0, binary_retrievals: 0 }
        }
    }

    impl BinaryBackend for MockBackend {
        type Program = Vec<u8>;

        fn load_binary(&mut self, format: u32, data: &[u8]) -> Option<Self::Program> {
            self.binary_loads += 1;
            if self.reject_binary || format != self.format {
                None
            } else {
                Some(data.to_vec())
            }
        }

        fn compile_source(&mut self, vertex: &str, fragment: &str, _retrievable: bool) -> Result<Self::Program, String> {
            self.compiles += 1;
            Ok(format!("BIN:{vertex}|{fragment}").into_bytes())
        }

        fn get_binary(&mut self, program: &Self::Program) -> Option<(u32, Vec<u8>)> {
            self.binary_retrievals += 1;
            Some((self.format, program.clone()))
        }
    }

    fn test_identity(vendor: &str, renderer: &str, version: &str, formats: &[u32]) -> DriverIdentity {
        DriverIdentity {
            vendor: vendor.into(),
            renderer: renderer.into(),
            version: version.into(),
            glsl_version: "OpenGL ES GLSL ES 3.00".into(),
            binary_formats: formats.to_vec(),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn program_cache_rebuilds_an_oversized_entry_without_reading_its_bytes() {
        use std::io::Read;
        use std::os::fd::{AsRawFd, FromRawFd};
        let dir = crate::testutil::TestDir::new("shader-limit");
        let id = test_identity("ARM", "Test", "v1", &[0x87F1]);
        let cache = ProgramCache::from_parts(Some(dir.to_path_buf()), id, true);
        let path = cache.entry_path("vs", "fs").unwrap();
        let old = std::fs::File::create(&path).unwrap();
        old.set_len((CACHE_HEADER_LEN + MAX_BINARY_BYTES + 1) as u64).unwrap();
        // Keep the old inode open across the atomic replacement. IN_ACCESS records reads, not stat calls.
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the watch owns the fresh descriptor and the file name is a live C string.
        let mut watch = unsafe {
            let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            assert!(fd >= 0);
            let watch = std::fs::File::from_raw_fd(fd);
            assert!(libc::inotify_add_watch(watch.as_raw_fd(), name.as_ptr(), libc::IN_ACCESS) >= 0);
            watch
        };
        let mut gl = MockBackend::new(0x87F1);
        let program = cache.compile_with_backend(&mut gl, "vs", "fs").unwrap();
        let mut events = [0; 128];
        assert_eq!(watch.read(&mut events).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(cache.compile_with_backend(&mut gl, "vs", "fs").unwrap(), program);
        assert_eq!((gl.compiles, gl.binary_loads), (1, 1));
    }

    #[test]
    fn program_cache_roundtrip_invalidation_corrupt_and_driver_rejection_fallback() {
        let dir = crate::testutil::TestDir::new("program-cache");
        let id = test_identity("ARM", "Mali-G57", "OpenGL ES 3.2 v1", &[0x87F1]);
        let cache = ProgramCache::from_parts(Some(dir.to_path_buf()), id.clone(), true);
        let mut gl = MockBackend::new(0x87F1);

        // 1. Cold miss compiles from source and writes binary atomically.
        let p1 = cache.compile_with_backend(&mut gl, "vs1", "fs1").unwrap();
        assert_eq!(gl.compiles, 1);
        assert_eq!(gl.binary_loads, 0);
        assert_eq!(gl.binary_retrievals, 1);
        let entry = cache.entry_path("vs1", "fs1").unwrap();
        assert!(entry.is_file());
        // No leftover .tmp files in cache directory.
        let leftovers: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp")).collect();
        assert!(leftovers.is_empty());

        // 2. Warm hit skips source compile completely and returns identical binary.
        let p2 = cache.compile_with_backend(&mut gl, "vs1", "fs1").unwrap();
        assert_eq!(p1, p2);
        assert_eq!(gl.compiles, 1, "cache hit must not recompile from source");
        assert_eq!(gl.binary_loads, 1);

        // 3. Changing shader source, vendor, renderer, version, or binary format invalidates key.
        assert_ne!(cache.entry_path("vs1", "fs1"), cache.entry_path("vs1", "fs2"));
        for other_id in [
            test_identity("Qualcomm", "Mali-G57", "OpenGL ES 3.2 v1", &[0x87F1]),
            test_identity("ARM", "Mali-G31", "OpenGL ES 3.2 v1", &[0x87F1]),
            test_identity("ARM", "Mali-G57", "OpenGL ES 3.2 v2", &[0x87F1]),
            test_identity("ARM", "Mali-G57", "OpenGL ES 3.2 v1", &[0x87F2]),
        ] {
            let other_cache = ProgramCache::from_parts(Some(dir.to_path_buf()), other_id, true);
            assert_ne!(cache.entry_path("vs1", "fs1"), other_cache.entry_path("vs1", "fs1"));
        }

        // 4. Corrupting a byte inside the cached file triggers clean recompile and repairs disk file.
        let mut raw = std::fs::read(&entry).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        std::fs::write(&entry, &raw).unwrap();
        let p3 = cache.compile_with_backend(&mut gl, "vs1", "fs1").unwrap();
        assert_eq!(p3, p1);
        assert_eq!(gl.compiles, 2, "corrupted binary must fall back to source compile");
        // Next load hits the repaired file cleanly.
        let p4 = cache.compile_with_backend(&mut gl, "vs1", "fs1").unwrap();
        assert_eq!(p4, p1);
        assert_eq!(gl.compiles, 2);

        // 5. Driver rejects a checksum-valid binary (e.g. driver microcode update): recompile fallback succeeds.
        gl.reject_binary = true;
        let p5 = cache.compile_with_backend(&mut gl, "vs1", "fs1").unwrap();
        assert_eq!(p5, p1);
        assert_eq!(gl.compiles, 3, "driver-rejected binary must fall back to source compile");

        // 6. Missing GL extension (`supported = false`): compiles directly without touching disk or binary API.
        let unsupported = ProgramCache::from_parts(Some(dir.to_path_buf()), id, false);
        let mut gl2 = MockBackend::new(0x87F1);
        unsupported.compile_with_backend(&mut gl2, "vs1", "fs1").unwrap();
        assert_eq!(gl2.compiles, 1);
        assert_eq!(gl2.binary_loads, 0);
        assert_eq!(gl2.binary_retrievals, 0);
    }

    #[test]
    fn uniform_dirty_cache_skips_unchanged_uploads_in_steady_state() {
        let mut pass = Pass {
            rect: [-1.0, -1.0, 1.0, 1.0],
            src: (240.0, 160.0),
            scale: (4.0, 4.0),
            turns: 0,
            bgr: false,
            lines: 160.0,
            pt: crate::picture_fx::pt_profile("gba"),
            pt_strength: crate::picture_fx::PtStrength::Authentic,
            tint: [1.0, 1.0, 1.0],
        };
        let empty = UniformState::default();
        let c1 = compute_uniforms(Effect::PixelTransparency, &pass, false, (1.0, 1.0));
        let d1 = empty.diff(&c1.state, c1.has_fx_a, c1.has_fx_b, c1.has_fx_c);
        assert!(d1.count() >= 16, "first draw must upload all uniforms including fx_c, got {}", d1.count());
        assert!(c1.has_fx_c && d1.fx_c);
        assert_eq!(c1.fx_c, [crate::picture_fx::PT_BASE_ALPHA, crate::picture_fx::PT_WHITE_ALPHA, crate::picture_fx::PT_BEZEL_SHADOW, 1.0]);

        // Identical frame uploads 0 uniforms.
        let c2 = compute_uniforms(Effect::PixelTransparency, &pass, false, (1.0, 1.0));
        let d2 = c1.state.diff(&c2.state, c2.has_fx_a, c2.has_fx_b, c2.has_fx_c);
        assert_eq!(d2.count(), 0, "steady-state draw must upload 0 redundant uniforms");

        // Changing only u_tint uploads exactly 1 uniform.
        pass.tint = [0.95, 0.82, 0.65];
        let c3 = compute_uniforms(Effect::PixelTransparency, &pass, false, (1.0, 1.0));
        let d3 = c2.state.diff(&c3.state, c3.has_fx_a, c3.has_fx_b, c3.has_fx_c);
        assert!(d3.tint);
        assert_eq!(d3.count(), 1, "changing only tint must upload only u_tint");

        // Changing pt_strength updates fx_a, fx_b, and fx_c (colour_mix = 0.35 for Subtle).
        pass.pt_strength = crate::picture_fx::PtStrength::Subtle;
        let c4 = compute_uniforms(Effect::PixelTransparency, &pass, false, (1.0, 1.0));
        let d4 = c3.state.diff(&c4.state, c4.has_fx_a, c4.has_fx_b, c4.has_fx_c);
        assert!(d4.fx_a && d4.fx_b && d4.fx_c, "changing pt_strength must dirty fx_a, fx_b and fx_c");
        assert_eq!(d4.count(), 3, "changing only pt_strength uploads exactly fx_a, fx_b and fx_c");
        assert!((c4.fx_c[3] - 0.35).abs() < 1e-6, "Subtle colour_mix must be 0.35, got {}", c4.fx_c[3]);
    }

    #[test]
    fn file_source_rule_shader_program_cache() {
        let dir = crate::testutil::TestDir::new("shader-cache-faults");
        let id = test_identity("TestVendor", "TestGPU", "OpenGL ES 3.2", &[0x87F1]);
        let cache = ProgramCache::from_parts(Some(dir.to_path_buf()), id, true);
        let seed_path = cache.entry_path("vs-fault", "fs-fault").unwrap();
        let mut seed_gl = MockBackend::new(0x87F1);
        let expected = cache.compile_with_backend(&mut seed_gl, "vs-fault", "fs-fault").unwrap();
        let seed_bytes = std::fs::read(&seed_path).unwrap();

        for (label, bytes) in crate::file_faults::faults(&seed_bytes) {
            std::fs::remove_file(&seed_path).ok();
            if let Some(b) = bytes {
                std::fs::write(&seed_path, b).unwrap();
            }
            let mut gl = MockBackend::new(0x87F1);
            let prog = cache.compile_with_backend(&mut gl, "vs-fault", "fs-fault").unwrap();
            assert_eq!(prog, expected, "fault {label} must always produce a valid program");
            if label == "valid" {
                assert_eq!(gl.compiles, 0, "valid cache file must hit without recompiling");
                assert_eq!(gl.binary_loads, 1);
            } else {
                assert_eq!(gl.compiles, 1, "fault {label} must fall back to clean source compile");
            }
        }
    }
}
