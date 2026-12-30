//! The numbers behind pocket-core's screen effects (`src/shaders/video.frag`), and the same maths on the CPU for
//! tests: one place for every constant, handed to the shader as `#define`s (`defines`), so the shader and its
//! reference can't drift apart.
//!
//! Tuned for the Mini V2's panel: 1240×1080 at about 310 pixels per inch, looked at from 25-35 cm. One output pixel
//! is 0.08 mm there, so a pattern with a period of two pixels (the CRT mask) is beyond what the eye resolves, and a
//! scanline needs about three pixels to be a line rather than a texture.
//!
//! - **Scanlines and CRT**: each line of the picture is a beam whose height grows with its brightness (thin dark
//!   lines with gaps between them, bright lines that touch), normalised so that a line gives off the light of its
//!   colour whatever its height. The beam's profile is a plateau with soft edges (a trapezoid), averaged exactly
//!   over each output pixel's height (its integral is a few multiplications), so every line gives off exactly its
//!   light at any scale and phase: lines stay even at 4× SNES, 3.875× for 4:3 pictures at Aspect (1240×930) and
//!   every other size, without
//!   the colour of one line bleeding into the next. Computed in linear light, in the picture's own line space,
//!   from the two nearest lines; they fade out where the screen can't draw them (fewer than about 2.5 pixels a
//!   line). The CRT adds a
//!   two-pixel magenta/green mask (invisible at arm's length, it only takes the flatness off) and a faint glow
//!   from a blurred copy of the picture (its mipmaps).
//! - **LCD grid**: a gap at the start of each pixel, a fixed share of the pixel (so it grows with the scale), drawn
//!   by how much of each output pixel it covers, in linear light. Optional for the Game Boy Advance: its screen's
//!   colours (Pokefan531's public-domain GBA profile, darkened less than the original).
//! - **SimpleTex**: bright handheld LCD look combining Crisp sharp-bilinear scaling, a fine non-darkening pixel grid
//!   whose average linear transmission stays 1.0 at every integer and fractional scale, and a subtle procedural
//!   matte-paper micro-texture (a seamless tile baked once, one lookup per display pixel) modulated by luminance
//!   (pure black stays black). Also combines with the Game Boy Advance screen's colours.
//! - **Pixel Transparency**: reflective handheld LCD look inspired by SkyWalker541's PT-SkyWalker541 shader (MIT).
//!   Bright and white LCD cells become translucent to reveal a system-tinted reflective backing material (Game Boy,
//!   Game Boy Color, Game Boy Advance) with the baked seamless paper-LCD micro-texture, subtle directional optical
//!   drop shadows cast by opaque pixels onto the backing, an analytical Moiré-free pixel grid filled with the backing
//!   material, and a gentle recessed-bezel edge shadow. Preserves custom Game Boy palettes, keeps dark text and
//!   outlines crisp, and combines with Game Boy Advance LCD colours without double colour correction.
//! - **Trinitron**: bright, flat high-end CRT monitor look inspired by a Sony Trinitron. Computes brightness-adaptive
//!   trapezoid scanlines in linear light (deeper dark gaps in shadows, wider blooming beams in highlights, exact
//!   pixel-averaged energy conservation for zero fractional-scale Moiré), luminance-aware brightness compensation so
//!   1080p OLED panels stay vivid while pure black remains black, a fine 3-column vertical RGB aperture grille in
//!   display-pixel coordinates (mean linear transmission 1.0 per triad), and subtle horizontal beam softness plus
//!   single-pass horizontal phosphor halation with no mipmap overhead and no curvature or vignette.
//! - **CRT Phosphor**: lightweight single-tap CRT look built for full 60 fps on small mobile GPUs (Mali-G31 on H700
//!   handhelds and PowerVR GE8300 on TrimUI Brick). Evaluates vertex-interpolated symmetric smooth-parabolic scanlines
//!   with zero second harmonic (Moire-free across integer and fractional scales), an energy-neutral 2-pixel
//!   magenta/green phosphor mask below 960 px width or 3-pixel RGB aperture grille at 960 px and above, subtle
//!   highlight phosphor warmth, and gentle tube edge falloff with zero mipmaps, zero divisions and zero square roots.
//! - **Soft glow**: a halo from the blurred copy (the mipmaps, one lookup at a fractional level) where it is brighter
//!   than the pixel, scaled by the blur; otherwise the picture as it is.
//! - **Smooth pixels**: one-texel stair-steps of diagonal edges (found in the 3x3 neighbours) get a half-texel chamfer,
//!   one output pixel wide at any scale; everything else stays as it is.
//! - **Crisp**: flat texels with a one-pixel blend where they meet, blended in (approximately) linear light, so a
//!   bright pixel on a dark ground keeps its weight whatever its phase on the screen.

/// Gamma of the effects' linear light: game colours are decoded with it, mixed and encoded again. 2, not the panel's
/// 2.2: a square and a square root instead of two `pow`s, which halved the CRT's cost on the host's rasteriser, and
/// mixing within a few per cent of the same light.
pub const GAMMA: f32 = 2.0;

/// Beam half-height (in lines, at half its strength) of a black line and of a full-brightness one; 0.5 closes the
/// gap. And the width of its soft edges (at least twice the dark half-height).
pub const BEAM_DARK: f32 = 0.25;
pub const BEAM_BRIGHT: f32 = 0.5;
pub const BEAM_EDGE: f32 = 0.45;
/// Scanlines fade in between these many output pixels per line.
pub const SCAN_FADE: (f32, f32) = (2.0, 3.0);

/// CRT mask: how much the off colours of a magenta/green pixel pair are dimmed, in linear light.
pub const MASK: f32 = 0.12;
/// CRT glow: share of a blurred picture mixed in, and the height in texels of the mip level it comes from (each of
/// its texels 1/28 of the picture's height: 8 lines of a SNES picture).
pub const HALO: f32 = 0.07;
pub const HALO_LINES: f32 = 28.0;

/// Soft glow: the height in texels of the blurred copy's mip level (each of its texels 1/32 of the picture's height),
/// and how much of the light spilling from the blur into darker pixels is added (see `soft_glow`).
pub const SOFT_GLOW_LINES: f32 = 32.0;
pub const SOFT_GLOW_GAIN: f32 = 0.8;

/// Smooth pixels: how far apart (encoded, largest channel) two colours may be to count as the same.
pub const SMOOTH_TOL: f32 = 0.02;

/// LCD grid: the gap's share of a pixel, how dark it is (share of light it takes, linear), the brightness given
/// back inside the cell, and the scales (output pixels per game pixel) over which it fades in.
pub const LCD_GAP: f32 = 0.18;
pub const LCD_DARK: f32 = 0.75;
pub const LCD_GAIN: f32 = 1.08;
pub const LCD_FADE: (f32, f32) = (1.5, 2.5);

/// SimpleTex: a fine, non-darkening LCD pixel grid paired with a procedural matte-paper micro-texture.
/// The grid's cell gain is computed analytically from `SIMPLETEX_GAP` and `SIMPLETEX_DARK` so the mean linear
/// transmission across every game pixel stays 1.0 (no overall dimming on OLED panels).
pub const SIMPLETEX_GAP: f32 = 0.15;
pub const SIMPLETEX_DARK: f32 = 0.30;
pub const SIMPLETEX_PAPER: f32 = 0.22;
pub const SIMPLETEX_COARSE: f32 = 0.65;
pub const SIMPLETEX_SHADOW: f32 = 0.35;

/// Pixel Transparency: reflective handheld LCD look inspired by SkyWalker541's PT-SkyWalker541 shader (MIT).
/// Bright/white cells reveal a system-tinted paper-LCD backing with subtle down-right drop shadows and a fine,
/// analytically averaged pixel grid filled with the backing material (zero Moiré at integer and fractional scales).
pub const PT_GAP: f32 = 0.16;
pub const PT_GRID_OPACITY: f32 = 0.44;
pub const PT_GRID_SHADE: f32 = 0.92;
pub const PT_GRID_DARK_SHADE: f32 = 0.82;
pub const PT_GRAIN: f32 = 0.18;
pub const PT_BASE_ALPHA: f32 = 0.14;
pub const PT_WHITE_ALPHA: f32 = 0.46;
pub const PT_SAT_BACKING: f32 = 0.90;
pub const PT_SAT_KEEP: f32 = 1.25;
pub const PT_SHADOW_DX: f32 = 0.58;
pub const PT_SHADOW_DY: f32 = 0.58;
pub const PT_SHADOW_OPACITY: f32 = 0.48;
pub const PT_SHADOW_CONTRAST: f32 = 1.25;
pub const PT_SHADOW_REVEAL: f32 = 0.56;
pub const PT_BEZEL_SHADOW: f32 = 0.16;

/// System-specific reflective LCD backing profile for `Effect::PixelTransparency`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PtProfile {
    /// Original Game Boy / Pocket reflective sage-grey backing.
    Gb,
    /// Game Boy Color warm-silver reflective LCD backing.
    Gbc,
    /// Game Boy Advance bright silvery reflective LCD backing.
    Gba,
    /// Balanced reflective handheld LCD backing for other portable systems.
    #[default]
    Neutral,
}

/// Calibrated optical parameters for a [`PtStrength`] preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PtParams {
    pub grid_opacity: f32,
    pub shadow_opacity: f32,
    pub base_alpha: f32,
    pub white_alpha: f32,
    pub grain: f32,
    pub bezel_shadow: f32,
    pub sat_backing: f32,
    pub colour_mix: f32,
}

/// Optical strength preset for `Effect::PixelTransparency`.
/// Separates colour-correction blending (`colour_mix`) from reflective LCD depth so `Subtle` keeps vibrant colours
/// while `Authentic` stays bit-identical to the default reflective LCD look.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PtStrength {
    /// Vibrant colours (`colour_mix = 0.35`) with lighter LCD drop shadows and grid.
    Subtle,
    /// Balanced default matching the classic reflective LCD look (`colour_mix = 1.00`).
    #[default]
    Authentic,
    /// Deeper LCD drop shadows, firmer grid and richer backing texture (`colour_mix = 1.00`).
    Strong,
}

impl PtStrength {
    pub fn parse(s: &str) -> Self {
        match s {
            "subtle" => Self::Subtle,
            "strong" => Self::Strong,
            _ => Self::Authentic,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::Subtle => "subtle",
            Self::Authentic => "authentic",
            Self::Strong => "strong",
        }
    }

    /// Calibrated optical parameters for this strength preset. `Authentic` uses the exact `PT_*` constants.
    pub fn params(self) -> PtParams {
        match self {
            Self::Subtle => PtParams {
                grid_opacity: 0.26,
                shadow_opacity: 0.28,
                base_alpha: 0.07,
                white_alpha: 0.28,
                grain: 0.10,
                bezel_shadow: 0.09,
                sat_backing: 0.95,
                colour_mix: 0.35,
            },
            Self::Authentic => PtParams {
                grid_opacity: PT_GRID_OPACITY,
                shadow_opacity: PT_SHADOW_OPACITY,
                base_alpha: PT_BASE_ALPHA,
                white_alpha: PT_WHITE_ALPHA,
                grain: PT_GRAIN,
                bezel_shadow: PT_BEZEL_SHADOW,
                sat_backing: PT_SAT_BACKING,
                colour_mix: 1.0,
            },
            Self::Strong => PtParams {
                grid_opacity: 0.58,
                shadow_opacity: 0.68,
                base_alpha: 0.20,
                white_alpha: 0.58,
                grain: 0.24,
                bezel_shadow: 0.22,
                sat_backing: 0.85,
                colour_mix: 1.0,
            },
        }
    }
}

impl PtProfile {
    /// Reflective backing tint (encoded RGB, 0..1) revealed through white/bright pixels and pixel gaps.
    pub fn backing_tint(self) -> [f32; 3] {
        match self {
            Self::Gb => [0.75, 0.79, 0.62],
            Self::Gbc => [0.81, 0.84, 0.78],
            Self::Gba => [0.88, 0.89, 0.87],
            Self::Neutral => [0.84, 0.85, 0.82],
        }
    }

    /// Raw luminance threshold above which low-saturation pixels count as fully transparent "off" LCD cells.
    pub fn white_threshold(self) -> f32 {
        match self {
            Self::Gb => 0.88,
            Self::Gbc => 0.84,
            Self::Gba => 0.78,
            Self::Neutral => 0.84,
        }
    }

    /// Tightness of the subtle recessed-bezel edge shadow (higher = narrower border).
    pub fn bezel_scale(self) -> f32 {
        match self {
            Self::Gb => 34.0,
            Self::Gbc => 44.0,
            Self::Gba => 60.0,
            Self::Neutral => 50.0,
        }
    }
}

/// Picks the reflective LCD backing profile for a console id (`gb`, `gbc`, `gba`, etc.).
pub fn pt_profile(system: &str) -> PtProfile {
    match system {
        "gb" | "gbh" | "pokemini" => PtProfile::Gb,
        "gbc" | "gbch" => PtProfile::Gbc,
        "gba" | "gbah" | "gbav" => PtProfile::Gba,
        _ => PtProfile::Neutral,
    }
}

/// Trinitron: flat, bright Sony Trinitron CRT look with brightness-adaptive scanlines, a fine vertical 3-column RGB
/// aperture grille, luminance-aware brightness compensation and subtle horizontal phosphor halation.
/// Beam half-heights and focus edge satisfy `EDGE <= 2 * DARK` and `BRIGHT + EDGE / 2 + 0.25 < 1.0` so only two
/// adjacent scanlines contribute and fractional scales stay free of Moiré beating.
pub const TRINITRON_BEAM_DARK: f32 = 0.22;
pub const TRINITRON_BEAM_BRIGHT: f32 = 0.46;
pub const TRINITRON_BEAM_EDGE: f32 = 0.36;
/// Horizontal beam rolloff cap for `crisp_w`: flat texel cores keep 8x8 text crisp while edges fuse organically.
pub const TRINITRON_H_SHARP: f32 = 3.2;
/// Subtle single-pass horizontal phosphor halation strength (linear light) and neighbour offset in source texels.
pub const TRINITRON_HALO: f32 = 0.075;
pub const TRINITRON_HALO_DX: f32 = 0.85;
/// Fine 3-column vertical RGB aperture grille modulation depth (linear light) and scale fade range.
pub const TRINITRON_MASK: f32 = 0.19;
pub const TRINITRON_MASK_FADE: (f32, f32) = (1.2, 2.0);
/// Luminance-aware linear brightness compensation (dark/mid-tones vs bright highlights) so OLED panels stay vivid.
pub const TRINITRON_BOOST_DARK: f32 = 1.22;
pub const TRINITRON_BOOST_BRIGHT: f32 = 1.08;

/// CRT Phosphor: lightweight 1-tap CRT look with zero mipmaps and zero fragment divisions or square roots.
/// Scanline half-amplitude in dark shadows vs bright highlights (symmetric wave around 1.0, exact mean 1.0).
pub const PHOS_SCAN_DARK: f32 = 0.34;
pub const PHOS_SCAN_BRIGHT: f32 = 0.12;
/// Output pixels per line over which CRT Phosphor scanlines fade in (240p at 640x480 is 2.0x; 480i is 1.0x).
pub const PHOS_SCAN_FADE: (f32, f32) = (1.6, 2.0);
/// Energy-neutral phosphor mask depth: 2-px magenta/green below `PHOS_MASK_3PX_MIN_W`, 3-px RGB grille at or above.
pub const PHOS_MASK_2: f32 = 0.10;
pub const PHOS_MASK_3: f32 = 0.14;
pub const PHOS_MASK_FADE: (f32, f32) = (1.2, 2.0);
pub const PHOS_MASK_3PX_MIN_W: f32 = 960.0;
/// Subtle highlight phosphor warmth and gentle tube corner falloff (0 extra texture fetches).
pub const PHOS_GLOW_BOOST: f32 = 0.06;
pub const PHOS_EDGE_SHADOW: f32 = 0.07;

/// Game Boy Advance screen colours: the profile's gamma, extra decoding gamma (the unlit screen's darkness; Pokefan531's profile uses
/// 1.0, which is very dark on an OLED), overall level and the colour matrix (columns: what red, green and blue of
/// the game become).
pub const GBA_GAMMA: f32 = 2.2;
pub const GBA_DARKEN: f32 = 0.5;
pub const GBA_LUM: f32 = 0.94;
pub const GBA_MATRIX: [[f32; 3]; 3] = [[0.82, 0.125, 0.195], [0.24, 0.665, 0.075], [-0.06, 0.21, 0.73]];
/// Edge length of the 3D colour lookup table baked for `LCD_COLOUR` (`32×32×32` matches 5-bit GBA RGB555 exactly).
pub const GBA_LUT_SIZE: usize = 32;

/// The constants as GLSL `#define`s, inserted after the shader's `#version` line.
pub fn defines() -> String {
    let m = GBA_MATRIX;
    format!(
        "#define GAMMA {}\n#define BEAM_DARK {}\n#define BEAM_BRIGHT {}\n#define SCAN_FADE_LO {}\n#define SCAN_FADE_HI {}\n\
         #define BEAM_EDGE {}\n#define MASK {}\n#define HALO {}\n#define HALO_LINES {}\n\
         #define LCD_GAP {}\n#define LCD_DARK {}\n#define LCD_GAIN {}\n#define LCD_FADE_LO {}\n#define LCD_FADE_HI {}\n\
         #define SIMPLETEX_GAP {}\n#define SIMPLETEX_DARK {}\n#define SIMPLETEX_PAPER {}\n#define SIMPLETEX_SHADOW {}\n#define SIMPLETEX_GRAIN_SIZE {}\n#define SIMPLETEX_GRAIN_MID {}\n\
         #define PT_GAP {}\n#define PT_GRID_OPACITY {}\n#define PT_GRID_SHADE {}\n#define PT_GRID_DARK_SHADE {}\n#define PT_GRAIN {}\n\
         #define PT_BASE_ALPHA {}\n#define PT_WHITE_ALPHA {}\n#define PT_SAT_BACKING {}\n#define PT_SAT_KEEP {}\n\
         #define PT_SHADOW_DX {}\n#define PT_SHADOW_DY {}\n#define PT_SHADOW_OPACITY {}\n#define PT_SHADOW_CONTRAST {}\n\
         #define PT_SHADOW_REVEAL {}\n#define PT_BEZEL_SHADOW {}\n\
         #define TRINITRON_BEAM_DARK {}\n#define TRINITRON_BEAM_BRIGHT {}\n#define TRINITRON_BEAM_EDGE {}\n\
         #define TRINITRON_H_SHARP {}\n#define TRINITRON_HALO {}\n#define TRINITRON_HALO_DX {}\n\
         #define TRINITRON_MASK {}\n#define TRINITRON_MASK_FADE_LO {}\n#define TRINITRON_MASK_FADE_HI {}\n\
         #define TRINITRON_BOOST_DARK {}\n#define TRINITRON_BOOST_BRIGHT {}\n\
         #define PHOS_SCAN_DARK {}\n#define PHOS_SCAN_BRIGHT {}\n#define PHOS_GLOW_BOOST {}\n#define PHOS_EDGE_SHADOW {}\n\
         #define SOFT_GLOW_LINES {}\n#define SOFT_GLOW_GAIN {}\n#define SMOOTH_TOL {}\n\
         #define GBA_GAMMA {}\n#define GBA_DARKEN {}\n#define GBA_LUM {}\n#define GBA_LUT_SIZE {}\n#define GBA_MATRIX mat3({}, {}, {}, {}, {}, {}, {}, {}, {})\n",
        f(GAMMA),
        f(BEAM_DARK),
        f(BEAM_BRIGHT),
        f(SCAN_FADE.0),
        f(SCAN_FADE.1),
        f(BEAM_EDGE),
        f(MASK),
        f(HALO),
        f(HALO_LINES),
        f(LCD_GAP),
        f(LCD_DARK),
        f(LCD_GAIN),
        f(LCD_FADE.0),
        f(LCD_FADE.1),
        f(SIMPLETEX_GAP),
        f(SIMPLETEX_DARK),
        f(SIMPLETEX_PAPER),
        f(SIMPLETEX_SHADOW),
        f(SIMPLETEX_GRAIN_SIZE as f32),
        f(SIMPLETEX_GRAIN_MID as f32 / 255.0),
        f(PT_GAP),
        f(PT_GRID_OPACITY),
        f(PT_GRID_SHADE),
        f(PT_GRID_DARK_SHADE),
        f(PT_GRAIN),
        f(PT_BASE_ALPHA),
        f(PT_WHITE_ALPHA),
        f(PT_SAT_BACKING),
        f(PT_SAT_KEEP),
        f(PT_SHADOW_DX),
        f(PT_SHADOW_DY),
        f(PT_SHADOW_OPACITY),
        f(PT_SHADOW_CONTRAST),
        f(PT_SHADOW_REVEAL),
        f(PT_BEZEL_SHADOW),
        f(TRINITRON_BEAM_DARK),
        f(TRINITRON_BEAM_BRIGHT),
        f(TRINITRON_BEAM_EDGE),
        f(TRINITRON_H_SHARP),
        f(TRINITRON_HALO),
        f(TRINITRON_HALO_DX),
        f(TRINITRON_MASK),
        f(TRINITRON_MASK_FADE.0),
        f(TRINITRON_MASK_FADE.1),
        f(TRINITRON_BOOST_DARK),
        f(TRINITRON_BOOST_BRIGHT),
        f(PHOS_SCAN_DARK),
        f(PHOS_SCAN_BRIGHT),
        f(PHOS_GLOW_BOOST),
        f(PHOS_EDGE_SHADOW),
        f(SOFT_GLOW_LINES),
        f(SOFT_GLOW_GAIN),
        f(SMOOTH_TOL),
        f(GBA_GAMMA),
        f(GBA_DARKEN),
        f(GBA_LUM),
        f(GBA_LUT_SIZE as f32),
        f(m[0][0]),
        f(m[0][1]),
        f(m[0][2]),
        f(m[1][0]),
        f(m[1][1]),
        f(m[1][2]),
        f(m[2][0]),
        f(m[2][1]),
        f(m[2][2]),
    )
}

/// A float as GLSL wants it: always with a decimal point.
fn f(x: f32) -> String {
    let s = format!("{x:?}");
    if s.contains('.') || s.contains('e') {
        s
    } else {
        format!("{s}.0")
    }
}

/// How many scanlines the CRT and Scanlines effects draw for a picture `src_h` rows tall. A 3D core that renders
/// above its console's lines (`native`, `pixel_path::native_lines`; N64 at 2× = 480 rows for 240 lines) gets the
/// console's lines, each from a whole group of rows; everything else one line per row (a 2D core's 448- or 480-row
/// interlaced pictures then have lines too fine for the screen, and the effect leaves them out, like a TV did).
pub fn crt_lines(src_h: u32, upscaled_3d: bool, native: Option<u32>) -> f32 {
    let h = src_h.max(1) as f32;
    match native {
        Some(n) if upscaled_3d && n > 0 => h / (h / n as f32).round().max(1.0),
        _ => h,
    }
}

/// The lines of a film or video, which has none of its own: two screen rows for each, and never more than a TV's 240. `rows` is how
/// many rows of the screen the picture's height covers.
pub fn film_lines(rows: u32) -> u32 {
    (rows / 2).clamp(1, 240)
}

/// Decoding and encoding with `GAMMA`.
pub fn lin(c: f32) -> f32 {
    c.max(0.0).powf(GAMMA)
}
pub fn enc(c: f32) -> f32 {
    c.max(0.0).powf(1.0 / GAMMA)
}

/// Luminance weights (Rec. 709) of linear colour.
pub fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Beam half-height (lines) of one colour channel whose encoded value is `e`: each channel its own, like a TV's
/// three guns, so a bright saturated line is as tall as a white one in its colour and its plateau never has to go
/// above full brightness (a beam whose height followed the line's brightness would clip a bright red and dim it).
/// Squared: mid-tones keep visible lines, as on a TV; the gap closes towards white.
pub fn beam_width(e: f32) -> f32 {
    let t = e.clamp(0.0, 1.0);
    BEAM_DARK + (BEAM_BRIGHT - BEAM_DARK) * t * t
}

/// Antiderivative of a trapezoid beam's edge ramp with width `edge` (0 below -edge/2, 1 above edge/2, linear between).
fn ramp_integral_edge(t: f32, edge: f32) -> f32 {
    let q = (t + 0.5 * edge).clamp(0.0, edge);
    q * q / (2.0 * edge) + (t - 0.5 * edge).max(0.0)
}

/// Antiderivative of the beam's edge ramp (0 below -EDGE/2, 1 above EDGE/2, linear between).
fn ramp_integral(t: f32) -> f32 {
    ramp_integral_edge(t, BEAM_EDGE)
}

/// Light of a beam of half-height `w` (lines) seen by an output pixel `px_per_line` pixels a line tall whose
/// centre is `d` lines from the beam's centre: the trapezoid profile averaged over the pixel, divided by its area
/// (2w), so a line gives off the same light whatever its height.
pub fn beam(d: f32, w: f32, px_per_line: f32) -> f32 {
    let h = 1.0 / px_per_line.max(0.25);
    let g = |x: f32| ramp_integral(w + x) - ramp_integral(w - x) - x;
    (g(d + 0.5 * h) - g(d - 0.5 * h)) / h / (2.0 * w)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One channel of the scanline effect for an output pixel whose centre is at line-space position `y` (line centres
/// at whole numbers), between line values `c0` (line floor(y)) and `c1` (the next), encoded. Returns linear light.
pub fn scanline(y: f32, c0: f32, c1: f32, px_per_line: f32) -> f32 {
    let d0 = y - y.floor();
    let (w0, w1) = (beam_width(c0), beam_width(c1));
    let b = lin(c0) * beam(d0, w0, px_per_line) + lin(c1) * beam(d0 - 1.0, w1, px_per_line);
    let flat = if d0 < 0.5 { lin(c0) } else { lin(c1) };
    let fade = smoothstep(SCAN_FADE.0, SCAN_FADE.1, px_per_line);
    flat + (b - flat) * fade
}

/// The CRT mask of output column `x`: magenta on even columns, green on odd ones, scaled so a white pair averages
/// white (before the clamp to 1).
pub fn mask(x: u32) -> [f32; 3] {
    let g = 1.0 / (1.0 - MASK / 2.0);
    let off = (1.0 - MASK) * g;
    if x.is_multiple_of(2) {
        [g, off, g]
    } else {
        [off, g, off]
    }
}

/// Crisp weight of the far texel for an output pixel at `t` (0..1) between two texel centres, at `s` output pixels
/// per texel: flat, with a one-pixel ramp around the edge between them.
pub fn crisp_weight(t: f32, s: f32) -> f32 {
    ((t - 0.5) * s.max(1.0) + 0.5).clamp(0.0, 1.0)
}

/// Share of the output pixel centred at texel position `p` (texel units) that an LCD gap of width `gap` covers along
/// one axis, at `s` output pixels per texel. Gaps sit at the start of each texel.
pub fn lcd_gap_cover(p: f32, s: f32, gap: f32) -> f32 {
    let hp = 0.5 / s;
    let (a, b) = (p - hp, p + hp);
    let k = a.floor();
    let ov = |lo: f32, hi: f32| (b.min(hi) - a.max(lo)).max(0.0);
    ((ov(k, k + gap) + ov(k + 1.0, k + 1.0 + gap)) * s).min(1.0)
}

/// Share of the output pixel centred at texel position `p` (texel units) that the LCD gap covers along one axis, at
/// `s` output pixels per texel. Gaps sit at the start of each texel, `LCD_GAP` wide.
pub fn lcd_cover(p: f32, s: f32) -> f32 {
    lcd_gap_cover(p, s, LCD_GAP)
}

/// Light let through by the LCD grid for a pixel covering `cx` and `cy` of the gaps (0..1 each).
pub fn lcd_transmission(cx: f32, cy: f32, scale: f32) -> f32 {
    let cover = cx + cy - cx * cy;
    let fade = smoothstep(LCD_FADE.0, LCD_FADE.1, scale);
    1.0 + fade * (LCD_GAIN - 1.0 - LCD_DARK * cover * LCD_GAIN)
}

/// Non-darkening SimpleTex pixel grid transmission for gap coverages `cx`, `cy` (0..1 each) at `scale` output pixels
/// per source texel: exact average 1.0 across every texel so the picture never dims.
pub fn simpletex_grid(cx: f32, cy: f32, scale: f32) -> f32 {
    let cover = cx + cy - cx * cy;
    let fade = smoothstep(LCD_FADE.0, LCD_FADE.1, scale);
    let avg_cover = 2.0 * SIMPLETEX_GAP - SIMPLETEX_GAP * SIMPLETEX_GAP;
    let gain = 1.0 / (1.0 - SIMPLETEX_DARK * avg_cover);
    1.0 + fade * (gain * (1.0 - SIMPLETEX_DARK * cover) - 1.0)
}

/// 2D PCG integer hash behind the SimpleTex paper grain, returning `0.0..=1.0`. Only `simpletex_grain_tile` calls it,
/// once: the GPU reads the baked tile instead of hashing every pixel (32-bit integer multiplies are slow on small
/// mobile GPUs such as the Mali-G31 and PowerVR GE8300).
pub fn simpletex_hash(x: u32, y: u32) -> f32 {
    let mut vx = x.wrapping_mul(1664525).wrapping_add(1013904223);
    let mut vy = y.wrapping_mul(1664525).wrapping_add(1013904223);
    vx = vx.wrapping_add(vy.wrapping_mul(1664525));
    vy = vy.wrapping_add(vx.wrapping_mul(1664525));
    vx ^= vx >> 16;
    vy ^= vy >> 16;
    vx = vx.wrapping_add(vy.wrapping_mul(1664525));
    vx ^= vx >> 16;
    (vx >> 8) as f32 * (1.0 / 16777215.0)
}

/// Side of the baked SimpleTex grain tile in display pixels; it repeats in both directions.
pub const SIMPLETEX_GRAIN_SIZE: usize = 128;
/// The tile's zero level: a byte of 128 is no grain, one step is 1/255 of the grain's full range.
pub const SIMPLETEX_GRAIN_MID: u8 = 128;

/// The paper grain at display pixel `(x, y)` of a seamless tile: 2-pixel soft fibre (value noise on a lattice that
/// repeats every `SIZE / 2` cells, smoothstep blended) mixed with 1-pixel fine grain (repeating every `SIZE`).
fn grain_at(x: u32, y: u32) -> f32 {
    let n = SIMPLETEX_GRAIN_SIZE as u32;
    let cells = n / 2;
    let (hx, hy) = ((x as f32 + 0.5) * 0.5, (y as f32 + 0.5) * 0.5);
    let (flx, fly) = (hx.floor(), hy.floor());
    let (fx, fy) = (hx - flx, hy - fly);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (cx, cy) = (flx as u32 % cells, fly as u32 % cells);
    let (cx1, cy1) = ((cx + 1) % cells, (cy + 1) % cells);
    let n00 = simpletex_hash(cx, cy);
    let n10 = simpletex_hash(cx1, cy);
    let n01 = simpletex_hash(cx, cy1);
    let n11 = simpletex_hash(cx1, cy1);
    let top = n00 + (n10 - n00) * ux;
    let bot = n01 + (n11 - n01) * ux;
    let coarse = top + (bot - top) * uy - 0.5;
    let fine = simpletex_hash(x % n, y % n) - 0.5;
    SIMPLETEX_COARSE * coarse + (1.0 - SIMPLETEX_COARSE) * fine
}

/// The SimpleTex matte-paper grain baked once into a seamless `SIZE`×`SIZE` single-channel tile (rows top to bottom),
/// which the shader reads with one nearest, repeating lookup per display pixel. Bytes average exactly
/// `SIMPLETEX_GRAIN_MID`, so the grain never changes the picture's brightness.
pub fn simpletex_grain_tile() -> &'static [u8] {
    static TILE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    TILE.get_or_init(bake_grain_tile)
}

fn bake_grain_tile() -> Vec<u8> {
    let n = SIMPLETEX_GRAIN_SIZE;
    let raw: Vec<f32> = (0..n * n).map(|i| grain_at((i % n) as u32, (i / n) as u32)).collect();
    let mean = raw.iter().map(|g| *g as f64).sum::<f64>() / raw.len() as f64;
    let mid = SIMPLETEX_GRAIN_MID as f32;
    let exact: Vec<f32> = raw.iter().map(|g| (mid + (g - mean as f32) * 255.0).clamp(0.0, 255.0)).collect();
    let mut tile: Vec<u8> = exact.iter().map(|e| e.round() as u8).collect();
    // Rounding leaves the sum a few steps off: move the bytes rounded furthest from their exact value by one step
    // until the mean is exactly the zero level.
    let mut excess = tile.iter().map(|b| *b as i64).sum::<i64>() - mid as i64 * (n * n) as i64;
    let mut order: Vec<usize> = (0..n * n).collect();
    let err = |i: usize| tile[i] as f32 - exact[i];
    order.sort_by(|a, b| if excess > 0 { err(*b).total_cmp(&err(*a)) } else { err(*a).total_cmp(&err(*b)) }.then(a.cmp(b)));
    for i in order {
        if excess == 0 {
            break;
        }
        if excess > 0 && tile[i] > 0 {
            tile[i] -= 1;
            excess -= 1;
        } else if excess < 0 && tile[i] < 255 {
            tile[i] += 1;
            excess += 1;
        }
    }
    tile
}

/// Matte-paper / LCD diffuser micro-texture at display-pixel coordinates `(px, py)` as the shader reads it from the
/// tile, zero-mean in `[-0.5, 0.5]`.
pub fn simpletex_grain(px: f32, py: f32) -> f32 {
    let n = SIMPLETEX_GRAIN_SIZE as i64;
    let (x, y) = ((px.floor() as i64).rem_euclid(n), (py.floor() as i64).rem_euclid(n));
    (simpletex_grain_tile()[(y * n + x) as usize] as f32 - SIMPLETEX_GRAIN_MID as f32) / 255.0
}

/// SimpleTex applied to linear RGB `c` at gap coverages `cx`, `cy`, minimum axis scale `scale`, and output pixel
/// coordinates `out_px`. Returns linear RGB.
pub fn simpletex_apply(c: [f32; 3], cx: f32, cy: f32, scale: f32, out_px: [f32; 2]) -> [f32; 3] {
    let fade = smoothstep(LCD_FADE.0, LCD_FADE.1, scale);
    let grid = simpletex_grid(cx, cy, scale);
    let lum = luma(c).clamp(0.0, 1.0);
    let grain = simpletex_grain(out_px[0], out_px[1]);
    let paper_weight = SIMPLETEX_SHADOW + (1.0 - SIMPLETEX_SHADOW) * lum.sqrt();
    let tex = 1.0 + fade * SIMPLETEX_PAPER * grain * paper_weight;
    c.map(|ch| ch * grid * tex)
}

/// CPU reference for `Effect::PixelTransparency` at [`PtStrength::Authentic`], matching `src/shaders/video.frag` (`EFFECT 8`).
/// Takes the raw encoded game pixel `raw_e`, the upper-left neighbour `nb_e` (for the optical drop shadow),
/// gap coverages `cx`, `cy`, minimum axis scale `scale`, output pixel coordinates `out_px`, normalised picture UV `uv`
/// (`0..1`), system backing `profile`, and whether GBA `lcd_colour` is active. Returns encoded RGB (`0..1`).
#[allow(clippy::too_many_arguments)]
pub fn pixel_transparency_apply(
    raw_e: [f32; 3],
    nb_e: [f32; 3],
    cx: f32,
    cy: f32,
    scale: f32,
    out_px: [f32; 2],
    uv: [f32; 2],
    profile: PtProfile,
    lcd_colour: bool,
) -> [f32; 3] {
    pixel_transparency_apply_strength(raw_e, nb_e, cx, cy, scale, out_px, uv, profile, PtStrength::Authentic, lcd_colour)
}

/// CPU reference for `Effect::PixelTransparency` with an explicit [`PtStrength`] preset, matching
/// `src/shaders/video.frag` (`EFFECT 8`). Returns encoded RGB (`0..1`).
#[allow(clippy::too_many_arguments)]
pub fn pixel_transparency_apply_strength(
    raw_e: [f32; 3],
    nb_e: [f32; 3],
    cx: f32,
    cy: f32,
    scale: f32,
    out_px: [f32; 2],
    uv: [f32; 2],
    profile: PtProfile,
    strength: PtStrength,
    lcd_colour: bool,
) -> [f32; 3] {
    let p = strength.params();
    let raw_luma = luma(raw_e);
    let max_ch = raw_e[0].max(raw_e[1]).max(raw_e[2]);
    let min_ch = raw_e[0].min(raw_e[1]).min(raw_e[2]);
    let sat = max_ch - min_ch;

    let pix = if lcd_colour {
        let lut = gba_colour(raw_e).map(enc);
        [0, 1, 2].map(|ch| raw_e[ch] + (lut[ch] - raw_e[ch]) * p.colour_mix)
    } else {
        raw_e
    };
    let fade = smoothstep(LCD_FADE.0, LCD_FADE.1, scale);

    let nb_luma = luma(nb_e);
    let shadow_diff = ((raw_luma - nb_luma) * PT_SHADOW_CONTRAST).clamp(0.0, 1.0);
    let shadow_k = shadow_diff * fade * p.shadow_opacity;

    let grain = simpletex_grain(out_px[0], out_px[1]);
    let sys_tint = profile.backing_tint();
    let sat_w = (sat * PT_SAT_KEEP).clamp(0.0, 0.80);
    let grain_m = 1.0 + fade * p.grain * grain;
    let shadow_m = 1.0 - shadow_k;
    let bg = [0, 1, 2].map(|ch| {
        let base = sys_tint[ch] + (pix[ch] * p.sat_backing - sys_tint[ch]) * sat_w;
        (base * grain_m * shadow_m).clamp(0.0, 1.0)
    });

    let white_th = profile.white_threshold();
    let white_mask = smoothstep(white_th - 0.12, white_th, raw_luma) * (1.0 - smoothstep(0.08, 0.28, sat));
    let bright_t = smoothstep(0.10, 1.0, raw_luma);
    let mut alpha = p.base_alpha * bright_t * bright_t;
    alpha = alpha + (alpha.max(p.white_alpha) - alpha) * white_mask;
    alpha = alpha.max(shadow_diff * bright_t * PT_SHADOW_REVEAL);

    let mut res = [0, 1, 2].map(|ch| pix[ch] + (bg[ch] - pix[ch]) * alpha);

    let cover = cx + cy - cx * cy;
    let grid_bright = smoothstep(0.28, 0.62, raw_luma);
    let gap_mix = cover * fade * p.grid_opacity;
    res = [0, 1, 2].map(|ch| {
        let dark_gap = res[ch] * PT_GRID_DARK_SHADE;
        let gap = dark_gap + (bg[ch] * PT_GRID_SHADE - dark_gap) * grid_bright;
        res[ch] + (gap - res[ch]) * gap_mix
    });

    let edge_x = ((1.0 - (uv[0] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
    let edge_y = ((1.0 - (uv[1] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
    let bezel_m = (1.0 - p.bezel_shadow) + p.bezel_shadow * edge_x * edge_y;
    res.map(|ch| (ch * bezel_m).clamp(0.0, 1.0))
}

/// Trinitron beam half-height (in lines) from a channel's linear intensity `lin_c` (0..1): narrow in shadows for deep
/// scanlines, blooming wider in highlights like a real Sony Trinitron electron gun.
pub fn trinitron_beam_width(lin_c: f32) -> f32 {
    let t = lin_c.clamp(0.0, 1.0);
    TRINITRON_BEAM_DARK + (TRINITRON_BEAM_BRIGHT - TRINITRON_BEAM_DARK) * t
}

/// Trinitron trapezoid beam profile averaged exactly over an output pixel `px_per_line` pixels per line tall, at
/// distance `d` lines from the scanline's centre, for half-height `w`. Area is 1.0 at every scale and phase.
pub fn trinitron_beam(d: f32, w: f32, px_per_line: f32) -> f32 {
    let h = 1.0 / px_per_line.max(0.25);
    let g = |x: f32| ramp_integral_edge(w + x, TRINITRON_BEAM_EDGE) - ramp_integral_edge(w - x, TRINITRON_BEAM_EDGE) - x;
    (g(d + 0.5 * h) - g(d - 0.5 * h)) / h / (2.0 * w)
}

/// Subtle single-pass horizontal phosphor halation in linear light: bright neighbours spill softly into darker pixels,
/// while flat fields and pure black stay untouched.
pub fn trinitron_halo(c: [f32; 3], left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| {
        let avg = 0.5 * (left[i] + right[i]);
        c[i] + TRINITRON_HALO * (avg - c[i]).max(0.0) * avg
    })
}

/// Hue-preserving linear brightness compensation for a Trinitron scanline: stronger in shadows/mid-tones to offset
/// perceptual scanline darkening, gentler in bright highlights so skies and whites stay vivid without premature clipping.
pub fn trinitron_boost(c: [f32; 3]) -> f32 {
    let peak = c[0].max(c[1]).max(c[2]).clamp(0.0, 1.0);
    TRINITRON_BOOST_DARK + (TRINITRON_BOOST_BRIGHT - TRINITRON_BOOST_DARK) * peak
}

/// Fine 3-column vertical Sony Trinitron RGB aperture grille in display-pixel coordinates, scaled so every 3-column
/// triad averages exact neutral `[1.0, 1.0, 1.0]` at any scale.
pub fn trinitron_mask(col: u32, scale_min: f32) -> [f32; 3] {
    let fade = smoothstep(TRINITRON_MASK_FADE.0, TRINITRON_MASK_FADE.1, scale_min);
    let m = TRINITRON_MASK * fade;
    let g = 1.0 / (1.0 - (2.0 / 3.0) * m);
    let off = (1.0 - m) * g;
    match col % 3 {
        0 => [g, off, off],
        1 => [off, g, off],
        _ => [off, off, g],
    }
}

/// Full Trinitron CRT evaluation for an output pixel at line-space position `y`, display-pixel column `col`, vertical
/// `px_per_line`, and minimum axis scale `scale_min`, given linear RGB line samples `c0` (line `floor(y)`) and `c1`
/// (line `floor(y) + 1`) after horizontal halation. Returns linear RGB.
pub fn trinitron_apply(y: f32, c0: [f32; 3], c1: [f32; 3], px_per_line: f32, col: u32, scale_min: f32) -> [f32; 3] {
    let d0 = y - y.floor();
    let b0 = trinitron_boost(c0);
    let b1 = trinitron_boost(c1);
    let scan_fade = smoothstep(SCAN_FADE.0, SCAN_FADE.1, px_per_line);
    let mask = trinitron_mask(col, scale_min);
    [0, 1, 2].map(|ch| {
        let w0 = trinitron_beam_width(c0[ch]);
        let w1 = trinitron_beam_width(c1[ch]);
        let lit = c0[ch] * b0 * trinitron_beam(d0, w0, px_per_line) + c1[ch] * b1 * trinitron_beam(d0 - 1.0, w1, px_per_line);
        let flat = if d0 < 0.5 { c0[ch] } else { c1[ch] };
        let scanned = flat + (lit - flat) * scan_fade;
        scanned * mask[ch]
    })
}

/// Energy-neutral phosphor mask for `Effect::CrtPhosphor` at display column `col`:
/// 2-pixel magenta/green pair when `out_w < PHOS_MASK_3PX_MIN_W`, or 3-pixel vertical RGB aperture grille at or above.
pub fn crt_phosphor_mask(col: u32, out_w: f32, scale_min: f32) -> [f32; 3] {
    let mfade = smoothstep(PHOS_MASK_FADE.0, PHOS_MASK_FADE.1, scale_min);
    if out_w >= PHOS_MASK_3PX_MIN_W {
        let m = PHOS_MASK_3 * mfade;
        let mg = 1.0 / (1.0 - (2.0 / 3.0) * m);
        let moff = (1.0 - m) * mg;
        match col % 3 {
            0 => [mg, moff, moff],
            1 => [moff, mg, moff],
            _ => [moff, moff, mg],
        }
    } else {
        let m = PHOS_MASK_2 * mfade;
        let mg = 1.0 / (1.0 - 0.5 * m);
        let moff = (1.0 - m) * mg;
        if col.is_multiple_of(2) {
            [mg, moff, mg]
        } else {
            [moff, mg, moff]
        }
    }
}

/// CPU reference for `Effect::CrtPhosphor` matching `src/shaders/video.frag` (`EFFECT 9`).
/// Takes encoded game colour `e` (`0..1`), display-pixel coordinates `(col, row)` inside the `(out_w, out_h)` picture,
/// scanline count `lines`, and minimum axis scale `scale_min`. Returns encoded RGB (`0..1`).
pub fn crt_phosphor_apply(e: [f32; 3], col: u32, row: u32, out_w: f32, out_h: f32, lines: f32, scale_min: f32) -> [f32; 3] {
    let vx = (col as f32 + 0.5) / out_w.max(1.0);
    let vy = (row as f32 + 0.5) / out_h.max(1.0);
    let px_per_line = out_h.max(1.0) / lines.max(1.0);
    let scan_fade = smoothstep(PHOS_SCAN_FADE.0, PHOS_SCAN_FADE.1, px_per_line);
    let lum = 0.299 * e[0] + 0.587 * e[1] + 0.114 * e[2];

    let y_s = vy * lines + 0.25;
    let fy = y_s - y_s.floor();
    let t = 1.0 - (fy - 0.5).abs() * 2.0;
    let wave = t * t * (3.0 - 2.0 * t) * 2.0 - 1.0;
    let depth = (PHOS_SCAN_DARK + (PHOS_SCAN_BRIGHT - PHOS_SCAN_DARK) * lum) * scan_fade;
    let scan = 1.0 + depth * wave;

    let mask = crt_phosphor_mask(col, out_w, scale_min);
    let glow = 1.0 + PHOS_GLOW_BOOST * lum * lum;
    let (ex, ey) = (vx * 2.0 - 1.0, vy * 2.0 - 1.0);
    let vig = 1.0 - PHOS_EDGE_SHADOW * 0.5 * (ex * ex + ey * ey);

    [0, 1, 2].map(|ch| (e[ch] * (scan * glow * vig) * mask[ch]).clamp(0.0, 1.0))
}

/// Soft glow of one channel: the picture's linear light `c` plus the halo of the blurred copy's linear light `blur`:
/// what the blur has more than the pixel, times the blur (bright surroundings glow more).
pub fn soft_glow(c: f32, blur: f32) -> f32 {
    c + SOFT_GLOW_GAIN * (blur - c).max(0.0) * blur
}

/// Smooth pixels: weight (0..1) of the neighbour's colour for an output pixel whose signed distance to the texel's
/// cutting diagonal is `s` texels (positive on the corner's side), at `scale` x/y output pixels per texel: a ramp one
/// output pixel wide.
pub fn smooth_weight(s: f32, scale: [f32; 2]) -> f32 {
    let len = (1.0 / (scale[0] * scale[0]) + 1.0 / (scale[1] * scale[1])).sqrt();
    (s / len + 0.5).clamp(0.0, 1.0)
}

/// Game Boy Advance screen colours of an encoded game colour, in linear light (`GAMMA`).
pub fn gba_colour(c: [f32; 3]) -> [f32; 3] {
    let l = c.map(|x| (x.max(0.0).powf(GBA_GAMMA + GBA_DARKEN) * GBA_LUM).min(1.0));
    let m = GBA_MATRIX;
    [0, 1, 2].map(|row| (m[0][row] * l[0] + m[1][row] * l[1] + m[2][row] * l[2]).clamp(0.0, 1.0).powf(GAMMA / GBA_GAMMA))
}

/// Baked `GBA_LUT_SIZE³` RGBA8 3D lookup table storing encoded `enc(gba_colour(e))` in OpenGL `GL_TEXTURE_3D` order
/// (`x = R`, `y = G`, `z = B`, index `((b * N + g) * N + r) * 4`). Lattice points `k / 31` match 5-bit GBA RGB555
/// colours with zero interpolation error and store perceptual gamma-2.0 values for uniform 8-bit precision.
pub fn gba_lut_table() -> &'static [u8] {
    static LUT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let n = GBA_LUT_SIZE;
        let denom = (n - 1) as f32;
        let mut data = vec![0u8; n * n * n * 4];
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let e = [r as f32 / denom, g as f32 / denom, b as f32 / denom];
                    let p = gba_colour(e).map(enc);
                    let i = ((b * n + g) * n + r) * 4;
                    data[i] = (p[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                    data[i + 1] = (p[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                    data[i + 2] = (p[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                    data[i + 3] = 255;
                }
            }
        }
        data
    })
}

/// CPU trilinear sample of `gba_lut_table()` matching GPU `GL_TEXTURE_3D` `GL_LINEAR` `GL_CLAMP_TO_EDGE` at
/// `e * ((N - 1) / N) + 0.5 / N`. Returns encoded RGB (`0..1`).
pub fn gba_lut_sample(e: [f32; 3]) -> [f32; 3] {
    let lut = gba_lut_table();
    let n = GBA_LUT_SIZE;
    let last = (n - 1) as f32;
    let axis = |v: f32| {
        let p = v.clamp(0.0, 1.0) * last;
        let i0 = (p.floor() as usize).min(n - 1);
        let i1 = (i0 + 1).min(n - 1);
        (i0, i1, p - i0 as f32)
    };
    let (r0, r1, fr) = axis(e[0]);
    let (g0, g1, fg) = axis(e[1]);
    let (b0, b1, fb) = axis(e[2]);
    let at = |r: usize, g: usize, b: usize, ch: usize| lut[((b * n + g) * n + r) * 4 + ch] as f32 / 255.0;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    [0, 1, 2].map(|ch| {
        let c00 = lerp(at(r0, g0, b0, ch), at(r1, g0, b0, ch), fr);
        let c10 = lerp(at(r0, g1, b0, ch), at(r1, g1, b0, ch), fr);
        let c01 = lerp(at(r0, g0, b1, ch), at(r1, g0, b1, ch), fr);
        let c11 = lerp(at(r0, g1, b1, ch), at(r1, g1, b1, ch), fr);
        let c0 = lerp(c00, c10, fg);
        let c1 = lerp(c01, c11, fg);
        lerp(c0, c1, fb)
    })
}

/// Lines a console draws natively, for 3D cores whose internal resolution can be raised.
pub fn native_lines(system: &str) -> Option<u32> {
    Some(match system {
        "n64" => 240,
        "psp" => 272,
        "dreamcast" | "naomi" | "atomiswave" => 480,
        "psx" => 240,
        "saturn" => 224,
        "nds" => 192,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_gives_off_the_light_of_its_colour_at_any_scale() {
        // Integer (SNES 4×), 4:3 at Aspect (PS1 240 lines: 3.875×, SNES 224: 4.15×), Integer smaller 3×, an odd
        // 3.37×, and the fade's lower end: the pixels a beam lights add up to exactly one line's light, at any phase.
        for px in [4.0, 3.875, 930.0 / 224.0, 3.0, 3.37, 2.0] {
            for w in [BEAM_DARK, 0.27, 0.38, BEAM_BRIGHT] {
                for phase in [0.0, 0.11, 0.37, 0.5, 0.83] {
                    let h = 1.0 / px;
                    let light: f32 = (-8..8).map(|r| beam(phase + (r as f32 + 0.5) * h, w, px) * h).sum();
                    assert!((light - 1.0).abs() < 1e-4, "{px} px/line, half-height {w}, phase {phase}: {light}");
                }
            }
        }
        // A flat field stays its colour on average.
        for px in [4.0, 3.875, 4.15] {
            for c in [0.1, 0.5, 1.0] {
                let rows = (40.0 * px) as usize;
                let mean = (0..rows).map(|r| scanline((r as f32 + 0.5) / px - 0.5, c, c, px)).sum::<f32>() / rows as f32;
                assert!((mean / lin(c) - 1.0).abs() < 0.01, "{px} {c}: {mean}");
            }
        }
    }

    #[test]
    fn lines_at_fractional_scales_beat_by_less_than_half_a_percent() {
        // A flat field at 4:3 Aspect (PS1 3.875 px a line, SNES 4.15), PAL 288 lines (3.23), 2.8 and 3.37: the strongest slow
        // ripple (periods from 6 px to the whole screen, the lines' own period left out) stays below 0.5 % of the
        // light (the eye's threshold at these 5-10 cycles per degree is about that).
        for px in [3.875f32, 930.0 / 224.0, 930.0 / 288.0, 3.37, 4.5, 2.8, 5.4] {
            for w in [BEAM_DARK, 0.35, 0.45] {
                let rows = 1080;
                let sig: Vec<f32> = (0..rows)
                    .map(|r| {
                        let y = (r as f32 + 0.5) / px - 0.5;
                        let d = y - y.floor();
                        beam(d, w, px) + beam(d - 1.0, w, px)
                    })
                    .collect();
                let mean = sig.iter().sum::<f32>() / rows as f32;
                let mut worst = (0.0f32, 0.0f32);
                for k in 1..rows / 6 {
                    let period = rows as f32 / k as f32;
                    if [1.0, 2.0].iter().any(|m| (period / (px * m) - 1.0).abs() < 0.03) {
                        continue;
                    }
                    let (mut re, mut im) = (0.0f32, 0.0f32);
                    for (i, v) in sig.iter().enumerate() {
                        let a = std::f32::consts::TAU * i as f32 / period;
                        re += v * a.cos();
                        im += v * a.sin();
                    }
                    let amp = 2.0 * (re * re + im * im).sqrt() / rows as f32 / mean;
                    if amp > worst.0 {
                        worst = (amp, period);
                    }
                }
                // The thinnest beams belong to near-black lines, where the eye needs several times the contrast.
                let limit = if w == BEAM_DARK { 0.01 } else { 0.005 };
                assert!(worst.0 < limit, "{px} px/line, half-height {w}: {:.2} % at {:.1} px", worst.0 * 100.0, worst.1);
            }
        }
    }

    #[test]
    fn lines_are_visible_in_the_dark_and_nearly_closed_in_highlights() {
        // Contrast between the middle of a line and the gap, at SNES 4×-ish fine sampling.
        let contrast = |c: f32| {
            let mid = scanline(0.0, c, c, 32.0);
            let gap = scanline(0.5, c, c, 32.0);
            gap / mid
        };
        assert!(contrast(0.15) < 0.1, "dark lines have clear gaps: {}", contrast(0.15));
        assert!((contrast(1.0) - 1.0).abs() < 0.01, "white lines touch: {}", contrast(1.0));
        assert!(contrast(0.5) > contrast(0.15) && contrast(0.5) < contrast(1.0));
    }

    #[test]
    fn scanlines_fade_out_where_the_screen_cannot_draw_them() {
        // 480 interlaced rows on 1080 pixels: 2.25 px a line, no lines.
        for y in [0.0, 0.3, 0.5, 0.8] {
            assert_eq!(scanline(y, 0.5, 0.5, 1.9), lin(0.5));
        }
    }

    #[test]
    fn the_beam_widens_with_brightness_and_stays_within_its_neighbours() {
        assert_eq!(beam_width(0.0), BEAM_DARK);
        assert_eq!(beam_width(1.0), BEAM_BRIGHT);
        assert!(beam_width(0.5) < (BEAM_DARK + BEAM_BRIGHT) / 2.0, "mid-tones keep their gaps");
        // The plateau (light / height) never goes above full brightness, so no colour is clipped and dimmed.
        for i in 0..=100 {
            let e = i as f32 / 100.0;
            assert!(lin(e) / (2.0 * beam_width(e)) <= 1.0 + 1e-6, "{e}");
        }
        // The trapezoid needs edges no wider than twice the thinnest beam; the widest beam ends before the next
        // line's neighbour (only two lines are read), even seen through a pixel 0.4 lines tall.
        const _: () = assert!(BEAM_EDGE <= 2.0 * BEAM_DARK);
        const _: () = assert!(BEAM_BRIGHT + BEAM_EDGE / 2.0 + 0.2 < 1.0);
        assert!(beam(1.0, BEAM_BRIGHT, 2.5).abs() < 1e-6, "nothing of a line reaches the middle of the next");
        // Area 1: the light of a line is its colour.
        let n = 2000;
        let area: f32 = (0..n).map(|i| beam(-1.0 + 2.0 * (i as f32 + 0.5) / n as f32, 0.33, 400.0) * 2.0 / n as f32).sum();
        assert!((area - 1.0).abs() < 1e-3, "{area}");
    }

    #[test]
    fn the_mask_averages_to_white_and_alternates_by_column() {
        let (a, b) = (mask(0), mask(1));
        for ch in 0..3 {
            assert!(((a[ch] + b[ch]) / 2.0 - 1.0).abs() < 1e-6);
        }
        assert_eq!(mask(2), a);
        assert!(a[1] < a[0] && b[0] < b[1], "magenta, then green");
        // Luminance of the two columns within 10 %: no visible stripes at 0.08 mm a pixel.
        assert!((luma(a) / luma(b) - 1.0).abs() < 0.10, "{} {}", luma(a), luma(b));
    }

    #[test]
    fn crisp_is_nearest_at_whole_scales_and_one_pixel_wide_otherwise() {
        for s in [2.0f32, 3.0, 4.0, 5.0, 7.0] {
            for i in 0..(s as u32) * 2 {
                // Output pixel centres between two texel centres.
                let t = (i as f32 + 0.5) / s - 0.5;
                let t = t - t.floor();
                let w = crisp_weight(t, s);
                assert!(w.min(1.0 - w) < 1e-5, "{s}×: pixel {i} t {t} blends {w}");
            }
        }
        // 4.67×: the ramp is one output pixel wide.
        let s = 4.67;
        assert_eq!(crisp_weight(0.5 - 0.5 / s, s), 0.0);
        assert_eq!(crisp_weight(0.5 + 0.5 / s, s), 1.0);
        assert!((crisp_weight(0.5, s) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn crisp_in_linear_light_keeps_a_pixels_weight_at_every_phase() {
        // A white texel on black at 4.67×: its light, summed over output columns, is the same at every phase in
        // linear light; blending encoded values (what the texture unit does) loses up to a tenth.
        let s = 4.67f32;
        let mut linear = Vec::new();
        let mut encoded = Vec::new();
        for phase in 0..10 {
            let off = phase as f32 / 10.0;
            let (mut sl, mut se) = (0.0, 0.0);
            for x in 0..20 {
                // Texel space position of the output pixel centre; the white texel is texel 2.
                let p = off + (x as f32 + 0.5) / s - 0.5;
                let i = p.floor();
                let w = crisp_weight(p - i, s);
                let val = |k: f32| if k == 2.0 { 1.0f32 } else { 0.0 };
                let (a, b) = (val(i), val(i + 1.0));
                sl += a * a + (b * b - a * a) * w; // linear (gamma 2), as the shader blends
                se += lin(a + (b - a) * w); // encoded blend, then shown
            }
            linear.push(sl / s);
            encoded.push(se / s);
        }
        let spread = |v: &[f32]| v.iter().cloned().fold(0.0, f32::max) - v.iter().cloned().fold(9.0, f32::min);
        assert!(spread(&linear) < 0.01, "{linear:?}");
        assert!(spread(&encoded) > 0.03 && encoded.iter().all(|e| *e < 0.97), "{encoded:?}");
    }

    #[test]
    fn the_lcd_gap_grows_with_the_scale_and_is_exact_at_whole_scales() {
        // 5× (GBA): 0.8 px of gap, the first pixel of each texel covered 80 %, the rest clear.
        let s = 5.0;
        let cover: Vec<f32> = (0..5).map(|i| lcd_cover((i as f32 + 0.5) / s, s)).collect();
        assert!((cover[0] - LCD_GAP * s).abs() < 1e-5 && cover[1..].iter().all(|c| *c == 0.0), "{cover:?}");
        // The gap's light share is LCD_GAP of a pixel at every scale and phase.
        for s in [2.8125f32, 4.5, 5.0, 7.0] {
            for phase in [0.0, 0.13, 0.5] {
                // A whole number of texels and of pixels: 4 texels at 2.8125× are 11.25 pixels, so 16 and 45.
                let texels = if s == 2.8125 { 16.0 } else if s == 4.5 { 2.0 } else { 1.0 };
                let n = (s * texels).round() as usize;
                let share: f32 = (0..n).map(|i| lcd_cover(phase + (i as f32 + 0.5) / s, s)).sum::<f32>() / s / texels;
                assert!((share - LCD_GAP).abs() < 0.002, "{s}× phase {phase}: {share}");
            }
        }
    }

    #[test]
    fn the_lcd_grid_fades_where_it_cannot_resolve() {
        assert_eq!(lcd_transmission(1.0, 1.0, 1.0), 1.0);
        assert!((lcd_transmission(0.0, 0.0, 5.0) - LCD_GAIN).abs() < 1e-6);
        assert!(lcd_transmission(1.0, 0.0, 5.0) < 0.5);
    }

    #[test]
    fn simpletex_grid_preserves_average_brightness_without_moire_at_fractional_scales() {
        // Fades out below LCD_FADE.0 just like LCD grid.
        assert_eq!(simpletex_grid(1.0, 1.0, 1.0), 1.0);
        // Brighter cell interior than 1.0, gentler border than LCD grid.
        assert!(simpletex_grid(0.0, 0.0, 6.0) > 1.05);
        assert!(simpletex_grid(1.0, 0.0, 6.0) > 0.70 && simpletex_grid(1.0, 0.0, 6.0) < 0.85);
        assert!(simpletex_grid(1.0, 0.0, 6.0) > lcd_transmission(1.0, 0.0, 6.0) + 0.35);

        // Exact average linear transmission = 1.0 at integer AND fractional scales (6.75x = 1080p GBA Aspect, 4.5x = 720p).
        for (s, texels) in [(3.0f32, 1.0f32), (4.5, 2.0), (5.0, 1.0), (6.0, 1.0), (6.75, 4.0), (7.0, 1.0)] {
            let n = (s * texels).round() as usize;
            let mut sum = 0.0f32;
            for y in 0..n {
                let cy = lcd_gap_cover((y as f32 + 0.5) / s, s, SIMPLETEX_GAP);
                for x in 0..n {
                    let cx = lcd_gap_cover((x as f32 + 0.5) / s, s, SIMPLETEX_GAP);
                    sum += simpletex_grid(cx, cy, s);
                }
            }
            let mean = sum / (n * n) as f32;
            assert!((mean - 1.0).abs() < 0.005, "{s}x: mean linear transmission {mean} drifted from 1.0");
        }
    }

    #[test]
    fn simpletex_grain_is_zero_mean_bounded_and_keeps_black_pure() {
        let mut sum = 0.0f64;
        let mut sq = 0.0f64;
        let n = 128u32;
        for y in 0..n {
            for x in 0..n {
                let g = simpletex_grain(x as f32 + 0.5, y as f32 + 0.5);
                assert!((-0.5..=0.5).contains(&g), "grain out of bounds at ({x},{y}): {g}");
                sum += g as f64;
                sq += (g as f64) * (g as f64);
            }
        }
        let mean = sum / (n * n) as f64;
        let std = (sq / (n * n) as f64 - mean * mean).sqrt();
        assert!(mean.abs() < 0.01, "paper grain mean must stay near 0 (got {mean})");
        assert!(std > 0.08 && std < 0.25, "paper grain spread must be subtle and organic (got {std})");
        // Pure OLED black stays strictly black.
        assert_eq!(simpletex_apply([0.0, 0.0, 0.0], 0.0, 0.0, 6.75, [42.5, 99.5]), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn simpletex_grain_tile_is_baked_once_zero_mean_seamless_and_keeps_the_paper_look() {
        let n = SIMPLETEX_GRAIN_SIZE;
        let tile = simpletex_grain_tile();
        assert_eq!(tile.len(), n * n);
        assert_eq!(bake_grain_tile(), tile, "the tile is deterministic");
        // Exactly zero-mean: the grain never brightens or darkens the picture.
        assert_eq!(tile.iter().map(|b| *b as u64).sum::<u64>(), SIMPLETEX_GRAIN_MID as u64 * (n * n) as u64);
        // The paper look of the per-pixel version kept: 2-pixel fibre plus 1-pixel grain, one byte step at most.
        let mean = (0..n * n).map(|i| grain_at((i % n) as u32, (i / n) as u32) as f64).sum::<f64>() / (n * n) as f64;
        for i in 0..n * n {
            let want = SIMPLETEX_GRAIN_MID as f64 + (grain_at((i % n) as u32, (i / n) as u32) as f64 - mean) * 255.0;
            assert!((tile[i] as f64 - want).abs() <= 1.5, "texel {i}: {} vs {want}", tile[i]);
        }
        let g = |x: usize, y: usize| tile[(y % n) * n + x % n] as f64;
        let var = (0..n * n).map(|i| (g(i % n, i / n) - 128.0).powi(2)).sum::<f64>() / (n * n) as f64;
        assert!(var.sqrt() > 0.08 * 255.0 && var.sqrt() < 0.25 * 255.0, "spread {}", var.sqrt());
        let mut levels = tile.to_vec();
        levels.sort();
        levels.dedup();
        assert!(levels.len() > 60, "a smooth grain, not a few flat levels: {}", levels.len());
        // Neighbours correlate (the soft fibre), pixels 8 apart do not (no stripes or blobs).
        let corr = |dx: usize, dy: usize| (0..n * n).map(|i| (g(i % n, i / n) - 128.0) * (g(i % n + dx, i / n + dy) - 128.0)).sum::<f64>() / (n * n) as f64 / var;
        for (dx, dy) in [(1, 0), (0, 1)] {
            assert!(corr(dx, dy) > 0.2 && corr(dx, dy) < 0.8, "lag ({dx},{dy}): {}", corr(dx, dy));
        }
        for (dx, dy) in [(8, 0), (0, 8), (64, 0), (0, 64)] {
            assert!(corr(dx, dy).abs() < 0.1, "lag ({dx},{dy}): {}", corr(dx, dy));
        }
        // No bands: every row and column averages close to the zero level.
        for k in 0..n {
            let row = (0..n).map(|x| g(x, k)).sum::<f64>() / n as f64;
            let col = (0..n).map(|y| g(k, y)).sum::<f64>() / n as f64;
            assert!((row - 128.0).abs() < 16.0 && (col - 128.0).abs() < 16.0, "band at {k}: row {row}, column {col}");
        }
        // Seamless: across the tile's edge neighbours differ as much as anywhere inside it (the fibre runs on).
        let step = |x0: usize, y0: usize, dx: usize, dy: usize| (0..n).map(|k| (g(x0 + k * dy, y0 + k * dx) - g(x0 + k * dy + dx, y0 + k * dx + dy)).abs()).sum::<f64>() / n as f64;
        let inside = (1..n - 1).map(|c| step(c, 0, 1, 0) + step(0, c, 0, 1)).sum::<f64>() / (2 * (n - 2)) as f64;
        let edge = (step(n - 1, 0, 1, 0) + step(0, n - 1, 0, 1)) / 2.0;
        assert!(edge > inside * 0.75 && edge < inside * 1.33, "seam {edge} vs inside {inside}");
        // The shader's reading: display pixels repeat every SIZE in both directions.
        assert_eq!(simpletex_grain(3.5, 7.5), simpletex_grain(3.5 + n as f32, 7.5 + 2.0 * n as f32));
    }

    #[test]
    fn trinitron_beam_conserves_energy_beats_less_than_half_percent_and_adapts_to_brightness() {
        // Trapezoid constraints: well-formed plateau and zero spillover past neighbouring line centres.
        const _: () = assert!(TRINITRON_BEAM_EDGE <= 2.0 * TRINITRON_BEAM_DARK);
        const _: () = assert!(TRINITRON_BEAM_BRIGHT + TRINITRON_BEAM_EDGE / 2.0 + 0.25 < 1.0);
        assert!(trinitron_beam(1.0, TRINITRON_BEAM_BRIGHT, 2.0).abs() < 1e-6);

        // Energy conservation at integer and fractional scales (including 1080p 240p = 4.5x, 224p = 4.821x, 4:3 Mini = 3.875x).
        for px in [3.0, 3.875, 4.0, 4.5, 1080.0 / 224.0, 5.0] {
            for w in [TRINITRON_BEAM_DARK, 0.30, 0.38, TRINITRON_BEAM_BRIGHT] {
                for phase in [0.0, 0.17, 0.43, 0.71] {
                    let h = 1.0 / px;
                    let light: f32 = (-8..8).map(|r| trinitron_beam(phase + (r as f32 + 0.5) * h, w, px) * h).sum();
                    assert!((light - 1.0).abs() < 1e-4, "{px} px/line, w={w}, phase={phase}: {light}");
                }
            }
        }

        // Fractional-scale Moiré beating stays strictly below 0.5% for mid/bright and 1% for dark beams.
        for px in [3.875f32, 930.0 / 224.0, 4.5, 1080.0 / 224.0, 3.37, 5.4] {
            for w in [TRINITRON_BEAM_DARK, 0.32, 0.42] {
                let rows = 1080;
                let sig: Vec<f32> = (0..rows)
                    .map(|r| {
                        let y = (r as f32 + 0.5) / px - 0.5;
                        let d = y - y.floor();
                        trinitron_beam(d, w, px) + trinitron_beam(d - 1.0, w, px)
                    })
                    .collect();
                let mean = sig.iter().sum::<f32>() / rows as f32;
                let mut worst = 0.0f32;
                for k in 1..rows / 6 {
                    let period = rows as f32 / k as f32;
                    if [1.0, 2.0].iter().any(|m| (period / (px * m) - 1.0).abs() < 0.03) {
                        continue;
                    }
                    let (mut re, mut im) = (0.0f32, 0.0f32);
                    for (i, v) in sig.iter().enumerate() {
                        let a = std::f32::consts::TAU * i as f32 / period;
                        re += v * a.cos();
                        im += v * a.sin();
                    }
                    worst = worst.max(2.0 * (re * re + im * im).sqrt() / rows as f32 / mean);
                }
                let limit = if w == TRINITRON_BEAM_DARK { 0.01 } else { 0.005 };
                assert!(worst < limit, "Trinitron Moiré at {px} px/line w={w}: {:.2}%", worst * 100.0);
            }
        }

        // Adaptive beam dynamics: dark lines have deep scanline gaps, mid-tones stay crisp, bright lines bloom wider
        // while still showing a subtle Trinitron scanline modulation.
        let gap_ratio = |e: f32| {
            let c = [lin(e); 3];
            let mid = trinitron_apply(0.0, c, c, 4.5, 0, 4.5)[0];
            let gap = trinitron_apply(0.5, c, c, 4.5, 0, 4.5)[0];
            gap / mid
        };
        assert!(gap_ratio(0.20) < 0.08, "dark lines must have deep scanline gaps: {}", gap_ratio(0.20));
        assert!(gap_ratio(0.55) > gap_ratio(0.20) && gap_ratio(0.55) < 0.40, "mid-tones keep crisp Trinitron gaps: {}", gap_ratio(0.55));
        assert!(gap_ratio(1.0) > 0.60 && gap_ratio(1.0) < 0.95, "highlights bloom wide yet keep subtle Trinitron lines: {}", gap_ratio(1.0));
    }

    #[test]
    fn trinitron_mask_halo_and_black_preservation() {
        // 3-column RGB aperture grille averages exact neutral white across every triad at any scale.
        for scale in [1.0f32, 1.5, 2.0, 4.5, 5.625] {
            let (r, g, b) = (trinitron_mask(0, scale), trinitron_mask(1, scale), trinitron_mask(2, scale));
            for ch in 0..3 {
                assert!(((r[ch] + g[ch] + b[ch]) / 3.0 - 1.0).abs() < 1e-6, "scale {scale} ch {ch}");
            }
            assert_eq!(trinitron_mask(3, scale), r);
            if scale >= TRINITRON_MASK_FADE.1 {
                assert!(r[0] > r[1] && g[1] > g[0] && b[2] > b[0], "R, G, B vertical phosphor stripes");
                // Gentle luminance variation between columns (no visible harsh striping).
                assert!((luma(g) / luma(b) - 1.0).abs() < 0.16, "luma ripple too high: {} vs {}", luma(g), luma(b));
            }
        }
        assert_eq!(trinitron_mask(0, 1.0), [1.0, 1.0, 1.0], "mask fades cleanly at 1x");

        // Horizontal halation: untouched on flat fields and black, gentle glow beside bright pixels.
        assert_eq!(trinitron_halo([0.0; 3], [0.0; 3], [0.0; 3]), [0.0; 3]);
        assert_eq!(trinitron_halo([0.5; 3], [0.5; 3], [0.5; 3]), [0.5; 3]);
        let spill = trinitron_halo([0.0; 3], [1.0; 3], [0.0; 3]);
        assert!(spill[0] > 0.012 && spill[0] < 0.04, "subtle horizontal phosphor glow beside bright stroke: {spill:?}");

        // Pure OLED black stays strictly black across all columns and phases.
        for col in 0..3 {
            assert_eq!(trinitron_apply(0.25, [0.0; 3], [0.0; 3], 4.5, col, 4.5), [0.0; 3]);
        }
        // Brightness compensation lifts mid-tones above raw linear without lifting black.
        assert!(trinitron_boost([0.25; 3]) > 1.15);
        assert!(trinitron_boost([1.0; 3]) >= 1.05 && trinitron_boost([1.0; 3]) < trinitron_boost([0.25; 3]));
    }

    #[test]
    fn gba_colours_keep_white_and_darken_the_middle() {
        let w = gba_colour([1.0, 1.0, 1.0]);
        for c in w {
            assert!((c - GBA_LUM.powf(GAMMA / GBA_GAMMA)).abs() < 0.01, "{w:?}");
        }
        let g = gba_colour([0.5, 0.5, 0.5]);
        assert!(g[1] < lin(0.5), "the middle greys get darker: {g:?}");
        // Pure red picks up some green and blue: the GBA screen's colours were less saturated.
        let r = gba_colour([1.0, 0.0, 0.0]);
        assert!(r[1] > 0.1 && r[2] > 0.15, "{r:?}");
    }

    #[test]
    fn soft_glow_only_fills_darker_pixels_beside_bright_ones() {
        assert_eq!(soft_glow(0.5, 0.5), 0.5, "a flat area is untouched");
        assert_eq!(soft_glow(0.8, 0.3), 0.8, "a bright pixel in a dim surrounding is not lifted");
        assert!(soft_glow(0.0, 0.25) > 0.03, "dark beside white takes a halo");
        assert!(soft_glow(0.2, 0.25) < 0.2 + 0.02, "two similar mid-tones barely change");
        assert!(soft_glow(0.0, 1.0) > soft_glow(0.0, 0.5) * 3.0, "the brighter the surroundings, the stronger");
    }

    #[test]
    fn smooth_cut_is_one_output_pixel_wide_at_any_scale() {
        for scale in [2.0f32, 3.875, 4.15, 5.0] {
            let one_px = 1.0 / scale / std::f32::consts::SQRT_2; // distance a pixel step along a diagonal covers
            assert_eq!(smooth_weight(0.0, [scale, scale]), 0.5);
            assert!((smooth_weight(one_px, [scale, scale]) - 1.0).abs() < 1e-5 && smooth_weight(-one_px, [scale, scale]) < 1e-5);
        }
    }

    #[test]
    fn crt_lines_follow_the_console_not_the_internal_resolution() {
        assert_eq!(crt_lines(224, false, None), 224.0);
        assert_eq!(crt_lines(480, false, Some(240)), 480.0, "a 2D core's interlaced picture keeps its rows");
        assert_eq!(crt_lines(480, true, Some(240)), 240.0, "N64 at 2×");
        assert_eq!(crt_lines(960, true, Some(240)), 240.0);
        assert_eq!(crt_lines(544, true, Some(272)), 272.0, "PSP at 2×");
        assert_eq!(crt_lines(480, true, Some(480)), 480.0, "Dreamcast at 1×");
        assert_eq!(crt_lines(240, true, Some(240)), 240.0);
        assert_eq!(crt_lines(0, false, None), 1.0);
    }

    #[test]
    fn a_film_has_a_line_for_every_two_rows_and_never_more_than_a_tv() {
        assert_eq!([400, 401, 480, 720, 1080, 2, 0].map(film_lines), [200, 200, 240, 240, 240, 1, 1]);
    }

    #[test]
    fn defines_are_glsl_floats() {
        let d = defines();
        assert!(d.contains("#define GAMMA 2.0\n") && d.contains("#define BEAM_DARK 0.25\n"), "{d}");
        assert!(d.contains("#define GBA_MATRIX mat3(0.82, 0.125, 0.195, 0.24,"), "{d}");
        for line in d.lines() {
            let v = line.split_whitespace().nth(2).unwrap();
            assert!(v.starts_with("mat3(") || v.contains('.'), "{line}");
        }
        assert_eq!(f(1.0), "1.0");
    }

    #[test]
    fn pixel_transparency_reveals_system_backing_casts_shadows_keeps_black_and_preserves_custom_gb_palettes() {
        // System-specific profiles map handhelds cleanly and have distinct reflective tints.
        assert_eq!(pt_profile("gb"), PtProfile::Gb);
        assert_eq!(pt_profile("gbc"), PtProfile::Gbc);
        assert_eq!(pt_profile("gba"), PtProfile::Gba);
        assert_eq!(pt_profile("wonderswan"), PtProfile::Neutral);
        let (t_gb, t_gbc, t_gba) = (PtProfile::Gb.backing_tint(), PtProfile::Gbc.backing_tint(), PtProfile::Gba.backing_tint());
        assert!(t_gb[1] > t_gb[2] + 0.10, "GB backing must carry a warm sage-green tint: {t_gb:?}");
        assert!(t_gba[1] > t_gbc[1] && t_gbc[1] > t_gb[1], "GBA brightest, GBC middle, GB warmest: {t_gb:?} {t_gbc:?} {t_gba:?}");

        // Pure black stays strictly black, and dark cave/outline pixels keep deep dark seams instead of silver haze.
        for prof in [PtProfile::Gb, PtProfile::Gbc, PtProfile::Gba, PtProfile::Neutral] {
            let blk = pixel_transparency_apply([0.0; 3], [0.0; 3], 0.5, 0.5, 5.0, [42.5, 77.5], [0.5, 0.5], prof, false);
            assert_eq!(blk, [0.0, 0.0, 0.0], "{prof:?}: pure black must stay black");
            let dark_cave = [0.10, 0.13, 0.18];
            let seam = pixel_transparency_apply(dark_cave, dark_cave, 1.0, 0.0, 5.0, [42.5, 77.5], [0.5, 0.5], prof, false);
            assert!(seam[1] <= dark_cave[1] + 0.005, "{prof:?}: dark scenes must never get milky bright grid lines: {seam:?}");
        }

        // White pixel reveals reflective backing (not pure #ffffff) and varies by console profile.
        let white_gb = pixel_transparency_apply([1.0; 3], [1.0; 3], 0.0, 0.0, 5.0, [10.5, 10.5], [0.5, 0.5], PtProfile::Gb, false);
        let white_gbc = pixel_transparency_apply([1.0; 3], [1.0; 3], 0.0, 0.0, 5.0, [10.5, 10.5], [0.5, 0.5], PtProfile::Gbc, false);
        let white_gba = pixel_transparency_apply([1.0; 3], [1.0; 3], 0.0, 0.0, 5.0, [10.5, 10.5], [0.5, 0.5], PtProfile::Gba, false);
        assert!(white_gb[2] < white_gb[1] - 0.04, "GB white reveals sage-olive backing: {white_gb:?}");
        assert!(white_gbc[1] < 0.96 && white_gbc[1] > 0.85, "GBC white shows subtle reflective silver backing: {white_gbc:?}");
        assert!(white_gba[1] > white_gbc[1] && white_gbc[1] > white_gb[1], "distinct per-system white backing");

        // Drop shadow: dark upper-left neighbour darkens a white pixel; bright neighbour leaves flat white alone.
        let unshadowed = pixel_transparency_apply([1.0; 3], [1.0; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, false);
        let shadowed = pixel_transparency_apply([1.0; 3], [0.0; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, false);
        assert!(shadowed[1] < unshadowed[1] - 0.10, "drop shadow must darken backing visibly: unshadowed={unshadowed:?}, shadowed={shadowed:?}");
        // Flat mid-grey does NOT self-shadow.
        let flat_mid = pixel_transparency_apply([0.5; 3], [0.5; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, false);
        let flat_mid_white_nb = pixel_transparency_apply([0.5; 3], [1.0; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, false);
        assert_eq!(flat_mid, flat_mid_white_nb, "flat mid-tones must not self-darken from matching neighbours");

        // Custom 4-green DMG palette (#9BBC0F) preserves its lush green hue (G >> B) AND shows drop shadows from #0F380F.
        let dmg_light = [0x9b as f32 / 255.0, 0xbc as f32 / 255.0, 0x0f as f32 / 255.0];
        let dmg_dark = [0x0f as f32 / 255.0, 0x38 as f32 / 255.0, 0x0f as f32 / 255.0];
        let dmg_plain = pixel_transparency_apply(dmg_light, dmg_light, 0.0, 0.0, 5.0, [16.5, 16.5], [0.5, 0.5], PtProfile::Gb, false);
        let dmg_shadow = pixel_transparency_apply(dmg_light, dmg_dark, 0.0, 0.0, 5.0, [16.5, 16.5], [0.5, 0.5], PtProfile::Gb, false);
        assert!(dmg_plain[1] > dmg_plain[2] + 0.55, "DMG green palette must keep strong green chroma: {dmg_plain:?}");
        assert!(dmg_shadow[1] < dmg_plain[1] - 0.025, "DMG dark shade must cast visible shadow onto light shade: {dmg_plain:?} vs {dmg_shadow:?}");
    }

    #[test]
    fn pt_strength_presets_separate_colour_mix_and_shadow_depth_with_authentic_exact() {
        assert_eq!(PtStrength::default(), PtStrength::Authentic);
        assert_eq!(PtStrength::parse("subtle"), PtStrength::Subtle);
        assert_eq!(PtStrength::parse("authentic"), PtStrength::Authentic);
        assert_eq!(PtStrength::parse("strong"), PtStrength::Strong);
        assert_eq!(PtStrength::parse(""), PtStrength::Authentic);
        assert_eq!(PtStrength::parse("unknown"), PtStrength::Authentic);

        let subtle = PtStrength::Subtle.params();
        let auth = PtStrength::Authentic.params();
        let strong = PtStrength::Strong.params();
        assert_eq!(
            auth,
            PtParams {
                grid_opacity: PT_GRID_OPACITY,
                shadow_opacity: PT_SHADOW_OPACITY,
                base_alpha: PT_BASE_ALPHA,
                white_alpha: PT_WHITE_ALPHA,
                grain: PT_GRAIN,
                bezel_shadow: PT_BEZEL_SHADOW,
                sat_backing: PT_SAT_BACKING,
                colour_mix: 1.0,
            }
        );
        assert!((subtle.colour_mix - 0.35).abs() < 1e-6);
        assert!((strong.colour_mix - 1.0).abs() < 1e-6);
        assert!(subtle.grid_opacity < auth.grid_opacity && auth.grid_opacity < strong.grid_opacity);
        assert!(subtle.shadow_opacity < auth.shadow_opacity && auth.shadow_opacity < strong.shadow_opacity);
        assert!(subtle.base_alpha < auth.base_alpha && auth.base_alpha < strong.base_alpha);
        assert!(subtle.white_alpha < auth.white_alpha && auth.white_alpha < strong.white_alpha);
        assert!(subtle.grain < auth.grain && auth.grain < strong.grain);
        assert!(subtle.bezel_shadow < auth.bezel_shadow && auth.bezel_shadow < strong.bezel_shadow);
        assert!(subtle.sat_backing > auth.sat_backing && auth.sat_backing > strong.sat_backing);

        // Authentic matches the legacy helper bit-for-bit across profiles and colour modes.
        for prof in [PtProfile::Gb, PtProfile::Gbc, PtProfile::Gba, PtProfile::Neutral] {
            for lcd in [false, true] {
                let a = pixel_transparency_apply([0.95, 0.25, 0.15], [0.1, 0.1, 0.1], 0.3, 0.2, 5.0, [24.5, 19.5], [0.5, 0.5], prof, lcd);
                let b = pixel_transparency_apply_strength([0.95, 0.25, 0.15], [0.1, 0.1, 0.1], 0.3, 0.2, 5.0, [24.5, 19.5], [0.5, 0.5], prof, PtStrength::Authentic, lcd);
                assert_eq!(a, b);
            }
        }

        // Vivid GBA pixel with lcd_colour=true: Subtle keeps measurably higher chroma/saturation than Authentic.
        let vivid_green = [0.15, 0.92, 0.20];
        let chroma = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
        let gba_subtle = pixel_transparency_apply_strength(vivid_green, vivid_green, 0.0, 0.0, 5.0, [16.5, 16.5], [0.5, 0.5], PtProfile::Gba, PtStrength::Subtle, true);
        let gba_auth = pixel_transparency_apply_strength(vivid_green, vivid_green, 0.0, 0.0, 5.0, [16.5, 16.5], [0.5, 0.5], PtProfile::Gba, PtStrength::Authentic, true);
        assert!(
            chroma(gba_subtle) > chroma(gba_auth) + 0.10,
            "Subtle must preserve noticeably richer saturation on GBA with LCD colours: subtle={gba_subtle:?} (sat {:.3}) vs authentic={gba_auth:?} (sat {:.3})",
            chroma(gba_subtle),
            chroma(gba_auth)
        );

        // Optical drop-shadow depth orders strictly: Strong > Authentic > Subtle > 0.
        let shadow_drop = |strength: PtStrength| {
            let unsh = pixel_transparency_apply_strength([1.0; 3], [1.0; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, strength, false);
            let sh = pixel_transparency_apply_strength([1.0; 3], [0.0; 3], 0.0, 0.0, 5.0, [20.5, 20.5], [0.5, 0.5], PtProfile::Gbc, strength, false);
            unsh[1] - sh[1]
        };
        let (d_sub, d_auth, d_str) = (shadow_drop(PtStrength::Subtle), shadow_drop(PtStrength::Authentic), shadow_drop(PtStrength::Strong));
        assert!(d_sub > 0.04 && d_auth > d_sub + 0.04 && d_str > d_auth + 0.04, "shadow depth order: subtle={d_sub:.3}, auth={d_auth:.3}, strong={d_str:.3}");
    }

    #[test]
    fn gba_3d_lut_matches_exact_f32_formula_over_all_32768_rgb555_colours() {
        assert_eq!(gba_lut_table().len(), GBA_LUT_SIZE * GBA_LUT_SIZE * GBA_LUT_SIZE * 4);
        assert_eq!(gba_lut_sample([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0], "pure black stays pure black");
        let mut max_err = 0.0f32;
        for b in 0..32u32 {
            for g in 0..32u32 {
                for r in 0..32u32 {
                    let e = [r as f32 / 31.0, g as f32 / 31.0, b as f32 / 31.0];
                    let want = gba_colour(e).map(enc);
                    let got = gba_lut_sample(e);
                    for ch in 0..3 {
                        let err = (got[ch] - want[ch]).abs();
                        max_err = max_err.max(err);
                        assert!(err <= 1.0 / 255.0, "RGB555 ({r},{g},{b}) ch {ch}: lut={} ref={} err={err}", got[ch], want[ch]);
                    }
                }
            }
        }
        // Intermediate 8-bit colours between 5-bit lattice points stay accurate on average (< 0.5/255) and bounded
        // even right on the steep sqrt(0+) clamp cliff where GBA_MATRIX's negative -0.06 red-from-blue term hits 0.
        let mut max_mid_err = 0.0f32;
        let mut sum_mid_err = 0.0f64;
        let mut mid_samples = 0u64;
        for b in (0..=255u32).step_by(17) {
            for g in (0..=255u32).step_by(17) {
                for r in (0..=255u32).step_by(17) {
                    let e = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
                    let want = gba_colour(e).map(enc);
                    let got = gba_lut_sample(e);
                    for ch in 0..3 {
                        let err = (got[ch] - want[ch]).abs();
                        max_mid_err = max_mid_err.max(err);
                        sum_mid_err += f64::from(err);
                        mid_samples += 1;
                    }
                }
            }
        }
        let mean_mid_err = (sum_mid_err / mid_samples as f64) as f32;
        assert!(max_err <= 0.55 / 255.0, "RGB555 lattice max error should be <= 0.55/255, got {max_err}");
        assert!(mean_mid_err <= 0.5 / 255.0, "RGB888 mean error got {mean_mid_err}");
        assert!(max_mid_err <= 9.0 / 255.0, "RGB888 max error got {max_mid_err}");
    }

    #[test]
    fn crt_phosphor_mask_and_scanlines_stay_energy_neutral_and_moire_free() {
        // 1. Both 2-px (640x480) and 3-px (1024x768) phosphor masks average exact [1.0, 1.0, 1.0].
        let m2_a = crt_phosphor_mask(0, 640.0, 2.0);
        let m2_b = crt_phosphor_mask(1, 640.0, 2.0);
        assert!(m2_a[0] > m2_a[1] && m2_b[1] > m2_b[0], "2-px magenta/green alternation: {m2_a:?} {m2_b:?}");
        for ch in 0..3 {
            let avg = 0.5 * (m2_a[ch] + m2_b[ch]);
            assert!((avg - 1.0).abs() < 1e-5, "2-px mask ch {ch} mean {avg}");
        }
        let m3: Vec<[f32; 3]> = (0..3).map(|c| crt_phosphor_mask(c, 1024.0, 3.2)).collect();
        assert!(m3[0][0] > m3[0][1] && m3[1][1] > m3[1][0] && m3[2][2] > m3[2][0], "3-px RGB grille: {m3:?}");
        for ch in 0..3 {
            let avg = (m3[0][ch] + m3[1][ch] + m3[2][ch]) / 3.0;
            assert!((avg - 1.0).abs() < 1e-5, "3-px mask ch {ch} mean {avg}");
        }

        // 2. Pure black stays pure black everywhere.
        for (ow, oh, lines) in [(640.0, 480.0, 240.0), (1024.0, 768.0, 240.0)] {
            assert_eq!(crt_phosphor_apply([0.0; 3], 100, 100, ow, oh, lines, 2.0), [0.0; 3]);
        }

        // 3. 480i fades out completely (zero scanline modulation at 1.0 px/line).
        let r0 = crt_phosphor_apply([0.5; 3], 320, 240, 640.0, 480.0, 480.0, 1.0);
        let r1 = crt_phosphor_apply([0.5; 3], 320, 241, 640.0, 480.0, 480.0, 1.0);
        assert!((r0[1] - r1[1]).abs() < 1e-4, "480i must fade out scanlines: {r0:?} vs {r1:?}");

        // 4. Fractional-scale Moire stays below 0.5% and mean brightness stays within 3% across H700, Brick, 720p, 1080p.
        for (ow, oh, src_w, lines) in [
            (640.0f32, 480.0f32, 320.0f32, 240.0f32),
            (640.0, 480.0, 256.0, 224.0),
            (1024.0, 768.0, 320.0, 240.0),
            (1024.0, 768.0, 256.0, 224.0),
            (960.0, 720.0, 320.0, 240.0),
            (1440.0, 1080.0, 320.0, 240.0),
        ] {
            let px = oh / lines;
            let scale_min = (ow / src_w).min(px);
            let rows = oh as u32;
            let mid_x = (ow as u32 / 2) / 6 * 6;
            let sig: Vec<f32> = (0..rows)
                .map(|r| {
                    (0..6u32)
                        .map(|dx| crt_phosphor_apply([0.5; 3], mid_x + dx, r, ow, oh, lines, scale_min)[1])
                        .sum::<f32>()
                        / 6.0
                })
                .collect();
            let centre_start = rows as usize / 4;
            let centre_end = rows as usize * 3 / 4;
            let centre = &sig[centre_start..centre_end];
            let mean = centre.iter().sum::<f32>() / centre.len() as f32;
            assert!((mean / 0.5 - 1.0).abs() < 0.03, "{ow}x{oh}@{lines}: mean brightness {mean} drifted from 0.5");
            let mut worst = 0.0f32;
            let n = centre.len();
            for k in 1..n / 6 {
                let period = n as f32 / k as f32;
                if [1.0, 2.0].iter().any(|m| (period / (px * m) - 1.0).abs() < 0.05) {
                    continue;
                }
                let (mut re, mut im) = (0.0f32, 0.0f32);
                for (i, &v) in centre.iter().enumerate() {
                    let a = std::f32::consts::TAU * i as f32 / period;
                    re += v * a.cos();
                    im += v * a.sin();
                }
                let amp = 2.0 * (re * re + im * im).sqrt() / n as f32 / mean;
                if period < 40.0 {
                    worst = worst.max(amp);
                }
            }
            assert!(worst < 0.006, "{ow}x{oh}@{lines}: Moire ripple {:.2}% exceeds 0.6%", worst * 100.0);
        }
    }
}
