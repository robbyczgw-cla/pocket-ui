//! Zero-allocation-per-frame software video scaler and retro display looks for `pocket-mini-core` on ARMv7
//! handhelds (Miyoo Mini Flip 750x560, Miyoo Mini Plus 640x480, Miyoo Mini v4 750x560) with no GPU.
//!
//! Licensed under GNU GPL-2.0-or-later (see `../LICENSE`). The Pixel Transparency look is inspired by and
//! adapted from `PT-SkyWalker541` (<https://github.com/SkyWalker541/PT-SkyWalker541>) by SkyWalker541,
//! licensed under the MIT License (full notice in `mini/NOTICE.md` and `../NOTICE.md`).
//!
//! All geometry tables, subpixel interpolation taps, LCD/scanline row multipliers and L1-cache-resident
//! Pixel Transparency tables (inspired by PT-SkyWalker541 by SkyWalker541, MIT) are prepared once in
//! [`BlitPlan::prepare`] / [`BlitPlan::prepare_rotated`]. RGB565/RGB1555 decoding uses zero-LUT ARMv7 NEON
//! bit-unpacking (avoiding L2-cache-thrashing 256 KiB lookup tables on the 256 KiB L2 SSD202D), with a
//! 2.5 KiB L1-resident two-segment curve table for warm Game Boy Advance LCD colours matching `pocket-ui`'s
//! `picture_fx`. Steady-state [`BlitPlan::blit_to_xrgb8888`] / [`BlitPlan::blit_rows`] calls allocate zero
//! heap memory and decode each source row at most once per frame, using ARMv7 NEON vector paths with
//! bit-identical scalar fallbacks.

/// Maximum horizontal strip width kept on the stack for zero-allocation row caching (covers 640, 750, 752 and 1024
/// in a single pass; wider targets are processed in horizontal strips without heap allocation).
const STRIP_W: usize = 1024;

/// Opaque black in XRGB8888 (`0xFFRRGGBB`, little-endian BGRA `[0, 0, 0, 255]`).
pub const BLACK: u32 = 0xff00_0000;

/// Fixed-point unity for per-channel gain multipliers (`128 == 1.0`, range `0..=255` -> `0.0..1.992x`).
const GAIN_ONE: u8 = 128;

// Game Boy Advance LCD colour profile constants, matching `src/picture_fx.rs`.
const GBA_GAMMA: f32 = 2.2;
const GBA_DARKEN: f32 = 0.5;
const GBA_LUM: f32 = 0.94;
#[cfg(test)]
const GBA_MATRIX: [[f32; 3]; 3] = [
    [0.82, 0.125, 0.195],
    [0.24, 0.665, 0.075],
    [-0.06, 0.21, 0.73],
];

// LCD pixel grid constants, matching `src/picture_fx.rs`.
const LCD_GAP: f32 = 0.18;
const LCD_DARK: f32 = 0.75;
const LCD_GAIN: f32 = 1.08;
const LCD_FADE_LO: f32 = 1.5;
const LCD_FADE_HI: f32 = 2.5;

// Cozy CRT scanline constants, tuned for 2.0x to 2.5x vertical scales (640x480 and 750x560).
// Uses a strictly Nyquist-bandlimited fundamental sine wave (`sin(2*pi*p)`) so fractional scales like
// SNES 224->480 (2.143x) and PS1 240->560 (2.333x) have zero low-frequency moire beating while exact
// 2.0x (240->480) cleanly hits peak (+1) and trough (-1) rows with zero vertical image shift.
const SCAN_BASE: f32 = 0.93;
const SCAN_AMP: f32 = 0.14;
const SCAN_FADE_LO: f32 = 1.4;
const SCAN_FADE_HI: f32 = 1.95;
const SCAN_WARM_R: f32 = 1.03;
const SCAN_WARM_G: f32 = 1.00;
const SCAN_WARM_B: f32 = 0.96;

// Pixel Transparency constants, matching `src/picture_fx.rs`
// (inspired by PT-SkyWalker541 by SkyWalker541, MIT).
const PT_GAP: f32 = 0.16;
const PT_GRID_OPACITY: f32 = 0.44;
const PT_GRID_SHADE: f32 = 0.92;
const PT_GRID_DARK_SHADE: f32 = 0.82;
const PT_GRAIN: f32 = 0.18;
const PT_BASE_ALPHA: f32 = 0.14;
const PT_WHITE_ALPHA: f32 = 0.46;
const PT_SAT_BACKING: f32 = 0.90;
const PT_SAT_KEEP: f32 = 1.25;
const PT_SHADOW_DX: f32 = 0.58;
const PT_SHADOW_DY: f32 = 0.58;
const PT_SHADOW_OPACITY: f32 = 0.48;
const PT_SHADOW_REVEAL: f32 = 0.56;
const PT_BEZEL_SHADOW: f32 = 0.16;
/// Seamless matte-paper grain tile side (64x64 = 4 KiB, stays permanently inside the 32 KiB L1D cache).
const PT_GRAIN_SIZE: usize = 64;
const PT_GRAIN_MID: u8 = 128;
const PT_GRAIN_COARSE: f32 = 0.65;
/// Left padding bytes in the expanded luma row buffers so `dx - shift_x` never branches in the NEON inner loop.
const PT_LUMA_PAD: usize = 4;
/// Source-width fastpath limit for Pixel Transparency (covers GB 160, GBC 160, GBA 240, GG 160, NGP 160, WS 224, PSP 480).
const PT_SRC_W: usize = 512;

/// Runtime ARMv7 NEON probe via Linux `AT_HWCAP` (`HWCAP_NEON = 1 << 12`), cached in an atomic byte.
/// Stable `rustc` treats `#[cfg(target_feature = "neon")]` on 32-bit ARM as always false, so the
/// hand-tuned ARMv7 NEON paths use stable `core::arch::asm!` gated by this probe instead.
#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
pub fn has_arm_neon() -> bool {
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
            // SAFETY: `getauxval` is a standard Linux/glibc auxiliary-vector query taking no pointers.
            let ok = (unsafe { getauxval(AT_HWCAP) } & HWCAP_NEON) != 0;
            STATE.store(if ok { 2 } else { 1 }, Ordering::Relaxed);
            ok
        }
    }
}

#[cfg(not(all(target_arch = "arm", target_endian = "little", target_os = "linux")))]
#[inline]
pub fn has_arm_neon() -> bool {
    false
}

// Q15 fixed-point GBA colour matrix coefficients (`round(GBA_MATRIX[col][row] * 32768)`).
const GBA_M00: i16 = 26870; // 0.820 * 32768
const GBA_M10: i16 = 7864;  // 0.240 * 32768
const GBA_M20: i16 = -1966; // -0.060 * 32768
const GBA_M01: i16 = 4096;  // 0.125 * 32768
const GBA_M11: i16 = 21791; // 0.665 * 32768
const GBA_M21: i16 = 6881;  // 0.210 * 32768
const GBA_M02: i16 = 6390;  // 0.195 * 32768
const GBA_M12: i16 = 2458;  // 0.075 * 32768
const GBA_M22: i16 = 23921; // 0.730 * 32768

/// System-specific reflective LCD backing profile for [`CoreLook::PixelTransparency`]
/// (inspired by PT-SkyWalker541 by SkyWalker541, MIT).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

impl PtProfile {
    /// Reflective backing tint (encoded RGB, `0..1`) matching `src/picture_fx.rs::PtProfile::backing_tint`.
    pub const fn backing_tint(self) -> [f32; 3] {
        match self {
            Self::Gb => [0.75, 0.79, 0.62],
            Self::Gbc => [0.81, 0.84, 0.78],
            Self::Gba => [0.88, 0.89, 0.87],
            Self::Neutral => [0.84, 0.85, 0.82],
        }
    }

    /// Raw luminance threshold above which low-saturation pixels count as translucent "off" LCD cells.
    pub const fn white_threshold(self) -> f32 {
        match self {
            Self::Gb => 0.88,
            Self::Gbc => 0.84,
            Self::Gba => 0.78,
            Self::Neutral => 0.84,
        }
    }

    /// Tightness of the subtle recessed-bezel edge shadow (higher = narrower border).
    pub const fn bezel_scale(self) -> f32 {
        match self {
            Self::Gb => 34.0,
            Self::Gbc => 44.0,
            Self::Gba => 60.0,
            Self::Neutral => 50.0,
        }
    }

    /// Picks the reflective LCD backing profile for a console id (`gb`, `gbc`, `gba`, etc.).
    pub fn for_system(system: &str) -> Self {
        let id = system.trim();
        let is = |name| id.eq_ignore_ascii_case(name);
        if is("gb") || is("sgb") || is("gbh") || is("pokemini") {
            Self::Gb
        } else if is("gbc") || is("gbch") {
            Self::Gbc
        } else if is("gba") || is("gbah") || is("gbav") {
            Self::Gba
        } else {
            Self::Neutral
        }
    }
}

/// Strength preset for [`CoreLook::PixelTransparency`].
///
/// Adjusts only the precomputed [`PtPlan`] lookup tables and stage-1 GBA colour mix,
/// keeping zero extra instructions in the ARMv7 NEON composition hot loops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PtStrength {
    /// Preserves vivid original colours (`colour_mix = 0.35` on GBA) with lighter LCD grid and drop shadows.
    Subtle,
    /// Balanced reflective LCD look (default, bit-identical to 0.12.1).
    #[default]
    Authentic,
    /// Deeper optical drop shadows, stronger pixel grid and fuller paper grain.
    Strong,
}

impl PtStrength {
    pub const ALL: [PtStrength; 3] = [PtStrength::Subtle, PtStrength::Authentic, PtStrength::Strong];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Subtle => "Subtle",
            Self::Authentic => "Authentic",
            Self::Strong => "Strong",
        }
    }

    pub fn step(self, dir: i32) -> Self {
        let at = Self::ALL.iter().position(|&s| s == self).unwrap_or(1) as i32;
        Self::ALL[(at + dir).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    pub const fn grid_opacity(self) -> f32 {
        match self {
            Self::Subtle => 0.26,
            Self::Authentic => PT_GRID_OPACITY,
            Self::Strong => 0.58,
        }
    }

    pub const fn shadow_opacity(self) -> f32 {
        match self {
            Self::Subtle => 0.28,
            Self::Authentic => PT_SHADOW_OPACITY,
            Self::Strong => 0.68,
        }
    }

    pub const fn base_alpha(self) -> f32 {
        match self {
            Self::Subtle => 0.07,
            Self::Authentic => PT_BASE_ALPHA,
            Self::Strong => 0.20,
        }
    }

    pub const fn white_alpha(self) -> f32 {
        match self {
            Self::Subtle => 0.28,
            Self::Authentic => PT_WHITE_ALPHA,
            Self::Strong => 0.58,
        }
    }

    pub const fn grain(self) -> f32 {
        match self {
            Self::Subtle => 0.10,
            Self::Authentic => PT_GRAIN,
            Self::Strong => 0.24,
        }
    }

    pub const fn bezel_shadow(self) -> f32 {
        match self {
            Self::Subtle => 0.09,
            Self::Authentic => PT_BEZEL_SHADOW,
            Self::Strong => 0.22,
        }
    }

    pub const fn sat_backing(self) -> f32 {
        match self {
            Self::Subtle => 0.95,
            Self::Authentic => PT_SAT_BACKING,
            Self::Strong => 0.85,
        }
    }

    pub const fn colour_mix(self) -> f32 {
        match self {
            Self::Subtle => 0.35,
            Self::Authentic => 1.0,
            Self::Strong => 1.0,
        }
    }
}

/// Libretro video frame pixel format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// 16-bit RGB565 little-endian (`RRRRRGGGGGGBBBBB`), default for most 8/16/32-bit cores.
    Rgb565,
    /// 32-bit XRGB8888 little-endian (`XXXXXXXXRRRRRRRRGGGGGGGGBBBBBBBB`).
    Xrgb8888,
    /// 16-bit 0RGB1555 little-endian (`0RRRRRGGGGGBBBBB`, `RETRO_PIXEL_FORMAT_0RGB1555`).
    Rgb1555,
}

impl PixelFormat {
    /// Bytes per source pixel.
    #[inline]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgb565 | PixelFormat::Rgb1555 => 2,
            PixelFormat::Xrgb8888 => 4,
        }
    }

    /// Maps a libretro `RETRO_PIXEL_FORMAT_*` enum value (`0` = 0RGB1555, `1` = XRGB8888, `2` = RGB565).
    #[inline]
    pub const fn from_retro(value: u32) -> Option<Self> {
        match value {
            0 => Some(PixelFormat::Rgb1555),
            1 => Some(PixelFormat::Xrgb8888),
            2 => Some(PixelFormat::Rgb565),
            _ => None,
        }
    }
}

/// Core frame rotation from `RETRO_ENVIRONMENT_SET_ROTATION` (counter-clockwise quarter turns).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Rotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    /// Maps a libretro `RETRO_ENVIRONMENT_SET_ROTATION` value (`0..=3`, masked to 2 bits).
    #[inline]
    pub const fn from_retro(turns: u32) -> Self {
        match turns & 3 {
            1 => Rotation::Deg90,
            2 => Rotation::Deg180,
            3 => Rotation::Deg270,
            _ => Rotation::Deg0,
        }
    }

    /// Returns `true` for 90 and 270 degree rotations, which swap width and height.
    #[inline]
    pub const fn swaps_axes(self) -> bool {
        matches!(self, Rotation::Deg90 | Rotation::Deg270)
    }
}

/// Picture placement and scaling mode inside the destination framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScaleMode {
    /// Display aspect ratio corrected (using core `aspect_ratio` when positive, else square pixels), centered.
    Aspect,
    /// Largest exact integer scale (`1x`, `2x`, `3x`, `4x`, ...), centered. Falls back to `Aspect` if larger than screen.
    Integer,
    /// Fills the entire destination screen.
    Full,
}

/// Display look applied during scaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CoreLook {
    /// Crisp nearest-neighbour scaling.
    Clean,
    /// Subpixel-balanced crisp-edge interpolation (flat pixel interiors, 1-output-pixel blend on fractional edges).
    Sharp,
    /// Subtle handheld LCD pixel grid using analytical gap coverage (moire-free at fractional scales).
    Lcd,
    /// Warm subtle CRT scanlines with brightness compensation (moire-free at fractional scales).
    Scanlines,
    /// Reflective handheld LCD look with optical drop shadows, paper grain and Moire-free grid
    /// (inspired by PT-SkyWalker541 by SkyWalker541, MIT).
    PixelTransparency(PtProfile, PtStrength),
}

/// The row-cached looks (`rows_filtered`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    Sharp,
    Lcd,
    Scanlines,
}

/// Destination rectangle in framebuffer pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Precomputed 1D crisp-interpolation tap.
/// Normalized so `w == 0` means pure `i0` (no interpolation needed); otherwise `w` is in `1..=255`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SharpTap {
    i0: u16,
    i1: u16,
    w: u16,
}

/// Horizontal run of identical source pixels for `CoreLook::Clean`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CleanRun {
    sx: u16,
    count: u16,
}

/// Precomputed per-row scanline blend and warm RGB gain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScanRow {
    y0: u16,
    y1: u16,
    /// Blend weight of `y1` in `0..=255` (`0` means pure `y0`).
    wy: u16,
    /// Fixed-point gains (`128 == 1.0`).
    gr: u8,
    gg: u8,
    gb: u8,
}

/// Precomputed per-output-row parameters for [`CoreLook::PixelTransparency`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PtRow {
    /// Logical source row for the foreground LCD pixel (`floor((dy + 0.5) / sy)`).
    sy: u16,
    /// Logical source row for the upper-left optical drop shadow (`sy` or `sy.saturating_sub(1)`).
    sh_y: u16,
    /// Vertical gap mix `round(cy * fade * PT_GRID_OPACITY * 256.0)` (`0` means `cy == 0` fastpath).
    gap_mix_y: u8,
    /// `255 - cy_q8` used to combine horizontal gap mix when `gap_mix_y > 0`.
    inv_cy: u8,
    /// Vertical bezel edge factor (`0..=255`, `255` in interior).
    bezel_y: u8,
}

/// Compact L1-cache-resident tables for [`CoreLook::PixelTransparency`] (~9 KiB total, zero L2 thrashing).
struct PtPlan {
    tint_rgb: [u8; 3],
    /// Horizontal shadow offset in output columns (`1..=PT_LUMA_PAD`).
    shift_x: usize,
    /// Fixed-point shadow opacity `round(fade * strength.shadow_opacity() * 256.0)`.
    shadow_op: u8,
    /// Fixed-point translucent-white floor `round(strength.white_alpha() * 256.0)`.
    white_alpha_q8: u8,
    /// Fixed-point saturated-backing multiplier `round(strength.sat_backing() * 256.0)`.
    sat_backing_q8: u8,
    /// Fixed-point stage-1 GBA LCD colour mix `round(strength.colour_mix() * 256.0)` (`256 == 1.0`).
    colour_mix_q8: u16,
    /// Fixed-point recessed-bezel edge shadow `round(strength.bezel_shadow() * 256.0)`.
    bezel_shadow_q8: u32,
    /// Exact integer horizontal scale (`2`, `3`, or `4`) when `rect.w == eff_w * k`, else `0`.
    int_x: u8,
    /// Whether every run in `x_runs` has `count <= 4` (enables branchless 32-bit broadcast expansion).
    runs_le4: bool,
    /// Center-aligned nearest horizontal runs (`floor((dx + 0.5) / sx)`).
    x_runs: Vec<CleanRun>,
    /// Per-output-row geometry, shadow row, vertical gap mix and bezel factor.
    rows: Vec<PtRow>,
    /// Per-output-column horizontal gap mix `round(cx * fade * PT_GRID_OPACITY * 256.0)` (`0..=113`).
    gap_mix_x: Vec<u8>,
    /// Per-output-column bezel edge factor (`0..=255`, `255` in interior).
    bezel_x: Vec<u8>,
    /// Number of columns on each side where `bezel_x < 255`.
    bezel_edge_cols: usize,
    /// 64x64 L1-resident seamless paper-grain multipliers in Q7 (`128 == 1.0`), pre-scaled by `fade * PT_GRAIN`.
    grain_q7: [u8; PT_GRAIN_SIZE * PT_GRAIN_SIZE],
    /// Compact 256-byte source-pixel response curves (1,792 bytes total, 100% L1D resident).
    sat_w: [u8; 256],
    alpha_luma: [u8; 256],
    white_luma: [u8; 256],
    inv_sat: [u8; 256],
    shadow_rev: [u8; 256],
    grid_dk: [u8; 256],
    grid_bg: [u8; 256],
}

/// Precomputed scaling plan and L1-friendly lookup tables for fast zero-allocation frame blitting.
pub struct BlitPlan {
    src_w: u32,
    src_h: u32,
    eff_w: u32,
    aspect: f32,
    dst_w: u32,
    dst_h: u32,
    scale: ScaleMode,
    look: CoreLook,
    gba_lcd_colours: bool,
    rotation: Rotation,
    rect: Rect,
    /// Exact integer horizontal scale (`2`, `3`, or `4`) for `Clean`, else `0`.
    clean_int_x: u8,
    /// Destination X run-length encoding for `Clean`.
    x_runs: Vec<CleanRun>,
    /// Destination Y -> source logical Y map (for `Clean`).
    y_map: Vec<u16>,
    /// Crisp horizontal taps (used by `Sharp`, `Lcd`, `Scanlines`).
    x_taps: Vec<SharpTap>,
    /// Crisp vertical taps (used by `Sharp`, `Lcd`).
    y_taps: Vec<SharpTap>,
    /// Per-column fixed-point gain (`128 == 1.0`) for `Lcd` vertical grid lines and cell boost.
    lcd_x_gain: Vec<u8>,
    /// Per-row fixed-point gain (`128 == 1.0`) for `Lcd` horizontal grid lines.
    lcd_y_gain: Vec<u8>,
    /// Per-row analytical trapezoid beam blend and warm RGB gain for `Scanlines`.
    scan_rows: Vec<ScanRow>,
    /// L1-resident tables for `CoreLook::PixelTransparency`, `None` for all other looks.
    pt: Option<Box<PtPlan>>,
}

impl BlitPlan {
    /// Builds a blit plan for an unrotated core frame (`Rotation::Deg0`).
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        src_w: u32,
        src_h: u32,
        aspect: f32,
        dst_w: u32,
        dst_h: u32,
        scale: ScaleMode,
        look: CoreLook,
        gba_lcd_colours: bool,
    ) -> Self {
        Self::prepare_rotated(src_w, src_h, aspect, dst_w, dst_h, scale, look, gba_lcd_colours, Rotation::Deg0)
    }

    /// Builds a blit plan for a core frame with an explicit [`Rotation`].
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_rotated(
        src_w: u32,
        src_h: u32,
        aspect: f32,
        dst_w: u32,
        dst_h: u32,
        scale: ScaleMode,
        look: CoreLook,
        gba_lcd_colours: bool,
        rotation: Rotation,
    ) -> Self {
        let (eff_w, eff_h) = if rotation.swaps_axes() { (src_h, src_w) } else { (src_w, src_h) };
        let rect = compute_rect(eff_w, eff_h, aspect, dst_w, dst_h, scale);
        if gba_lcd_colours {
            let _ = gba_colour_lut();
        }

        let rw = rect.w as usize;
        let rh = rect.h as usize;

        let mut clean_int_x = 0u8;
        let mut x_runs = Vec::new();
        let mut y_map = Vec::new();
        let mut x_taps = Vec::new();
        let mut y_taps = Vec::new();
        let mut lcd_x_gain = Vec::new();
        let mut lcd_y_gain = Vec::new();
        let mut scan_rows = Vec::new();
        let mut pt = None;

        if rw > 0 && rh > 0 && eff_w > 0 && eff_h > 0 {
            match look {
                CoreLook::Clean => {
                    let x_map = build_nearest_map(eff_w, rect.w);
                    x_runs = build_clean_runs(&x_map);
                    y_map = build_nearest_map(eff_h, rect.h);
                    clean_int_x = exact_int_scale(eff_w, rect.w);
                }
                CoreLook::Sharp => {
                    x_taps = build_sharp_taps(eff_w, rect.w);
                    y_taps = build_sharp_taps(eff_h, rect.h);
                }
                CoreLook::Lcd => {
                    x_taps = build_sharp_taps(eff_w, rect.w);
                    y_taps = build_sharp_taps(eff_h, rect.h);
                    let (gx, gy) = build_lcd_gains(eff_w, eff_h, rect.w, rect.h);
                    lcd_x_gain = gx;
                    lcd_y_gain = gy;
                }
                CoreLook::Scanlines => {
                    x_taps = build_sharp_taps(eff_w, rect.w);
                    scan_rows = build_scanline_rows(eff_h, rect.h);
                }
                CoreLook::PixelTransparency(profile, strength) => {
                    pt = Some(Box::new(build_pt_plan(eff_w, eff_h, rect.w, rect.h, profile, strength)));
                }
            }
        }

        Self {
            src_w,
            src_h,
            eff_w,
            aspect,
            dst_w,
            dst_h,
            scale,
            look,
            gba_lcd_colours,
            rotation,
            rect,
            clean_int_x,
            x_runs,
            y_map,
            x_taps,
            y_taps,
            lcd_x_gain,
            lcd_y_gain,
            scan_rows,
            pt,
        }
    }

    /// Destination rectangle inside the framebuffer where the scaled picture is written.
    #[inline]
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// Destination canvas dimensions `(dst_w, dst_h)`.
    #[inline]
    pub const fn dst_size(&self) -> (u32, u32) {
        (self.dst_w, self.dst_h)
    }

    /// Raw source frame dimensions `(src_w, src_h)` before rotation.
    #[inline]
    pub const fn src_size(&self) -> (u32, u32) {
        (self.src_w, self.src_h)
    }

    /// Active scaling mode.
    #[inline]
    pub const fn scale_mode(&self) -> ScaleMode {
        self.scale
    }

    /// Active display look.
    #[inline]
    pub const fn look(&self) -> CoreLook {
        self.look
    }

    /// Whether Game Boy Advance LCD colour correction is folded into the LUT.
    #[inline]
    pub const fn gba_lcd_colours(&self) -> bool {
        self.gba_lcd_colours
    }

    /// Active core rotation.
    #[inline]
    pub const fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Returns `true` if this plan already matches the given parameters and does not need rebuilding.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn matches(
        &self,
        src_w: u32,
        src_h: u32,
        aspect: f32,
        dst_w: u32,
        dst_h: u32,
        scale: ScaleMode,
        look: CoreLook,
        gba_lcd_colours: bool,
        rotation: Rotation,
    ) -> bool {
        self.src_w == src_w
            && self.src_h == src_h
            && self.aspect.to_bits() == aspect.to_bits()
            && self.dst_w == dst_w
            && self.dst_h == dst_h
            && self.scale == scale
            && self.look == look
            && self.gba_lcd_colours == gba_lcd_colours
            && self.rotation == rotation
    }

    /// Clears the border areas outside [`Self::rect`] to opaque black (`0xFF000000`).
    /// Call once after creating or changing a plan (or when switching buffers) instead of clearing every frame.
    pub fn clear_borders(&self, dst_pixels: &mut [u32], dst_stride: usize) {
        let dw = self.dst_w as usize;
        let dh = self.dst_h as usize;
        if dw == 0 || dh == 0 || dst_stride < dw || dst_pixels.len() < (dh - 1) * dst_stride + dw {
            return;
        }
        let rx = (self.rect.x as usize).min(dw);
        let ry = (self.rect.y as usize).min(dh);
        let rw = (self.rect.w as usize).min(dw - rx);
        let rh = (self.rect.h as usize).min(dh - ry);

        // Top border rows.
        for y in 0..ry {
            let off = y * dst_stride;
            dst_pixels[off..off + dw].fill(BLACK);
        }
        // Left and right side bars on picture rows.
        if rx > 0 || rx + rw < dw {
            for y in ry..ry + rh {
                let off = y * dst_stride;
                if rx > 0 {
                    dst_pixels[off..off + rx].fill(BLACK);
                }
                if rx + rw < dw {
                    dst_pixels[off + rx + rw..off + dw].fill(BLACK);
                }
            }
        }
        // Bottom border rows.
        for y in ry + rh..dh {
            let off = y * dst_stride;
            dst_pixels[off..off + dw].fill(BLACK);
        }
    }

    /// Blits and scales a libretro video frame into an XRGB8888 (`0xFFRRGGBB`) destination buffer.
    ///
    /// - `src_bytes`: raw frame buffer bytes from the core.
    /// - `pitch`: bytes per source row (may include padding beyond `src_w * fmt.bytes_per_pixel()`).
    /// - `fmt`: input [`PixelFormat`].
    /// - `dst_pixels`: target pixel buffer (`0xFFRRGGBB` per pixel).
    /// - `dst_stride`: target row stride in `u32` pixels (must be `>= rect.x + rect.w`).
    ///
    /// Writes only inside [`Self::rect`] and performs zero heap allocations. Call [`Self::clear_borders`]
    /// once on geometry change to keep letterbox/pillarbox bars black.
    pub fn blit_to_xrgb8888(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        dst_pixels: &mut [u32],
        dst_stride: usize,
    ) {
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let rx = self.rect.x as usize;
        let ry = self.rect.y as usize;
        let sw = self.src_w as usize;
        let sh = self.src_h as usize;
        let bpp = fmt.bytes_per_pixel();

        if rw == 0 || rh == 0 || sw == 0 || sh == 0 || pitch < sw * bpp || dst_stride < rx + rw {
            return;
        }
        let needed_dst = (ry + rh - 1) * dst_stride + rx + rw;
        if dst_pixels.len() < needed_dst {
            return;
        }
        let needed_src = (sh - 1) * pitch + sw * bpp;
        if src_bytes.len() < needed_src {
            return;
        }

        self.blit_rows(src_bytes, pitch, fmt, &mut |dy, x, row| {
            let off = (ry + dy) * dst_stride + rx + x;
            dst_pixels[off..off + row.len()].copy_from_slice(row);
        });
    }

    /// The scaled picture row by row, for a destination that is not a plain buffer (the framebuffer's page, written
    /// straight from here: no full-size canvas in between). `emit(dy, x, row)` gets picture row `dy` of [`Self::rect`]
    /// (0 is its top) from column `x` of the rect (0 unless the rect is wider than 1024), opaque `0xFFRRGGBB`. Rows come
    /// top to bottom, each once; `blit_to_xrgb8888` is this into a buffer, so both give the same pixels.
    /// Zero heap allocations: every row buffer is on the stack.
    pub fn blit_rows(&self, src_bytes: &[u8], pitch: usize, fmt: PixelFormat, emit: &mut dyn FnMut(usize, usize, &[u32])) {
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let sw = self.src_w as usize;
        let sh = self.src_h as usize;
        let bpp = fmt.bytes_per_pixel();
        if rw == 0 || rh == 0 || sw == 0 || sh == 0 || pitch < sw * bpp || src_bytes.len() < (sh - 1) * pitch + sw * bpp {
            return;
        }
        match self.look {
            CoreLook::Clean => self.rows_clean(src_bytes, pitch, fmt, emit),
            CoreLook::Sharp => self.rows_filtered(src_bytes, pitch, fmt, Filter::Sharp, emit),
            CoreLook::Lcd => self.rows_filtered(src_bytes, pitch, fmt, Filter::Lcd, emit),
            CoreLook::Scanlines => self.rows_filtered(src_bytes, pitch, fmt, Filter::Scanlines, emit),
            CoreLook::PixelTransparency(_, _) => self.rows_pixel_transparency(src_bytes, pitch, fmt, emit),
        }
    }

    /// `Clean`: one source row made once into a row buffer, handed out again for every picture row it covers.
    fn rows_clean(&self, src_bytes: &[u8], pitch: usize, fmt: PixelFormat, emit: &mut dyn FnMut(usize, usize, &[u32])) {
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let gba = self.gba_lcd_colours;
        let (src_w, src_h) = (self.src_w as usize, self.src_h as usize);
        let eff_w = self.eff_w as usize;
        let mut strip_x = 0;
        while strip_x < rw {
            let strip_len = (rw - strip_x).min(STRIP_W);
            let mut row = [0u32; STRIP_W];
            let mut src_row = [0u32; STRIP_W];
            let mut prev_sy = usize::MAX;
            for dy in 0..rh {
                let sy = self.y_map[dy] as usize;
                if sy != prev_sy {
                    let out = &mut row[..strip_len];
                    if strip_len == rw && self.rotation == Rotation::Deg0 {
                        if self.clean_int_x != 0 && eff_w <= STRIP_W {
                            decode_logical_row(
                                src_bytes,
                                pitch,
                                fmt,
                                gba,
                                src_w,
                                src_h,
                                Rotation::Deg0,
                                sy,
                                &mut src_row[..eff_w],
                            );
                            expand_u32_int(&src_row[..eff_w], out, self.clean_int_x);
                        } else if eff_w <= STRIP_W {
                            decode_logical_row(
                                src_bytes,
                                pitch,
                                fmt,
                                gba,
                                src_w,
                                src_h,
                                Rotation::Deg0,
                                sy,
                                &mut src_row[..eff_w],
                            );
                            expand_u32_runs(&src_row[..eff_w], &self.x_runs, out);
                        } else {
                            blit_clean_row_deg0(&src_bytes[sy * pitch..], fmt, gba, &self.x_runs, out);
                        }
                    } else {
                        // Turned cores (and pictures wider than a strip): the runs cut to the strip, pixel by pixel.
                        let mut x = 0usize;
                        for run in &self.x_runs {
                            let n = run.count as usize;
                            let (lo, hi) = (x.max(strip_x), (x + n).min(strip_x + strip_len));
                            if lo < hi {
                                let px = read_logical_pixel(src_bytes, pitch, fmt, gba, src_w, src_h, self.rotation, run.sx as usize, sy);
                                out[lo - strip_x..hi - strip_x].fill(px);
                            }
                            x += n;
                        }
                    }
                    prev_sy = sy;
                }
                emit(dy, strip_x, &row[..strip_len]);
            }
            strip_x += strip_len;
        }
    }

    /// `PixelTransparency`: reflective handheld LCD look with upper-left optical drop shadows, L1-resident
    /// 64x64 matte-paper grain, analytical Moire-free pixel grid and recessed-bezel edge shadow, on the calling
    /// thread. The game's frames on a dual-core handheld go through [`Self::blit_rows_shared`] instead.
    fn rows_pixel_transparency(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        emit: &mut dyn FnMut(usize, usize, &[u32]),
    ) {
        self.rows_pixel_transparency_range(src_bytes, pitch, fmt, 0, self.rect.h as usize, emit);
    }

    /// [`Self::blit_rows`] into a destination that two threads can fill at once (the framebuffer's page): the same
    /// rows and pixels, but `emit` may be called from a second core for other rows while this one runs, each row once
    /// and never by two threads. `Pixel Transparency` on a dual-core handheld (the Mini's two Cortex-A7) renders the
    /// top half here and the bottom half on the other core, each keeping its working set in its own L1D and writing
    /// its rows straight into the destination; it has joined the other core when it returns. Every other look is
    /// [`Self::blit_rows`] on the calling thread.
    pub fn blit_rows_shared(&self, src_bytes: &[u8], pitch: usize, fmt: PixelFormat, emit: &(dyn Fn(usize, usize, &[u32]) + Sync)) {
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let sw = self.src_w as usize;
        let sh = self.src_h as usize;
        let bpp = fmt.bytes_per_pixel();
        let valid = rw > 0 && rh > 0 && sw > 0 && sh > 0 && pitch >= sw * bpp && src_bytes.len() >= (sh - 1) * pitch + sw * bpp;
        let split = valid && matches!(self.look, CoreLook::PixelTransparency(_, _)) && rw <= STRIP_W && rh >= 200;
        if split && pt_parallel_available() {
            if let Some(worker) = pt_band_worker() {
                if let Ok(_busy) = worker.call_lock.try_lock() {
                    let mid = rh / 2;
                    // SAFETY: only the lifetime is erased (the same fat pointer); `wait` below joins the worker before
                    // this function returns or unwinds, so `emit` outlives every call the worker makes.
                    let emit_ptr = unsafe {
                        std::mem::transmute::<*const (dyn Fn(usize, usize, &[u32]) + Sync + '_), *const (dyn Fn(usize, usize, &[u32]) + Sync + 'static)>(
                            emit as *const _,
                        )
                    };
                    let job = PtBandJob {
                        plan: self as *const BlitPlan,
                        src_ptr: src_bytes.as_ptr(),
                        src_len: src_bytes.len(),
                        pitch,
                        fmt,
                        y_start: mid,
                        y_end: rh,
                        emit: emit_ptr,
                    };
                    let wait = PtJoinGuard::dispatch(worker, job);
                    self.rows_pixel_transparency_range(src_bytes, pitch, fmt, 0, mid, &mut |dy, x, row| emit(dy, x, row));
                    drop(wait);
                    return;
                }
            }
        }
        self.blit_rows(src_bytes, pitch, fmt, &mut |dy, x, row| emit(dy, x, row));
    }

    /// Single-thread range renderer for `PixelTransparency` over output rows `[y_start..y_end)`.
    /// Zero heap allocations per frame; entire working set stays inside the 32 KiB L1D cache.
    fn rows_pixel_transparency_range(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        y_start: usize,
        y_end: usize,
        emit: &mut dyn FnMut(usize, usize, &[u32]),
    ) {
        let Some(pt) = self.pt.as_deref() else { return };
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let y_end = y_end.min(rh);
        if y_start >= y_end {
            return;
        }
        let eff_w = self.eff_w as usize;
        let (src_w, src_h) = (self.src_w as usize, self.src_h as usize);
        let gba = self.gba_lcd_colours;
        let shift_x = pt.shift_x;

        // Reusable source-row scratch (hoisted outside row loop: zero per-row stack zeroing).
        let mut scratch = PtSrcScratch::new();

        let mut strip_x = 0;
        while strip_x < rw {
            let strip_len = (rw - strip_x).min(STRIP_W);
            let gap_mix_x = &pt.gap_mix_x[strip_x..strip_x + strip_len];
            let bezel_x = &pt.bezel_x[strip_x..strip_x + strip_len];

            // Packed expanded row caches (+4 slack entries for branchless runs_le4 stores).
            // `pix_rgba`:  little-endian [pix_b, pix_g, pix_r, alpha_base]
            // `back_rgba`: little-endian [back_b, back_g, back_r, shadow_rev]
            // `grid_pair`: little-endian [grid_dk, grid_bg]
            // `w_pair_x`:  little-endian [w_dk_x, w_bg_x] (precomputed once per source row for cy == 0 rows)
            let mut pix_rgba = [0u32; STRIP_W + 4];
            let mut back_rgba = [0u32; STRIP_W + 4];
            let mut grid_pair = [0u16; STRIP_W + 4];
            let mut w_pair_x = [0u16; STRIP_W + 4];
            // Two-slot luma cache with PT_LUMA_PAD left-clamped slack so `dx - shift_x` never branches.
            let mut luma_slots = [[0u8; STRIP_W + PT_LUMA_PAD + 4]; 2];
            let mut luma_sy = [usize::MAX; 2];
            let mut curr_slot = 0usize;
            let mut curr_sy = usize::MAX;
            let mut out = [0u32; STRIP_W];

            for dy in y_start..y_end {
                let pt_row = pt.rows[dy];
                let sy = pt_row.sy as usize;
                let sh_y = pt_row.sh_y as usize;

                if sy != curr_sy {
                    // Pick the luma slot that does NOT hold `sh_y` (zero-copy swap on sequential rows!).
                    let next_slot = if luma_sy[0] == sy {
                        0
                    } else if luma_sy[1] == sy {
                        1
                    } else if luma_sy[0] != sh_y {
                        0
                    } else {
                        1
                    };
                    prepare_pt_row(
                        src_bytes,
                        pitch,
                        fmt,
                        gba,
                        src_w,
                        src_h,
                        eff_w,
                        self.rotation,
                        sy,
                        pt,
                        strip_x,
                        strip_len,
                        rw,
                        &mut scratch,
                        &mut pix_rgba,
                        &mut back_rgba,
                        &mut grid_pair,
                        &mut luma_slots[next_slot],
                    );
                    luma_sy[next_slot] = sy;
                    curr_slot = next_slot;
                    curr_sy = sy;
                    // Precompute horizontal grid weights once per source row for the ~60% cy==0 rows.
                    mul_grid_pair_q8(&mut w_pair_x[..strip_len], &grid_pair[..strip_len], gap_mix_x);
                }

                let sh_slot = if sh_y == sy {
                    curr_slot
                } else if luma_sy[0] == sh_y {
                    0
                } else if luma_sy[1] == sh_y {
                    1
                } else {
                    // Downscaling or band start: decode only `sh_y`'s luma into the non-current slot.
                    let other = 1 - curr_slot;
                    prepare_pt_luma_only(
                        src_bytes,
                        pitch,
                        fmt,
                        src_w,
                        src_h,
                        eff_w,
                        self.rotation,
                        sh_y,
                        pt,
                        strip_x,
                        strip_len,
                        rw,
                        &mut scratch.luma,
                        &mut luma_slots[other],
                    );
                    luma_sy[other] = sh_y;
                    other
                };

                let luma_curr = &luma_slots[curr_slot][PT_LUMA_PAD..PT_LUMA_PAD + strip_len];
                let nb_luma = &luma_slots[sh_slot][PT_LUMA_PAD - shift_x..PT_LUMA_PAD - shift_x + strip_len];
                let grain_row = &pt.grain_q7[(dy & (PT_GRAIN_SIZE - 1)) * PT_GRAIN_SIZE..(dy & (PT_GRAIN_SIZE - 1)) * PT_GRAIN_SIZE + PT_GRAIN_SIZE];
                let dst = &mut out[..strip_len];

                if pt_row.gap_mix_y == 0 {
                    pt_compose_row_cy0(
                        dst,
                        &pix_rgba[..strip_len],
                        &back_rgba[..strip_len],
                        &w_pair_x[..strip_len],
                        luma_curr,
                        nb_luma,
                        grain_row,
                        pt.shadow_op,
                    );
                } else {
                    pt_compose_row_cy(
                        dst,
                        &pix_rgba[..strip_len],
                        &back_rgba[..strip_len],
                        &grid_pair[..strip_len],
                        gap_mix_x,
                        luma_curr,
                        nb_luma,
                        grain_row,
                        pt.shadow_op,
                        pt_row.gap_mix_y,
                        pt_row.inv_cy,
                    );
                }

                // Recessed-bezel edge shadow: touches only outer ~12-18 columns on interior rows (~94% of rows).
                if pt_row.bezel_y < 255 {
                    apply_bezel_full_row(dst, bezel_x, pt_row.bezel_y, pt.bezel_shadow_q8);
                } else if pt.bezel_edge_cols > 0 {
                    apply_bezel_edges(dst, bezel_x, strip_x, rw, pt.bezel_edge_cols, pt.bezel_shadow_q8);
                }

                emit(dy, strip_x, dst);
            }
            strip_x += strip_len;
        }
    }

    /// `Sharp`, `Lcd` and `Scanlines`: each source row scaled across once (crisp taps, the LCD's column gains) and kept
    /// in one of two row caches; every picture row is then one vertical blend and/or row gain of the cached rows (NEON
    /// on the Mini), or the cached row itself when there is nothing to do.
    fn rows_filtered(&self, src_bytes: &[u8], pitch: usize, fmt: PixelFormat, filter: Filter, emit: &mut dyn FnMut(usize, usize, &[u32])) {
        let rw = self.rect.w as usize;
        let rh = self.rect.h as usize;
        let mut strip_x = 0;
        while strip_x < rw {
            let strip_len = (rw - strip_x).min(STRIP_W);
            let taps_x = &self.x_taps[strip_x..strip_x + strip_len];
            let gx = (filter == Filter::Lcd).then(|| &self.lcd_x_gain[strip_x..strip_x + strip_len]);
            let mut cache0 = [0u32; STRIP_W];
            let mut cache1 = [0u32; STRIP_W];
            let mut out = [0u32; STRIP_W];
            let mut sy0_cached = usize::MAX;
            let mut sy1_cached = usize::MAX;
            for dy in 0..rh {
                // What this picture row is made of: source rows y0 (and y1 at weight w), then gains.
                let (y0, y1, w, (gr, gg, gb)) = match filter {
                    Filter::Sharp => {
                        let t = self.y_taps[dy];
                        (t.i0 as usize, t.i1 as usize, t.w, (GAIN_ONE, GAIN_ONE, GAIN_ONE))
                    }
                    Filter::Lcd => {
                        let t = self.y_taps[dy];
                        let g = self.lcd_y_gain[dy];
                        (t.i0 as usize, t.i1 as usize, t.w, (g, g, g))
                    }
                    Filter::Scanlines => {
                        let r = self.scan_rows[dy];
                        (r.y0 as usize, r.y1 as usize, r.wy, (r.gr, r.gg, r.gb))
                    }
                };
                let unity = gr == GAIN_ONE && gg == GAIN_ONE && gb == GAIN_ONE;
                let dst = &mut out[..strip_len];
                if w == 0 {
                    let r0 = self.get_or_scale_row_x(src_bytes, pitch, fmt, y0, taps_x, gx, &mut cache0, &mut cache1, &mut sy0_cached, &mut sy1_cached, usize::MAX);
                    if unity {
                        emit(dy, strip_x, &r0[..strip_len]);
                        continue;
                    }
                    scale_row_rgb(dst, &r0[..strip_len], gr, gg, gb);
                } else {
                    let (r0, r1) = self.get_or_scale_pair_x(src_bytes, pitch, fmt, y0, y1, taps_x, gx, &mut cache0, &mut cache1, &mut sy0_cached, &mut sy1_cached);
                    if unity {
                        blend_rows_u8(dst, &r0[..strip_len], &r1[..strip_len], w);
                    } else {
                        blend_and_scale_rows_rgb(dst, &r0[..strip_len], &r1[..strip_len], w, gr, gg, gb);
                    }
                }
                emit(dy, strip_x, dst);
            }
            strip_x += strip_len;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn get_or_scale_row_x<'a>(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        sy: usize,
        taps_x: &[SharpTap],
        x_gain: Option<&[u8]>,
        cache0: &'a mut [u32; STRIP_W],
        cache1: &'a mut [u32; STRIP_W],
        sy0_cached: &mut usize,
        sy1_cached: &mut usize,
        keep_sy: usize,
    ) -> &'a [u32] {
        if *sy0_cached == sy {
            return &cache0[..taps_x.len()];
        }
        if *sy1_cached == sy {
            return &cache1[..taps_x.len()];
        }
        // Evict whichever slot does not hold `keep_sy`.
        if *sy0_cached != keep_sy {
            self.scale_row_x(src_bytes, pitch, fmt, sy, taps_x, x_gain, &mut cache0[..taps_x.len()]);
            *sy0_cached = sy;
            &cache0[..taps_x.len()]
        } else {
            self.scale_row_x(src_bytes, pitch, fmt, sy, taps_x, x_gain, &mut cache1[..taps_x.len()]);
            *sy1_cached = sy;
            &cache1[..taps_x.len()]
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn get_or_scale_pair_x<'a>(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        y0: usize,
        y1: usize,
        taps_x: &[SharpTap],
        x_gain: Option<&[u8]>,
        cache0: &'a mut [u32; STRIP_W],
        cache1: &'a mut [u32; STRIP_W],
        sy0_cached: &mut usize,
        sy1_cached: &mut usize,
    ) -> (&'a [u32], &'a [u32]) {
        let len = taps_x.len();
        if *sy0_cached == y0 && *sy1_cached == y1 {
            return (&cache0[..len], &cache1[..len]);
        }
        if *sy0_cached == y1 && *sy1_cached == y0 {
            return (&cache1[..len], &cache0[..len]);
        }
        if *sy0_cached == y0 {
            self.scale_row_x(src_bytes, pitch, fmt, y1, taps_x, x_gain, &mut cache1[..len]);
            *sy1_cached = y1;
            return (&cache0[..len], &cache1[..len]);
        }
        if *sy1_cached == y0 {
            self.scale_row_x(src_bytes, pitch, fmt, y1, taps_x, x_gain, &mut cache0[..len]);
            *sy0_cached = y1;
            return (&cache1[..len], &cache0[..len]);
        }
        if *sy0_cached == y1 {
            self.scale_row_x(src_bytes, pitch, fmt, y0, taps_x, x_gain, &mut cache1[..len]);
            *sy1_cached = y0;
            return (&cache1[..len], &cache0[..len]);
        }
        if *sy1_cached == y1 {
            self.scale_row_x(src_bytes, pitch, fmt, y0, taps_x, x_gain, &mut cache0[..len]);
            *sy0_cached = y0;
            return (&cache0[..len], &cache1[..len]);
        }
        self.scale_row_x(src_bytes, pitch, fmt, y0, taps_x, x_gain, &mut cache0[..len]);
        *sy0_cached = y0;
        self.scale_row_x(src_bytes, pitch, fmt, y1, taps_x, x_gain, &mut cache1[..len]);
        *sy1_cached = y1;
        (&cache0[..len], &cache1[..len])
    }

    fn scale_row_x(
        &self,
        src_bytes: &[u8],
        pitch: usize,
        fmt: PixelFormat,
        sy: usize,
        taps_x: &[SharpTap],
        x_gain: Option<&[u8]>,
        out: &mut [u32],
    ) {
        let eff_w = self.eff_w as usize;

        // Decode source logical row once on stack when it fits (covers every retro console up to 1024px wide).
        if eff_w <= STRIP_W {
            let mut src_row = [0u32; STRIP_W];
            decode_logical_row(
                src_bytes,
                pitch,
                fmt,
                self.gba_lcd_colours,
                self.src_w as usize,
                self.src_h as usize,
                self.rotation,
                sy,
                &mut src_row[..eff_w],
            );
            match x_gain {
                None => {
                    for (dst, tap) in out.iter_mut().zip(taps_x) {
                        let c0 = src_row[tap.i0 as usize];
                        *dst = if tap.w == 0 {
                            c0
                        } else {
                            blend_px_u8(c0, src_row[tap.i1 as usize], tap.w)
                        };
                    }
                }
                Some(gains) => {
                    for ((dst, tap), &g) in out.iter_mut().zip(taps_x).zip(gains) {
                        let c0 = src_row[tap.i0 as usize];
                        let px = if tap.w == 0 {
                            c0
                        } else {
                            blend_px_u8(c0, src_row[tap.i1 as usize], tap.w)
                        };
                        *dst = if g == GAIN_ONE { px } else { scale_px_uniform(px, g) };
                    }
                }
            }
            return;
        }

        // Wide fallback (> 1024px source width): decode on demand with zero heap allocations.
        match x_gain {
            None => {
                for (dst, tap) in out.iter_mut().zip(taps_x) {
                    let c0 = read_logical_pixel(
                        src_bytes,
                        pitch,
                        fmt,
                        self.gba_lcd_colours,
                        self.src_w as usize,
                        self.src_h as usize,
                        self.rotation,
                        tap.i0 as usize,
                        sy,
                    );
                    *dst = if tap.w == 0 {
                        c0
                    } else {
                        let c1 = read_logical_pixel(
                            src_bytes,
                            pitch,
                            fmt,
                            self.gba_lcd_colours,
                            self.src_w as usize,
                            self.src_h as usize,
                            self.rotation,
                            tap.i1 as usize,
                            sy,
                        );
                        blend_px_u8(c0, c1, tap.w)
                    };
                }
            }
            Some(gains) => {
                for ((dst, tap), &g) in out.iter_mut().zip(taps_x).zip(gains) {
                    let c0 = read_logical_pixel(
                        src_bytes,
                        pitch,
                        fmt,
                        self.gba_lcd_colours,
                        self.src_w as usize,
                        self.src_h as usize,
                        self.rotation,
                        tap.i0 as usize,
                        sy,
                    );
                    let px = if tap.w == 0 {
                        c0
                    } else {
                        let c1 = read_logical_pixel(
                            src_bytes,
                            pitch,
                            fmt,
                            self.gba_lcd_colours,
                            self.src_w as usize,
                            self.src_h as usize,
                            self.rotation,
                            tap.i1 as usize,
                            sy,
                        );
                        blend_px_u8(c0, c1, tap.w)
                    };
                    *dst = if g == GAIN_ONE { px } else { scale_px_uniform(px, g) };
                }
            }
        }
    }
}

/// Fast box-filtered thumbnail downsampler for pause-menu save-state previews.
/// Returns `out_w * out_h` pixels in XRGB8888 (`0xFFRRGGBB`).
pub fn make_thumbnail(
    src: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    src_w: u32,
    src_h: u32,
    out_w: u32,
    out_h: u32,
) -> Vec<u32> {
    make_thumbnail_ex(src, pitch, fmt, src_w, src_h, out_w, out_h, Rotation::Deg0, false)
}

/// Extended thumbnail generator with optional core rotation and Game Boy Advance LCD colour correction.
#[allow(clippy::too_many_arguments)]
pub fn make_thumbnail_ex(
    src: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    src_w: u32,
    src_h: u32,
    out_w: u32,
    out_h: u32,
    rotation: Rotation,
    gba_lcd_colours: bool,
) -> Vec<u32> {
    let ow = out_w as usize;
    let oh = out_h as usize;
    if ow == 0 || oh == 0 {
        return Vec::new();
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let bpp = fmt.bytes_per_pixel();
    if sw == 0 || sh == 0 || pitch < sw * bpp || src.len() < (sh - 1) * pitch + sw * bpp {
        return vec![BLACK; ow * oh];
    }

    let (eff_w, eff_h) = if rotation.swaps_axes() { (sh, sw) } else { (sw, sh) };
    let mut out = vec![BLACK; ow * oh];

    for oy in 0..oh {
        let sy0 = (oy * eff_h) / oh;
        let sy1 = (((oy + 1) * eff_h) / oh).max(sy0 + 1).min(eff_h);
        for ox in 0..ow {
            let sx0 = (ox * eff_w) / ow;
            let sx1 = (((ox + 1) * eff_w) / ow).max(sx0 + 1).min(eff_w);
            let mut sum_r = 0u32;
            let mut sum_g = 0u32;
            let mut sum_b = 0u32;
            let mut count = 0u32;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let (rx, ry) = map_rotated_coords(sx, sy, sw, sh, rotation);
                    let row = &src[ry * pitch..];
                    let px = decode_raw_pixel(row, rx, fmt);
                    sum_r += (px >> 16) & 0xff;
                    sum_g += (px >> 8) & 0xff;
                    sum_b += px & 0xff;
                    count += 1;
                }
            }
            let half = count / 2;
            let r = ((sum_r + half) / count) as u8;
            let g = ((sum_g + half) / count) as u8;
            let b = ((sum_b + half) / count) as u8;
            out[oy * ow + ox] = if gba_lcd_colours {
                apply_gba_colour_rgb8(r, g, b)
            } else {
                BLACK | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
            };
        }
    }
    out
}

/// Computes destination rectangle for `(eff_w, eff_h)` inside `(dst_w, dst_h)` under `scale`.
fn compute_rect(eff_w: u32, eff_h: u32, aspect: f32, dst_w: u32, dst_h: u32, scale: ScaleMode) -> Rect {
    if eff_w == 0 || eff_h == 0 || dst_w == 0 || dst_h == 0 {
        return Rect::default();
    }
    match scale {
        ScaleMode::Full => Rect { x: 0, y: 0, w: dst_w, h: dst_h },
        ScaleMode::Integer => {
            let k = (dst_w / eff_w).min(dst_h / eff_h);
            if k >= 1 {
                let w = eff_w * k;
                let h = eff_h * k;
                Rect { x: (dst_w - w) / 2, y: (dst_h - h) / 2, w, h }
            } else {
                // Source exceeds screen: fall back to square-pixel aspect fit so nothing overflows.
                compute_rect(eff_w, eff_h, 0.0, dst_w, dst_h, ScaleMode::Aspect)
            }
        }
        ScaleMode::Aspect => {
            let dar = if aspect > 0.0 && aspect.is_finite() {
                aspect
            } else {
                eff_w as f32 / eff_h as f32
            };
            let sar = dst_w as f32 / dst_h as f32;
            let (w, h) = if dar >= sar {
                let h = ((dst_w as f32 / dar).round() as u32).clamp(1, dst_h);
                (dst_w, h)
            } else {
                let w = ((dst_h as f32 * dar).round() as u32).clamp(1, dst_w);
                (w, dst_h)
            };
            Rect { x: (dst_w - w) / 2, y: (dst_h - h) / 2, w, h }
        }
    }
}

/// Compact 2.5 KiB L1-cache-resident tables for warm Game Boy Advance LCD colour correction
/// (matches `src/picture_fx.rs::gba_colour` within <= 2 LSB across all 65,536 RGB565 colours while
/// using 100x less memory than a 256 KiB RGB565 LUT).
struct GbaColourLut {
    /// Linearized input curve `round(min((x / 255)^(2.2 + 0.5) * 0.94, 1.0) * 32768)` in `0..=30802`.
    lin: [i16; 256],
    /// Exact inverse-gamma curve for dark linear values `v_q15` in `0..1024`.
    enc_lo: [u8; 1024],
    /// Inverse-gamma curve for mid/bright linear values `(v_q15 + 16) >> 5` in `0..=1024`.
    enc_hi: [u8; 1025],
}

fn gba_colour_lut() -> &'static GbaColourLut {
    static LUT: std::sync::OnceLock<GbaColourLut> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut lin = [0i16; 256];
        for (i, slot) in lin.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            let l = (c.powf(GBA_GAMMA + GBA_DARKEN) * GBA_LUM).min(1.0);
            *slot = (l * 32768.0).round().clamp(0.0, 32767.0) as i16;
        }
        let inv_gamma = 1.0 / GBA_GAMMA;
        let mut enc_lo = [0u8; 1024];
        for (i, slot) in enc_lo.iter_mut().enumerate() {
            let v = i as f32 / 32768.0;
            *slot = (v.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        let mut enc_hi = [0u8; 1025];
        for (i, slot) in enc_hi.iter_mut().enumerate() {
            let v = ((i * 32) as f32 / 32768.0).min(1.0);
            *slot = (v.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        GbaColourLut { lin, enc_lo, enc_hi }
    })
}

#[inline(always)]
fn gba_encode_q15(lut: &GbaColourLut, v: i32) -> u8 {
    if v <= 0 {
        0
    } else if v < 1024 {
        lut.enc_lo[v as usize]
    } else {
        lut.enc_hi[((v + 16) >> 5).min(1024) as usize]
    }
}

/// Applies the 2.5 KiB L1-resident warm GBA LCD colour profile to an 8-bit sRGB triple.
#[inline(always)]
fn apply_gba_colour_lut_rgb8(lut: &GbaColourLut, r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let lr = lut.lin[r as usize] as i32;
    let lg = lut.lin[g as usize] as i32;
    let lb = lut.lin[b as usize] as i32;
    let vr = ((GBA_M00 as i32 * lr + GBA_M10 as i32 * lg + GBA_M20 as i32 * lb + 16384) >> 15).max(0);
    let vg = ((GBA_M01 as i32 * lr + GBA_M11 as i32 * lg + GBA_M21 as i32 * lb + 16384) >> 15).max(0);
    let vb = ((GBA_M02 as i32 * lr + GBA_M12 as i32 * lg + GBA_M22 as i32 * lb + 16384) >> 15).max(0);
    (gba_encode_q15(lut, vr), gba_encode_q15(lut, vg), gba_encode_q15(lut, vb))
}

/// Applies `pocket-ui`'s warm GBA LCD colour profile (`src/picture_fx.rs::gba_colour`) to an 8-bit sRGB triple.
#[inline(always)]
fn apply_gba_colour_rgb8(r: u8, g: u8, b: u8) -> u32 {
    let (or, og, ob) = apply_gba_colour_lut_rgb8(gba_colour_lut(), r, g, b);
    BLACK | ((or as u32) << 16) | ((og as u32) << 8) | (ob as u32)
}

/// In-place GBA LCD colour conversion on planar 8-bit RGB source rows (NEON 4-pixel matrix on ARMv7).
#[inline]
fn apply_gba_planar(r: &mut [u8], g: &mut [u8], b: &mut [u8]) {
    debug_assert_eq!(r.len(), g.len());
    debug_assert_eq!(r.len(), b.len());
    let lut = gba_colour_lut();
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified above; slices have identical length.
        unsafe { apply_gba_planar_arm_neon(lut, r, g, b) };
        return;
    }
    apply_gba_planar_scalar(lut, r, g, b);
}

#[allow(dead_code)]
#[inline]
fn apply_gba_planar_scalar(lut: &GbaColourLut, r: &mut [u8], g: &mut [u8], b: &mut [u8]) {
    for i in 0..r.len() {
        let (or, og, ob) = apply_gba_colour_lut_rgb8(lut, r[i], g[i], b[i]);
        r[i] = or;
        g[i] = og;
        b[i] = ob;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn apply_gba_planar_arm_neon(lut: &GbaColourLut, r: &mut [u8], g: &mut [u8], b: &mut [u8]) {
    use core::arch::asm;
    static GBA_MAT_Q15: [i16; 12] = [
        GBA_M00, GBA_M10, GBA_M20, 0,
        GBA_M01, GBA_M11, GBA_M21, 0,
        GBA_M02, GBA_M12, GBA_M22, 0,
    ];
    let n = r.len();
    let mut base = 0;
    let mut lin_r = [0i16; 64];
    let mut lin_g = [0i16; 64];
    let mut lin_b = [0i16; 64];
    while base + 4 <= n {
        let chunk = ((n - base) & !3).min(64);
        for k in 0..chunk {
            *lin_r.get_unchecked_mut(k) = *lut.lin.get_unchecked(*r.get_unchecked(base + k) as usize);
            *lin_g.get_unchecked_mut(k) = *lut.lin.get_unchecked(*g.get_unchecked(base + k) as usize);
            *lin_b.get_unchecked_mut(k) = *lut.lin.get_unchecked(*b.get_unchecked(base + k) as usize);
        }
        let pr = lin_r.as_mut_ptr();
        let pg = lin_g.as_mut_ptr();
        let pb = lin_b.as_mut_ptr();
        let mat = GBA_MAT_Q15.as_ptr();
        let cnt = chunk >> 2;
        asm!(
            "vld1.16 {{d3, d4, d5}}, [{mat}]",
            "vmov.i16 d6, #0",
            "2:",
            "vld1.16 {{d0}}, [{pr}]",
            "vld1.16 {{d1}}, [{pg}]",
            "vld1.16 {{d2}}, [{pb}]",
            "vmull.s16 q8,  d0, d3[0]",
            "vmull.s16 q9,  d0, d4[0]",
            "vmull.s16 q10, d0, d5[0]",
            "vmlal.s16 q8,  d1, d3[1]",
            "vmlal.s16 q9,  d1, d4[1]",
            "vmlal.s16 q10, d1, d5[1]",
            "vmlal.s16 q8,  d2, d3[2]",
            "vmlal.s16 q9,  d2, d4[2]",
            "vmlal.s16 q10, d2, d5[2]",
            "vrshrn.i32 d0, q8,  #15",
            "vrshrn.i32 d1, q9,  #15",
            "vrshrn.i32 d2, q10, #15",
            "vmax.s16 d0, d0, d6",
            "vmax.s16 d1, d1, d6",
            "vmax.s16 d2, d2, d6",
            "vst1.16 {{d0}}, [{pr}]!",
            "vst1.16 {{d1}}, [{pg}]!",
            "vst1.16 {{d2}}, [{pb}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            pr = inout(reg) pr => _,
            pg = inout(reg) pg => _,
            pb = inout(reg) pb => _,
            mat = in(reg) mat,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q1") _, out("q2") _, out("q3") _,
            out("q8") _, out("q9") _, out("q10") _,
            options(nostack),
        );
        for k in 0..chunk {
            let vr = *lin_r.get_unchecked(k) as usize;
            let vg = *lin_g.get_unchecked(k) as usize;
            let vb = *lin_b.get_unchecked(k) as usize;
            *r.get_unchecked_mut(base + k) = if vr < 1024 {
                *lut.enc_lo.get_unchecked(vr)
            } else {
                *lut.enc_hi.get_unchecked((vr + 16) >> 5)
            };
            *g.get_unchecked_mut(base + k) = if vg < 1024 {
                *lut.enc_lo.get_unchecked(vg)
            } else {
                *lut.enc_hi.get_unchecked((vg + 16) >> 5)
            };
            *b.get_unchecked_mut(base + k) = if vb < 1024 {
                *lut.enc_lo.get_unchecked(vb)
            } else {
                *lut.enc_hi.get_unchecked((vb + 16) >> 5)
            };
        }
        base += chunk;
    }
    while base < n {
        let (or, og, ob) = apply_gba_colour_lut_rgb8(lut, *r.get_unchecked(base), *g.get_unchecked(base), *b.get_unchecked(base));
        *r.get_unchecked_mut(base) = or;
        *g.get_unchecked_mut(base) = og;
        *b.get_unchecked_mut(base) = ob;
        base += 1;
    }
}

/// In-place GBA LCD colour conversion blended with the raw source colours (`mix_q8` in `1..=255`,
/// where `256 == 1.0`). Used only on stage-1 source pixels for `PtStrength::Subtle` (`colour_mix = 0.35`).
#[inline]
fn apply_gba_planar_mixed(r: &mut [u8], g: &mut [u8], b: &mut [u8], mix_q8: u16) {
    debug_assert_eq!(r.len(), g.len());
    debug_assert_eq!(r.len(), b.len());
    debug_assert!((1..=255).contains(&mix_q8));
    let lut = gba_colour_lut();
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified above; slices have identical length.
        unsafe { apply_gba_planar_mixed_arm_neon(lut, r, g, b, mix_q8) };
        return;
    }
    apply_gba_planar_mixed_scalar(lut, r, g, b, mix_q8);
}

#[allow(dead_code)]
#[inline]
fn apply_gba_planar_mixed_scalar(lut: &GbaColourLut, r: &mut [u8], g: &mut [u8], b: &mut [u8], mix_q8: u16) {
    let inv = 256u16 - mix_q8;
    for i in 0..r.len() {
        let (rr, rg, rb) = (r[i], g[i], b[i]);
        let (or, og, ob) = apply_gba_colour_lut_rgb8(lut, rr, rg, rb);
        r[i] = ((rr as u16 * inv + or as u16 * mix_q8 + 128) >> 8) as u8;
        g[i] = ((rg as u16 * inv + og as u16 * mix_q8 + 128) >> 8) as u8;
        b[i] = ((rb as u16 * inv + ob as u16 * mix_q8 + 128) >> 8) as u8;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn apply_gba_planar_mixed_arm_neon(lut: &GbaColourLut, r: &mut [u8], g: &mut [u8], b: &mut [u8], mix_q8: u16) {
    use core::arch::asm;
    static GBA_MAT_Q15: [i16; 12] = [
        GBA_M00, GBA_M10, GBA_M20, 0,
        GBA_M01, GBA_M11, GBA_M21, 0,
        GBA_M02, GBA_M12, GBA_M22, 0,
    ];
    let inv = 256u16 - mix_q8;
    let n = r.len();
    let mut base = 0;
    let mut lin_r = [0i16; 64];
    let mut lin_g = [0i16; 64];
    let mut lin_b = [0i16; 64];
    while base + 4 <= n {
        let chunk = ((n - base) & !3).min(64);
        for k in 0..chunk {
            *lin_r.get_unchecked_mut(k) = *lut.lin.get_unchecked(*r.get_unchecked(base + k) as usize);
            *lin_g.get_unchecked_mut(k) = *lut.lin.get_unchecked(*g.get_unchecked(base + k) as usize);
            *lin_b.get_unchecked_mut(k) = *lut.lin.get_unchecked(*b.get_unchecked(base + k) as usize);
        }
        let pr = lin_r.as_mut_ptr();
        let pg = lin_g.as_mut_ptr();
        let pb = lin_b.as_mut_ptr();
        let mat = GBA_MAT_Q15.as_ptr();
        let cnt = chunk >> 2;
        asm!(
            "vld1.16 {{d3, d4, d5}}, [{mat}]",
            "vmov.i16 d6, #0",
            "2:",
            "vld1.16 {{d0}}, [{pr}]",
            "vld1.16 {{d1}}, [{pg}]",
            "vld1.16 {{d2}}, [{pb}]",
            "vmull.s16 q8,  d0, d3[0]",
            "vmull.s16 q9,  d0, d4[0]",
            "vmull.s16 q10, d0, d5[0]",
            "vmlal.s16 q8,  d1, d3[1]",
            "vmlal.s16 q9,  d1, d4[1]",
            "vmlal.s16 q10, d1, d5[1]",
            "vmlal.s16 q8,  d2, d3[2]",
            "vmlal.s16 q9,  d2, d4[2]",
            "vmlal.s16 q10, d2, d5[2]",
            "vrshrn.i32 d0, q8,  #15",
            "vrshrn.i32 d1, q9,  #15",
            "vrshrn.i32 d2, q10, #15",
            "vmax.s16 d0, d0, d6",
            "vmax.s16 d1, d1, d6",
            "vmax.s16 d2, d2, d6",
            "vst1.16 {{d0}}, [{pr}]!",
            "vst1.16 {{d1}}, [{pg}]!",
            "vst1.16 {{d2}}, [{pb}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            pr = inout(reg) pr => _,
            pg = inout(reg) pg => _,
            pb = inout(reg) pb => _,
            mat = in(reg) mat,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q1") _, out("q2") _, out("q3") _,
            out("q8") _, out("q9") _, out("q10") _,
            options(nostack),
        );
        for k in 0..chunk {
            let vr = *lin_r.get_unchecked(k) as usize;
            let vg = *lin_g.get_unchecked(k) as usize;
            let vb = *lin_b.get_unchecked(k) as usize;
            let or = if vr < 1024 { *lut.enc_lo.get_unchecked(vr) } else { *lut.enc_hi.get_unchecked((vr + 16) >> 5) };
            let og = if vg < 1024 { *lut.enc_lo.get_unchecked(vg) } else { *lut.enc_hi.get_unchecked((vg + 16) >> 5) };
            let ob = if vb < 1024 { *lut.enc_lo.get_unchecked(vb) } else { *lut.enc_hi.get_unchecked((vb + 16) >> 5) };
            let rr = *r.get_unchecked(base + k) as u16;
            let rg = *g.get_unchecked(base + k) as u16;
            let rb = *b.get_unchecked(base + k) as u16;
            *r.get_unchecked_mut(base + k) = ((rr * inv + or as u16 * mix_q8 + 128) >> 8) as u8;
            *g.get_unchecked_mut(base + k) = ((rg * inv + og as u16 * mix_q8 + 128) >> 8) as u8;
            *b.get_unchecked_mut(base + k) = ((rb * inv + ob as u16 * mix_q8 + 128) >> 8) as u8;
        }
        base += chunk;
    }
    while base < n {
        let rr = *r.get_unchecked(base);
        let rg = *g.get_unchecked(base);
        let rb = *b.get_unchecked(base);
        let (or, og, ob) = apply_gba_colour_lut_rgb8(lut, rr, rg, rb);
        *r.get_unchecked_mut(base) = ((rr as u16 * inv + or as u16 * mix_q8 + 128) >> 8) as u8;
        *g.get_unchecked_mut(base) = ((rg as u16 * inv + og as u16 * mix_q8 + 128) >> 8) as u8;
        *b.get_unchecked_mut(base) = ((rb as u16 * inv + ob as u16 * mix_q8 + 128) >> 8) as u8;
        base += 1;
    }
}

/// Returns `k` (`2`, `3`, or `4`) if `dst_len == src_len * k`, else `0`.
#[inline]
const fn exact_int_scale(src_len: u32, dst_len: u32) -> u8 {
    if src_len == 0 {
        return 0;
    }
    if dst_len == src_len * 2 {
        2
    } else if dst_len == src_len * 3 {
        3
    } else if dst_len == src_len * 4 {
        4
    } else {
        0
    }
}

fn build_nearest_map(src_len: u32, dst_len: u32) -> Vec<u16> {
    let sl = src_len as usize;
    let dl = dst_len as usize;
    (0..dl).map(|d| ((d * sl) / dl).min(sl - 1) as u16).collect()
}

/// Center-aligned nearest map matching GPU `GL_NEAREST` sampling at `(d + 0.5) / scale`.
fn build_center_nearest_map(src_len: u32, dst_len: u32) -> Vec<u16> {
    let sl = src_len as usize;
    let dl = dst_len as usize;
    let scale = dst_len as f32 / src_len as f32;
    (0..dl)
        .map(|d| (((d as f32 + 0.5) / scale).floor() as isize).clamp(0, (sl - 1) as isize) as u16)
        .collect()
}

fn build_clean_runs(map: &[u16]) -> Vec<CleanRun> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < map.len() {
        let sx = map[i];
        let mut count = 1u16;
        while i + (count as usize) < map.len() && map[i + (count as usize)] == sx && count < u16::MAX {
            count += 1;
        }
        runs.push(CleanRun { sx, count });
        i += count as usize;
    }
    runs
}

/// Subpixel-balanced crisp weight (`src/picture_fx.rs::crisp_weight`): flat inside each texel,
/// 1-output-pixel linear ramp across fractional boundaries, exact 0/1 at integer scales.
fn crisp_weight(t: f32, scale: f32) -> f32 {
    ((t - 0.5) * scale.max(1.0) + 0.5).clamp(0.0, 1.0)
}

fn build_sharp_taps(src_len: u32, dst_len: u32) -> Vec<SharpTap> {
    let sl = src_len as isize;
    let dl = dst_len as usize;
    let scale = dst_len as f32 / src_len as f32;
    let mut taps = Vec::with_capacity(dl);
    for d in 0..dl {
        let p = (d as f32 + 0.5) / scale - 0.5;
        let i0 = p.floor() as isize;
        let t = p - i0 as f32;
        let w = (crisp_weight(t, scale) * 256.0).round() as u16;
        let c0 = i0.clamp(0, sl - 1) as u16;
        let c1 = (i0 + 1).clamp(0, sl - 1) as u16;
        if w == 0 || c0 == c1 {
            taps.push(SharpTap { i0: c0, i1: c0, w: 0 });
        } else if w >= 256 {
            taps.push(SharpTap { i0: c1, i1: c1, w: 0 });
        } else {
            taps.push(SharpTap { i0: c0, i1: c1, w });
        }
    }
    taps
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Analytical gap coverage over one output pixel (`src/picture_fx.rs::lcd_gap_cover`).
fn gap_cover(p: f32, scale: f32, gap: f32) -> f32 {
    let hp = 0.5 / scale;
    let (a, b) = (p - hp, p + hp);
    let k = a.floor();
    let ov = |lo: f32, hi: f32| (b.min(hi) - a.max(lo)).max(0.0);
    ((ov(k, k + gap) + ov(k + 1.0, k + 1.0 + gap)) * scale).min(1.0)
}

/// Analytical LCD gap coverage over one output pixel (`src/picture_fx.rs::lcd_cover`).
fn lcd_cover(p: f32, scale: f32) -> f32 {
    gap_cover(p, scale, LCD_GAP)
}

/// 2D PCG integer hash behind the matte-paper grain (`src/picture_fx.rs::simpletex_hash`).
fn pt_grain_hash(x: u32, y: u32) -> f32 {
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

/// Seamless 64x64 matte-paper / LCD diffuser micro-texture (4 KiB, exact zero-mean around `PT_GRAIN_MID`).
fn pt_grain_base_tile() -> &'static [u8; PT_GRAIN_SIZE * PT_GRAIN_SIZE] {
    static TILE: std::sync::OnceLock<[u8; PT_GRAIN_SIZE * PT_GRAIN_SIZE]> = std::sync::OnceLock::new();
    TILE.get_or_init(|| {
        let n = PT_GRAIN_SIZE as u32;
        let cells = n / 2;
        let len = PT_GRAIN_SIZE * PT_GRAIN_SIZE;
        let mut raw = vec![0.0f32; len];
        for y in 0..n {
            for x in 0..n {
                let (hx, hy) = ((x as f32 + 0.5) * 0.5, (y as f32 + 0.5) * 0.5);
                let (flx, fly) = (hx.floor(), hy.floor());
                let (fx, fy) = (hx - flx, hy - fly);
                let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
                let (cx, cy) = (flx as u32 % cells, fly as u32 % cells);
                let (cx1, cy1) = ((cx + 1) % cells, (cy + 1) % cells);
                let n00 = pt_grain_hash(cx, cy);
                let n10 = pt_grain_hash(cx1, cy);
                let n01 = pt_grain_hash(cx, cy1);
                let n11 = pt_grain_hash(cx1, cy1);
                let top = n00 + (n10 - n00) * ux;
                let bot = n01 + (n11 - n01) * ux;
                let coarse = top + (bot - top) * uy - 0.5;
                let fine = pt_grain_hash(x % n, y % n) - 0.5;
                raw[(y * n + x) as usize] = PT_GRAIN_COARSE * coarse + (1.0 - PT_GRAIN_COARSE) * fine;
            }
        }
        let mean = raw.iter().map(|&g| g as f64).sum::<f64>() / len as f64;
        let mid = PT_GRAIN_MID as f32;
        let exact: Vec<f32> = raw.iter().map(|&g| (mid + (g - mean as f32) * 255.0).clamp(0.0, 255.0)).collect();
        let mut tile = [PT_GRAIN_MID; PT_GRAIN_SIZE * PT_GRAIN_SIZE];
        for (i, &e) in exact.iter().enumerate() {
            tile[i] = e.round() as u8;
        }
        let mut excess = tile.iter().map(|&b| b as i64).sum::<i64>() - PT_GRAIN_MID as i64 * len as i64;
        let mut order: Vec<usize> = (0..len).collect();
        let err = |i: usize| tile[i] as f32 - exact[i];
        order.sort_by(|a, b| {
            if excess > 0 { err(*b).total_cmp(&err(*a)) } else { err(*a).total_cmp(&err(*b)) }.then(a.cmp(b))
        });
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
    })
}

/// Builds the L1-cache-resident [`PtPlan`] for [`CoreLook::PixelTransparency`].
fn build_pt_plan(eff_w: u32, eff_h: u32, rect_w: u32, rect_h: u32, profile: PtProfile, strength: PtStrength) -> PtPlan {
    let sx = rect_w as f32 / eff_w as f32;
    let sy = rect_h as f32 / eff_h as f32;
    let fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, sx.min(sy));
    let tint_f = profile.backing_tint();
    let tint_rgb = [
        (tint_f[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (tint_f[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (tint_f[2] * 255.0).round().clamp(0.0, 255.0) as u8,
    ];
    let white_th = profile.white_threshold();
    let bezel_scale = profile.bezel_scale();

    let shift_x = (PT_SHADOW_DX * sx).round().clamp(1.0, PT_LUMA_PAD as f32) as usize;
    let shadow_op = (fade * strength.shadow_opacity() * 256.0).round().clamp(0.0, 255.0) as u8;
    let grid_op = fade * strength.grid_opacity();
    let base_alpha = strength.base_alpha();
    let white_alpha_q8 = (strength.white_alpha() * 256.0).round().clamp(0.0, 255.0) as u8;
    let sat_backing_q8 = (strength.sat_backing() * 256.0).round().clamp(0.0, 255.0) as u8;
    let colour_mix_q8 = (strength.colour_mix() * 256.0).round().clamp(0.0, 256.0) as u16;
    let bezel_shadow_q8 = (strength.bezel_shadow() * 256.0).round().clamp(0.0, 256.0) as u32;

    let x_map = build_center_nearest_map(eff_w, rect_w);
    let x_runs = build_clean_runs(&x_map);
    let int_x = exact_int_scale(eff_w, rect_w);
    let runs_le4 = x_runs.iter().all(|r| r.count <= 4);

    let gap_mix_x: Vec<u8> = (0..rect_w)
        .map(|dx| {
            let p = (dx as f32 + 0.5) / sx;
            let cx = gap_cover(p, sx, PT_GAP);
            (cx * grid_op * 256.0).round().clamp(0.0, 255.0) as u8
        })
        .collect();

    let bezel_x: Vec<u8> = (0..rect_w)
        .map(|dx| {
            let uv_x = (dx as f32 + 0.5) / rect_w as f32;
            let edge_x = ((1.0 - (uv_x * 2.0 - 1.0).abs()) * bezel_scale).clamp(0.0, 1.0);
            (edge_x * 255.0).round() as u8
        })
        .collect();
    let bezel_edge_cols = bezel_x.iter().take_while(|&&b| b < 255).count().min(rect_w as usize / 2);

    let max_sy = (eff_h - 1) as isize;
    let rows: Vec<PtRow> = (0..rect_h)
        .map(|dy| {
            let p = (dy as f32 + 0.5) / sy;
            let src_y = (p.floor() as isize).clamp(0, max_sy) as u16;
            let sh_y = ((p - PT_SHADOW_DY).floor() as isize).clamp(0, max_sy) as u16;
            let cy = gap_cover(p, sy, PT_GAP);
            let cy_q8 = (cy * 255.0).round().clamp(0.0, 255.0) as u8;
            let gap_mix_y = (cy * grid_op * 256.0).round().clamp(0.0, 255.0) as u8;
            let inv_cy = 255u8.saturating_sub(cy_q8);
            let uv_y = (dy as f32 + 0.5) / rect_h as f32;
            let edge_y = ((1.0 - (uv_y * 2.0 - 1.0).abs()) * bezel_scale).clamp(0.0, 1.0);
            let bezel_y = (edge_y * 255.0).round() as u8;
            PtRow { sy: src_y, sh_y, gap_mix_y, inv_cy, bezel_y }
        })
        .collect();

    let base_grain = pt_grain_base_tile();
    let mut grain_q7 = [GAIN_ONE; PT_GRAIN_SIZE * PT_GRAIN_SIZE];
    let grain_amp = fade * strength.grain();
    for (slot, &b) in grain_q7.iter_mut().zip(base_grain.iter()) {
        let g = (b as f32 - PT_GRAIN_MID as f32) / 255.0;
        let m = 1.0 + grain_amp * g;
        *slot = (m * GAIN_ONE as f32).round().clamp(1.0, 255.0) as u8;
    }

    let mut sat_w = [0u8; 256];
    let mut alpha_luma = [0u8; 256];
    let mut white_luma = [0u8; 256];
    let mut inv_sat = [0u8; 256];
    let mut shadow_rev = [0u8; 256];
    let mut grid_dk = [0u8; 256];
    let mut grid_bg = [0u8; 256];

    for i in 0..256 {
        let x = i as f32 / 255.0;
        sat_w[i] = ((x * PT_SAT_KEEP).clamp(0.0, 0.80) * 256.0).round().clamp(0.0, 255.0) as u8;
        let bt = smoothstep(0.10, 1.0, x);
        alpha_luma[i] = (base_alpha * bt * bt * 256.0).round().clamp(0.0, 255.0) as u8;
        white_luma[i] = (smoothstep(white_th - 0.12, white_th, x) * 255.0).round().clamp(0.0, 255.0) as u8;
        inv_sat[i] = ((1.0 - smoothstep(0.08, 0.28, x)) * 255.0).round().clamp(0.0, 255.0) as u8;
        shadow_rev[i] = (bt * PT_SHADOW_REVEAL * 256.0).round().clamp(0.0, 255.0) as u8;
        let gb = smoothstep(0.28, 0.62, x);
        let dk_f = (1.0 - PT_GRID_DARK_SHADE) + PT_GRID_DARK_SHADE * gb;
        grid_dk[i] = (dk_f * 255.0).round().clamp(0.0, 255.0) as u8;
        grid_bg[i] = (PT_GRID_SHADE * gb * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    PtPlan {
        tint_rgb,
        shift_x,
        shadow_op,
        white_alpha_q8,
        sat_backing_q8,
        colour_mix_q8,
        bezel_shadow_q8,
        int_x,
        runs_le4,
        x_runs,
        rows,
        gap_mix_x,
        bezel_x,
        bezel_edge_cols,
        grain_q7,
        sat_w,
        alpha_luma,
        white_luma,
        inv_sat,
        shadow_rev,
        grid_dk,
        grid_bg,
    }
}

/// Precomputes separable moire-free X and Y gains (`128 == 1.0`) for `CoreLook::Lcd`.
fn build_lcd_gains(eff_w: u32, eff_h: u32, rect_w: u32, rect_h: u32) -> (Vec<u8>, Vec<u8>) {
    let sx = rect_w as f32 / eff_w as f32;
    let sy = rect_h as f32 / eff_h as f32;
    let fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, sx.min(sy));
    let cell_boost = (1.0 + fade * (LCD_GAIN - 1.0)).sqrt();
    let alpha = fade * LCD_DARK * LCD_GAIN / (1.0 + fade * (LCD_GAIN - 1.0));

    let gx = (0..rect_w)
        .map(|dx| {
            let p = (dx as f32 + 0.5) / sx;
            let cx = lcd_cover(p, sx);
            let lin = (1.0 - alpha * cx).max(0.0);
            let g = cell_boost * lin.sqrt();
            (g * GAIN_ONE as f32).round().clamp(0.0, 255.0) as u8
        })
        .collect();

    let gy = (0..rect_h)
        .map(|dy| {
            let p = (dy as f32 + 0.5) / sy;
            let cy = lcd_cover(p, sy);
            let lin = (1.0 - alpha * cy).max(0.0);
            let g = lin.sqrt();
            (g * GAIN_ONE as f32).round().clamp(0.0, 255.0) as u8
        })
        .collect();

    (gx, gy)
}

/// Precomputes moire-free scanline row blending and warm brightness-compensated RGB gains (`128 == 1.0`).
fn build_scanline_rows(eff_h: u32, rect_h: u32) -> Vec<ScanRow> {
    let py = rect_h as f32 / eff_h as f32;
    let fade = smoothstep(SCAN_FADE_LO, SCAN_FADE_HI, py);
    let y_taps = build_sharp_taps(eff_h, rect_h);
    let mut rows = Vec::with_capacity(rect_h as usize);

    for (dy, tap) in y_taps.into_iter().enumerate() {
        let p = (dy as f32 + 0.5) / py;
        // Band-limited fundamental sine wave: peak at p = k + 0.25, trough at p = k + 0.75.
        // Strictly below Nyquist for all py >= 2.0 -> zero low-frequency moire ripple at fractional scales.
        let wave = (std::f32::consts::TAU * p).sin();
        let target_gain = SCAN_BASE + SCAN_AMP * wave;
        let lum_gain = 1.0 + fade * (target_gain - 1.0);
        let warm_r = 1.0 + fade * (SCAN_WARM_R - 1.0);
        let warm_g = 1.0 + fade * (SCAN_WARM_G - 1.0);
        let warm_b = 1.0 + fade * (SCAN_WARM_B - 1.0);

        let gr = (lum_gain * warm_r * GAIN_ONE as f32).round().clamp(0.0, 255.0) as u8;
        let gg = (lum_gain * warm_g * GAIN_ONE as f32).round().clamp(0.0, 255.0) as u8;
        let gb = (lum_gain * warm_b * GAIN_ONE as f32).round().clamp(0.0, 255.0) as u8;

        rows.push(ScanRow { y0: tap.i0, y1: tap.i1, wy: tap.w, gr, gg, gb });
    }
    rows
}

/// Reads one source pixel at `(x)` in `row` as `(r, g, b)` without GBA colour correction.
#[inline(always)]
fn decode_raw_rgb8(row: &[u8], x: usize, fmt: PixelFormat) -> (u8, u8, u8) {
    match fmt {
        PixelFormat::Rgb565 => {
            let off = x * 2;
            let p = u16::from_le_bytes([row[off], row[off + 1]]);
            let r5 = ((p >> 11) & 0x1f) as u8;
            let g6 = ((p >> 5) & 0x3f) as u8;
            let b5 = (p & 0x1f) as u8;
            ((r5 << 3) | (r5 >> 2), (g6 << 2) | (g6 >> 4), (b5 << 3) | (b5 >> 2))
        }
        PixelFormat::Rgb1555 => {
            let off = x * 2;
            let p = u16::from_le_bytes([row[off], row[off + 1]]);
            let r5 = ((p >> 10) & 0x1f) as u8;
            let g5 = ((p >> 5) & 0x1f) as u8;
            let b5 = (p & 0x1f) as u8;
            ((r5 << 3) | (r5 >> 2), (g5 << 3) | (g5 >> 2), (b5 << 3) | (b5 >> 2))
        }
        PixelFormat::Xrgb8888 => {
            let off = x * 4;
            (row[off + 2], row[off + 1], row[off])
        }
    }
}

/// Reads one source pixel at `(x)` in `row` and converts directly to XRGB8888 without GBA colour correction.
#[inline(always)]
fn decode_raw_pixel(row: &[u8], x: usize, fmt: PixelFormat) -> u32 {
    let (r, g, b) = decode_raw_rgb8(row, x, fmt);
    BLACK | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// Reads one source pixel with zero-LUT bitwise unpack and optional 2.5 KiB L1 GBA LCD colour correction.
#[inline(always)]
fn decode_pixel(row: &[u8], x: usize, fmt: PixelFormat, gba_lcd: bool) -> u32 {
    let (r, g, b) = decode_raw_rgb8(row, x, fmt);
    if gba_lcd {
        apply_gba_colour_rgb8(r, g, b)
    } else {
        BLACK | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }
}

/// Maps rotated logical coordinates `(lx, ly)` back to raw source `(rx, ry)` (CCW quarter turns).
#[inline(always)]
const fn map_rotated_coords(lx: usize, ly: usize, src_w: usize, src_h: usize, rotation: Rotation) -> (usize, usize) {
    match rotation {
        Rotation::Deg0 => (lx, ly),
        Rotation::Deg90 => (src_w - 1 - ly, lx),
        Rotation::Deg180 => (src_w - 1 - lx, src_h - 1 - ly),
        Rotation::Deg270 => (ly, src_h - 1 - lx),
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn read_logical_pixel(
    src_bytes: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    gba_lcd: bool,
    src_w: usize,
    src_h: usize,
    rotation: Rotation,
    lx: usize,
    ly: usize,
) -> u32 {
    let (rx, ry) = map_rotated_coords(lx, ly, src_w, src_h, rotation);
    decode_pixel(&src_bytes[ry * pitch..], rx, fmt, gba_lcd)
}

/// Zero-LUT RGB565 -> XRGB8888 row unpack (ARMv7 NEON 8-pixel fastpath, bit-identical scalar fallback).
#[inline]
fn decode_rgb565_row_xrgb8888(row: &[u8], out: &mut [u32]) {
    debug_assert!(row.len() >= out.len() * 2);
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified above; `row` has at least `out.len() * 2` bytes.
        unsafe { decode_rgb565_row_xrgb8888_arm_neon(row, out) };
        return;
    }
    decode_rgb565_row_xrgb8888_scalar(row, out);
}

#[allow(dead_code)]
#[inline]
fn decode_rgb565_row_xrgb8888_scalar(row: &[u8], out: &mut [u32]) {
    for (x, dst) in out.iter_mut().enumerate() {
        *dst = decode_raw_pixel(row, x, PixelFormat::Rgb565);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn decode_rgb565_row_xrgb8888_arm_neon(row: &[u8], out: &mut [u32]) {
    use core::arch::asm;
    let n = out.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let sptr = row.as_ptr();
        let dptr = out.as_mut_ptr();
        let cnt = chunks;
        asm!(
            "vmov.i8 d28, #0xf8",
            "vmov.i8 d29, #0xfc",
            "vmov.i8 d31, #0xff",
            "2:",
            "vld1.16 {{q0}}, [{sptr}]!",
            "vshrn.i16 d18, q0, #8",
            "vshrn.i16 d17, q0, #3",
            "vmovn.i16 d16, q0",
            "vand d18, d18, d28",
            "vand d17, d17, d29",
            "vshl.u8 d16, d16, #3",
            "vshr.u8 d2, d18, #5",
            "vshr.u8 d3, d17, #6",
            "vshr.u8 d4, d16, #5",
            "vorr d18, d18, d2",
            "vorr d17, d17, d3",
            "vorr d16, d16, d4",
            "vmov d19, d31",
            "vst4.8 {{d16, d17, d18, d19}}, [{dptr}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            sptr = inout(reg) sptr => _,
            dptr = inout(reg) dptr => _,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q1") _, out("q2") _,
            out("q8") _, out("q9") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        *out.get_unchecked_mut(i) = decode_raw_pixel(row, i, PixelFormat::Rgb565);
        i += 1;
    }
}

/// Packs planar 8-bit `(r, g, b)` slices into XRGB8888 (`0xFFRRGGBB`) using ARMv7 NEON `vst4.8`.
#[inline]
fn pack_planar_to_xrgb8888(r: &[u8], g: &[u8], b: &[u8], out: &mut [u32]) {
    debug_assert_eq!(r.len(), out.len());
    debug_assert_eq!(g.len(), out.len());
    debug_assert_eq!(b.len(), out.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        use core::arch::asm;
        let n = out.len();
        let chunks = n >> 3;
        let done = chunks << 3;
        if chunks > 0 {
            let pr = r.as_ptr();
            let pg = g.as_ptr();
            let pb = b.as_ptr();
            let dst = out.as_mut_ptr();
            let cnt = chunks;
            // SAFETY: runtime HWCAP_NEON verified; `chunks * 8 <= n`.
            unsafe {
                asm!(
                    "vmov.i8 d19, #0xff",
                    "2:",
                    "vld1.8 {{d16}}, [{pb}]!",
                    "vld1.8 {{d17}}, [{pg}]!",
                    "vld1.8 {{d18}}, [{pr}]!",
                    "vst4.8 {{d16, d17, d18, d19}}, [{dst}]!",
                    "subs {cnt}, {cnt}, #1",
                    "bne 2b",
                    pr = inout(reg) pr => _,
                    pg = inout(reg) pg => _,
                    pb = inout(reg) pb => _,
                    dst = inout(reg) dst => _,
                    cnt = inout(reg) cnt => _,
                    out("q8") _, out("q9") _,
                    options(nostack),
                );
            }
        }
        let mut i = done;
        while i < n {
            out[i] = BLACK | ((r[i] as u32) << 16) | ((g[i] as u32) << 8) | (b[i] as u32);
            i += 1;
        }
        return;
    }
    for i in 0..out.len() {
        out[i] = BLACK | ((r[i] as u32) << 16) | ((g[i] as u32) << 8) | (b[i] as u32);
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_logical_row(
    src_bytes: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    gba_lcd: bool,
    src_w: usize,
    src_h: usize,
    rotation: Rotation,
    ly: usize,
    out: &mut [u32],
) {
    match rotation {
        Rotation::Deg0 => {
            let row = &src_bytes[ly * pitch..];
            if !gba_lcd {
                match fmt {
                    PixelFormat::Rgb565 => decode_rgb565_row_xrgb8888(row, out),
                    PixelFormat::Rgb1555 => {
                        for (x, dst) in out.iter_mut().enumerate() {
                            *dst = decode_raw_pixel(row, x, PixelFormat::Rgb1555);
                        }
                    }
                    PixelFormat::Xrgb8888 => {
                        for (x, dst) in out.iter_mut().enumerate() {
                            let off = x * 4;
                            *dst = u32::from_le_bytes([row[off], row[off + 1], row[off + 2], 0xff]);
                        }
                    }
                }
            } else if out.len() <= STRIP_W {
                let n = out.len();
                let mut pr = [0u8; STRIP_W];
                let mut pg = [0u8; STRIP_W];
                let mut pb = [0u8; STRIP_W];
                let mut dummy_luma = [0u8; STRIP_W];
                let mut dummy_sat = [0u8; STRIP_W];
                if fmt == PixelFormat::Rgb565 {
                    decode_rgb565_planar_luma_sat(row, &mut pr[..n], &mut pg[..n], &mut pb[..n], &mut dummy_luma[..n], &mut dummy_sat[..n]);
                } else {
                    for x in 0..n {
                        let (r, g, b) = decode_raw_rgb8(row, x, fmt);
                        pr[x] = r;
                        pg[x] = g;
                        pb[x] = b;
                    }
                }
                apply_gba_planar(&mut pr[..n], &mut pg[..n], &mut pb[..n]);
                pack_planar_to_xrgb8888(&pr[..n], &pg[..n], &pb[..n], out);
            } else {
                for (x, dst) in out.iter_mut().enumerate() {
                    *dst = decode_pixel(row, x, fmt, true);
                }
            }
        }
        Rotation::Deg180 => {
            let row = &src_bytes[(src_h - 1 - ly) * pitch..];
            for (lx, dst) in out.iter_mut().enumerate() {
                let rx = src_w - 1 - lx;
                *dst = decode_pixel(row, rx, fmt, gba_lcd);
            }
        }
        Rotation::Deg90 => {
            let rx = src_w - 1 - ly;
            for (lx, dst) in out.iter_mut().enumerate() {
                let ry = lx;
                *dst = decode_pixel(&src_bytes[ry * pitch..], rx, fmt, gba_lcd);
            }
        }
        Rotation::Deg270 => {
            let rx = ly;
            for (lx, dst) in out.iter_mut().enumerate() {
                let ry = src_h - 1 - lx;
                *dst = decode_pixel(&src_bytes[ry * pitch..], rx, fmt, gba_lcd);
            }
        }
    }
}

/// Expands `src` horizontally by exact integer `k` (`2`, `3`, or `4`) using ARMv7 NEON `vst2.32`/`vst3.32`/`vst4.32`.
#[inline]
fn expand_u32_int(src: &[u32], dst: &mut [u32], k: u8) {
    debug_assert!(dst.len() >= src.len() * k as usize);
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; `dst.len() >= src.len() * k`.
        unsafe { expand_u32_int_arm_neon(src, dst, k) };
        return;
    }
    expand_u32_int_scalar(src, dst, k);
}

#[allow(dead_code)]
#[inline]
fn expand_u32_int_scalar(src: &[u32], dst: &mut [u32], k: u8) {
    let ku = k as usize;
    for (i, &px) in src.iter().enumerate() {
        dst[i * ku..(i + 1) * ku].fill(px);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn expand_u32_int_arm_neon(src: &[u32], dst: &mut [u32], k: u8) {
    use core::arch::asm;
    let n = src.len();
    let chunks = n >> 1; // 2 u32s per iteration -> 4/6/8 u32s out
    let done = chunks << 1;
    if chunks > 0 {
        let sptr = src.as_ptr();
        let dptr = dst.as_mut_ptr();
        let cnt = chunks;
        match k {
            2 => asm!(
                "2:",
                "vld1.32 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vst2.32 {{d0, d1}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _,
                options(nostack),
            ),
            3 => asm!(
                "2:",
                "vld1.32 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vst3.32 {{d0, d1, d2}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            4 => asm!(
                "2:",
                "vld1.32 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vmov d3, d0",
                "vst4.32 {{d0, d1, d2, d3}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            _ => {}
        }
    }
    let ku = k as usize;
    let mut i = done;
    while i < n {
        let v = *src.get_unchecked(i);
        let base = i * ku;
        for c in 0..ku {
            *dst.get_unchecked_mut(base + c) = v;
        }
        i += 1;
    }
}

#[inline]
fn expand_u32_runs(src: &[u32], runs: &[CleanRun], dst: &mut [u32]) {
    let mut pos = 0usize;
    for &run in runs {
        let px = src[run.sx as usize];
        let n = run.count as usize;
        dst[pos..pos + n].fill(px);
        pos += n;
    }
}

/// Branchless 16-byte broadcast run expansion for `u32` rows when all runs are `<= 4` and `dst.len() >= rw + 4`.
#[inline]
fn expand_u32_runs_fast(src: &[u32], runs: &[CleanRun], runs_le4: bool, rw: usize, dst: &mut [u32]) {
    if runs_le4 && dst.len() >= rw + 4 {
        let mut pos = 0usize;
        let ptr = dst.as_mut_ptr();
        for &run in runs {
            let v = src[run.sx as usize];
            // SAFETY: `pos < rw` and `dst.len() >= rw + 4`, so 4x u32 write is strictly in bounds.
            unsafe { ptr.add(pos).cast::<[u32; 4]>().write_unaligned([v, v, v, v]) };
            pos += run.count as usize;
        }
        return;
    }
    expand_u32_runs(src, runs, dst);
}

#[inline]
fn expand_u32_strip(src: &[u32], runs: &[CleanRun], strip_x: usize, strip_len: usize, dst: &mut [u32]) {
    let mut x = 0usize;
    let end = strip_x + strip_len;
    for &run in runs {
        let n = run.count as usize;
        let lo = x.max(strip_x);
        let hi = (x + n).min(end);
        if lo < hi {
            dst[lo - strip_x..hi - strip_x].fill(src[run.sx as usize]);
        }
        x += n;
        if x >= end {
            break;
        }
    }
}

/// Expands a `u16` row horizontally by exact integer `k` (`2`, `3`, or `4`) using ARMv7 NEON `vst2.16`/`vst3.16`/`vst4.16`.
#[inline]
fn expand_u16_int(src: &[u16], dst: &mut [u16], k: u8) {
    debug_assert!(dst.len() >= src.len() * k as usize);
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; `dst.len() >= src.len() * k`.
        unsafe { expand_u16_int_arm_neon(src, dst, k) };
        return;
    }
    expand_u16_int_scalar(src, dst, k);
}

#[allow(dead_code)]
#[inline]
fn expand_u16_int_scalar(src: &[u16], dst: &mut [u16], k: u8) {
    let ku = k as usize;
    for (i, &v) in src.iter().enumerate() {
        dst[i * ku..(i + 1) * ku].fill(v);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn expand_u16_int_arm_neon(src: &[u16], dst: &mut [u16], k: u8) {
    use core::arch::asm;
    let n = src.len();
    let chunks = n >> 2; // 4 u16s per iteration
    let done = chunks << 2;
    if chunks > 0 {
        let sptr = src.as_ptr();
        let dptr = dst.as_mut_ptr();
        let cnt = chunks;
        match k {
            2 => asm!(
                "2:",
                "vld1.16 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vst2.16 {{d0, d1}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _,
                options(nostack),
            ),
            3 => asm!(
                "2:",
                "vld1.16 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vst3.16 {{d0, d1, d2}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            4 => asm!(
                "2:",
                "vld1.16 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vmov d3, d0",
                "vst4.16 {{d0, d1, d2, d3}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            _ => {}
        }
    }
    let ku = k as usize;
    let mut i = done;
    while i < n {
        let v = *src.get_unchecked(i);
        let base = i * ku;
        for c in 0..ku {
            *dst.get_unchecked_mut(base + c) = v;
        }
        i += 1;
    }
}

#[inline]
fn expand_u16_runs(src: &[u16], runs: &[CleanRun], runs_le4: bool, rw: usize, dst: &mut [u16]) {
    if runs_le4 && dst.len() >= rw + 4 {
        let mut pos = 0usize;
        let ptr = dst.as_mut_ptr();
        for &run in runs {
            let v = src[run.sx as usize];
            let v4 = (v as u64).wrapping_mul(0x0001_0001_0001_0001);
            // SAFETY: `pos < rw` and `dst.len() >= rw + 4`, so 4x u16 write is strictly in bounds.
            unsafe { ptr.add(pos).cast::<u64>().write_unaligned(v4) };
            pos += run.count as usize;
        }
        return;
    }
    let mut pos = 0usize;
    for &run in runs {
        let v = src[run.sx as usize];
        let n = run.count as usize;
        dst[pos..pos + n].fill(v);
        pos += n;
    }
}

#[inline]
fn expand_u16_strip(src: &[u16], runs: &[CleanRun], strip_x: usize, strip_len: usize, dst: &mut [u16]) {
    let mut x = 0usize;
    let end = strip_x + strip_len;
    for &run in runs {
        let n = run.count as usize;
        let lo = x.max(strip_x);
        let hi = (x + n).min(end);
        if lo < hi {
            dst[lo - strip_x..hi - strip_x].fill(src[run.sx as usize]);
        }
        x += n;
        if x >= end {
            break;
        }
    }
}

fn blit_clean_row_deg0(row: &[u8], fmt: PixelFormat, gba_lcd: bool, runs: &[CleanRun], dst_row: &mut [u32]) {
    let mut pos = 0usize;
    for &run in runs {
        let px = decode_pixel(row, run.sx as usize, fmt, gba_lcd);
        let n = run.count as usize;
        dst_row[pos..pos + n].fill(px);
        pos += n;
    }
}

// ============================================================================
// Pixel Transparency L1/NEON Kernels (inspired by PT-SkyWalker541, MIT)
// ============================================================================

/// Persistent 1-worker band renderer for `PixelTransparency` on dual-core handhelds (e.g. SSD202D).
/// Lazily spawned only when `PixelTransparency` renders on a >= 2-core CPU; zero threads spawned for other looks.
/// The worker writes its band straight into the caller's shared row sink ([`BlitPlan::blit_rows_shared`]): no band
/// buffer, no copy after the join.
struct PtBandJob {
    plan: *const BlitPlan,
    src_ptr: *const u8,
    src_len: usize,
    pitch: usize,
    fmt: PixelFormat,
    y_start: usize,
    y_end: usize,
    /// The caller's row sink with its lifetime erased; `PtJoinGuard` waits for the worker before the caller returns.
    emit: *const (dyn Fn(usize, usize, &[u32]) + Sync + 'static),
}

// SAFETY: `PtBandJob` is only processed while the calling thread waits in `PtBandWorker::join` (`PtJoinGuard` waits
// even when the caller unwinds), so `plan`, `src_ptr..src_len` and `emit` strictly outlive the job; `emit` is `Sync`
// and gets only rows the caller does not write itself.
unsafe impl Send for PtBandJob {}

struct PtWorkerState {
    job: Option<PtBandJob>,
    done: bool,
}

struct PtBandWorker {
    call_lock: std::sync::Mutex<()>,
    state: std::sync::Arc<(std::sync::Mutex<PtWorkerState>, std::sync::Condvar, std::sync::Condvar)>,
    /// The worker's kernel thread id (`0` until it has started), for its CPU affinity.
    tid: std::sync::Arc<std::sync::atomic::AtomicI32>,
    /// The one CPU the worker is bound to (`-1`: not bound yet).
    cpu: std::sync::atomic::AtomicI32,
    /// The CPUs the worker may be bound to: its creator's set, which it inherited (a `taskset` on the player holds).
    #[cfg(target_os = "linux")]
    allowed: libc::cpu_set_t,
}

/// The worker's band in flight: dropping it waits for the worker, also when the caller unwinds, so nothing the job
/// points to goes away while the worker still uses it.
struct PtJoinGuard<'a>(&'a PtBandWorker);

impl<'a> PtJoinGuard<'a> {
    fn dispatch(worker: &'a PtBandWorker, job: PtBandJob) -> Self {
        worker.dispatch(job);
        Self(worker)
    }
}

impl Drop for PtJoinGuard<'_> {
    fn drop(&mut self) {
        self.0.join();
    }
}

impl PtBandWorker {
    fn dispatch(&self, job: PtBandJob) {
        self.keep_off_caller_cpu();
        let (lock, cv_job, _) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.job = Some(job);
        st.done = false;
        cv_job.notify_one();
    }

    fn join(&self) {
        let (lock, _, cv_done) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !st.done {
            st = cv_done.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Binds the worker to a CPU other than the caller's. Left to itself, the Mini's kernel wakes the worker on the
    /// waking CPU nearly every frame, where it only takes turns with the caller and the band split is slower than one
    /// thread. One `getcpu` per frame; the affinity changes only when the caller has moved onto the worker's CPU.
    #[cfg(target_os = "linux")]
    fn keep_off_caller_cpu(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        let tid = self.tid.load(Relaxed);
        // SAFETY: `sched_getcpu` has no arguments; a failure is a negative number.
        let here = unsafe { libc::sched_getcpu() };
        if tid <= 0 || here < 0 {
            return;
        }
        let bound = self.cpu.load(Relaxed);
        if bound >= 0 && bound != here {
            return;
        }
        let cpus = 8 * std::mem::size_of::<libc::cpu_set_t>();
        let here = here as usize;
        // The next allowed CPU after the caller's that takes the worker (one that is offline refuses it).
        // SAFETY (`CPU_ISSET`, `CPU_SET`): CPU numbers below the set's size in bits.
        for target in (1..cpus).map(|i| (here + i) % cpus).filter(|&c| unsafe { libc::CPU_ISSET(c, &self.allowed) }) {
            let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
            unsafe { libc::CPU_SET(target, &mut set) };
            // SAFETY: the worker's own thread id and a set of one allowed CPU.
            if unsafe { libc::sched_setaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &set) } == 0 {
                self.cpu.store(target as i32, Relaxed);
                return;
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn keep_off_caller_cpu(&self) {}
}

#[inline]
fn pt_parallel_available() -> bool {
    static PAR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PAR.get_or_init(|| std::thread::available_parallelism().map_or(false, |n| n.get() >= 2))
}

fn pt_band_worker() -> Option<&'static PtBandWorker> {
    static WORKER: std::sync::OnceLock<Option<PtBandWorker>> = std::sync::OnceLock::new();
    WORKER
        .get_or_init(|| {
            let state = std::sync::Arc::new((
                std::sync::Mutex::new(PtWorkerState { job: None, done: true }),
                std::sync::Condvar::new(),
                std::sync::Condvar::new(),
            ));
            let tid = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
            // SAFETY: `sched_getaffinity` fills the set it is given; on failure the set stays empty (never bound).
            #[cfg(target_os = "linux")]
            let allowed = unsafe {
                let mut set: libc::cpu_set_t = std::mem::zeroed();
                if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
                    set = std::mem::zeroed();
                }
                set
            };
            let worker_state = std::sync::Arc::clone(&state);
            let worker_tid = std::sync::Arc::clone(&tid);
            let spawned = std::thread::Builder::new()
                .name("pt-neon".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    // The raw system call: glibc 2.28 (the Mini's userland) has no `gettid` wrapper.
                    #[cfg(target_os = "linux")]
                    // SAFETY: `gettid` has no arguments and cannot fail.
                    worker_tid.store(unsafe { libc::syscall(libc::SYS_gettid) } as i32, std::sync::atomic::Ordering::Relaxed);
                    #[cfg(not(target_os = "linux"))]
                    let _ = &worker_tid;
                    let (lock, cv_job, cv_done) = &*worker_state;
                    loop {
                        let job = {
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(job) = st.job.take() {
                                    break job;
                                }
                                st = cv_job.wait(st).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        // A panic in the band still ends in `done`, so the caller's join never hangs.
                        // SAFETY: caller holds `call_lock` and blocks in `join()` until `done = true`,
                        // guaranteeing `plan`, `src_ptr..src_len` and `emit` stay valid; the rows are the caller's
                        // other band.
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                            let plan = &*job.plan;
                            let src = std::slice::from_raw_parts(job.src_ptr, job.src_len);
                            let emit = &*job.emit;
                            plan.rows_pixel_transparency_range(src, job.pitch, job.fmt, job.y_start, job.y_end, &mut |dy, x, row| {
                                emit(dy, x, row)
                            });
                        }));
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        st.done = true;
                        cv_done.notify_one();
                    }
                });
            let spawned = spawned.ok()?;
            // The first frame already binds the worker away from the caller: wait (briefly, once) for its thread id.
            #[cfg(target_os = "linux")]
            for _ in 0..200 {
                if tid.load(std::sync::atomic::Ordering::Relaxed) > 0 || spawned.is_finished() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            drop(spawned);
            Some(PtBandWorker {
                call_lock: std::sync::Mutex::new(()),
                state,
                tid,
                cpu: std::sync::atomic::AtomicI32::new(-1),
                #[cfg(target_os = "linux")]
                allowed,
            })
        })
        .as_ref()
}

/// Reusable source-resolution scratch buffers for Pixel Transparency (allocated once per frame on stack,
/// sized to `PT_SRC_W = 512`, eliminating per-row stack zeroing).
struct PtSrcScratch {
    r: [u8; PT_SRC_W],
    g: [u8; PT_SRC_W],
    b: [u8; PT_SRC_W],
    luma: [u8; PT_SRC_W],
    sat: [u8; PT_SRC_W],
    sat_w: [u8; PT_SRC_W],
    alpha: [u8; PT_SRC_W],
    srev: [u8; PT_SRC_W],
    pix_rgba: [u32; PT_SRC_W],
    back_rgba: [u32; PT_SRC_W],
    grid_pair: [u16; PT_SRC_W],
}

impl PtSrcScratch {
    #[inline]
    fn new() -> Self {
        Self {
            r: [0; PT_SRC_W],
            g: [0; PT_SRC_W],
            b: [0; PT_SRC_W],
            luma: [0; PT_SRC_W],
            sat: [0; PT_SRC_W],
            sat_w: [0; PT_SRC_W],
            alpha: [0; PT_SRC_W],
            srev: [0; PT_SRC_W],
            pix_rgba: [0; PT_SRC_W],
            back_rgba: [0; PT_SRC_W],
            grid_pair: [0; PT_SRC_W],
        }
    }
}

/// Zero-LUT RGB565 unpack directly into planar `(r, g, b)` plus Rec.709 `luma` and chroma `sat`.
/// ARMv7 NEON processes 8 source pixels in registers; scalar fallback is bit-identical.
#[inline]
fn decode_rgb565_planar_luma_sat(row: &[u8], r: &mut [u8], g: &mut [u8], b: &mut [u8], luma: &mut [u8], sat: &mut [u8]) {
    debug_assert_eq!(r.len(), g.len());
    debug_assert_eq!(r.len(), b.len());
    debug_assert_eq!(r.len(), luma.len());
    debug_assert_eq!(r.len(), sat.len());
    debug_assert!(row.len() >= r.len() * 2);
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified above; slice lengths verified above.
        unsafe { decode_rgb565_planar_luma_sat_arm_neon(row, r, g, b, luma, sat) };
        return;
    }
    decode_rgb565_planar_luma_sat_scalar(row, r, g, b, luma, sat);
}

#[inline(always)]
fn rgb8_luma_sat(r: u8, g: u8, b: u8) -> (u8, u8) {
    let luma = ((54u16 * r as u16 + 183u16 * g as u16 + 19u16 * b as u16 + 128) >> 8) as u8;
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    (luma, mx - mn)
}

#[allow(dead_code)]
#[inline]
fn decode_rgb565_planar_luma_sat_scalar(row: &[u8], r: &mut [u8], g: &mut [u8], b: &mut [u8], luma: &mut [u8], sat: &mut [u8]) {
    for x in 0..r.len() {
        let (cr, cg, cb) = decode_raw_rgb8(row, x, PixelFormat::Rgb565);
        r[x] = cr;
        g[x] = cg;
        b[x] = cb;
        let (l, s) = rgb8_luma_sat(cr, cg, cb);
        luma[x] = l;
        sat[x] = s;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn decode_rgb565_planar_luma_sat_arm_neon(
    row: &[u8],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    luma: &mut [u8],
    sat: &mut [u8],
) {
    use core::arch::asm;
    let n = r.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let sptr = row.as_ptr();
        let pr = r.as_mut_ptr();
        let pg = g.as_mut_ptr();
        let pb = b.as_mut_ptr();
        let pl = luma.as_mut_ptr();
        let ps = sat.as_mut_ptr();
        let cnt = chunks;
        asm!(
            "vmov.i8 d24, #54",
            "vmov.i8 d25, #183",
            "vmov.i8 d26, #19",
            "vmov.i8 d28, #0xf8",
            "vmov.i8 d29, #0xfc",
            "2:",
            "vld1.16 {{q0}}, [{sptr}]!",
            "vshrn.i16 d18, q0, #8",
            "vshrn.i16 d17, q0, #3",
            "vmovn.i16 d16, q0",
            "vand d18, d18, d28",
            "vand d17, d17, d29",
            "vshl.u8 d16, d16, #3",
            "vshr.u8 d2, d18, #5",
            "vshr.u8 d3, d17, #6",
            "vshr.u8 d4, d16, #5",
            "vorr d18, d18, d2",
            "vorr d17, d17, d3",
            "vorr d16, d16, d4",
            "vmull.u8 q10, d18, d24",
            "vmax.u8 d2, d18, d17",
            "vmin.u8 d3, d18, d17",
            "vmlal.u8 q10, d17, d25",
            "vmax.u8 d2, d2, d16",
            "vmin.u8 d3, d3, d16",
            "vmlal.u8 q10, d16, d26",
            "vsub.i8 d2, d2, d3",
            "vrshrn.i16 d3, q10, #8",
            "vst1.8 {{d18}}, [{pr}]!",
            "vst1.8 {{d17}}, [{pg}]!",
            "vst1.8 {{d16}}, [{pb}]!",
            "vst1.8 {{d3}},  [{pl}]!",
            "vst1.8 {{d2}},  [{ps}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            sptr = inout(reg) sptr => _,
            pr = inout(reg) pr => _,
            pg = inout(reg) pg => _,
            pb = inout(reg) pb => _,
            pl = inout(reg) pl => _,
            ps = inout(reg) ps => _,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q1") _, out("q2") _,
            out("q8") _, out("q9") _, out("q10") _,
            out("q12") _, out("q13") _, out("q14") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        let (cr, cg, cb) = decode_raw_rgb8(row, i, PixelFormat::Rgb565);
        *r.get_unchecked_mut(i) = cr;
        *g.get_unchecked_mut(i) = cg;
        *b.get_unchecked_mut(i) = cb;
        let (l, s) = rgb8_luma_sat(cr, cg, cb);
        *luma.get_unchecked_mut(i) = l;
        *sat.get_unchecked_mut(i) = s;
        i += 1;
    }
}

/// Computes reflective backing RGB (`mix(tint, pix * sat_backing, sat_w)`) and packs both
/// `pix_rgba = [b, g, r, alpha_base]` and `back_rgba = [back_b, back_g, back_r, shadow_rev]`
/// in one 8-wide ARMv7 NEON pass (bit-identical scalar fallback).
#[allow(clippy::too_many_arguments)]
#[inline]
fn pack_pt_source_row(
    pix_rgba: &mut [u32],
    back_rgba: &mut [u32],
    r: &[u8],
    g: &[u8],
    b: &[u8],
    sat_w: &[u8],
    alpha_base: &[u8],
    shadow_rev: &[u8],
    tint_rgb: [u8; 3],
    sat_backing_q8: u8,
) {
    debug_assert_eq!(pix_rgba.len(), r.len());
    debug_assert_eq!(back_rgba.len(), r.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; all slices share length `r.len()`.
        unsafe { pack_pt_source_row_arm_neon(pix_rgba, back_rgba, r, g, b, sat_w, alpha_base, shadow_rev, tint_rgb, sat_backing_q8) };
        return;
    }
    pack_pt_source_row_scalar(pix_rgba, back_rgba, r, g, b, sat_w, alpha_base, shadow_rev, tint_rgb, sat_backing_q8);
}

#[allow(dead_code, clippy::too_many_arguments)]
#[inline]
fn pack_pt_source_row_scalar(
    pix_rgba: &mut [u32],
    back_rgba: &mut [u32],
    r: &[u8],
    g: &[u8],
    b: &[u8],
    sat_w: &[u8],
    alpha_base: &[u8],
    shadow_rev: &[u8],
    tint_rgb: [u8; 3],
    sat_backing_q8: u8,
) {
    let (tr, tg, tb) = (tint_rgb[0] as u32, tint_rgb[1] as u32, tint_rgb[2] as u32);
    let sb = sat_backing_q8 as u32;
    for i in 0..r.len() {
        let (cr, cg, cb) = (r[i], g[i], b[i]);
        let sw = sat_w[i] as u32;
        let ps_r = (cr as u32 * sb + 128) >> 8;
        let ps_g = (cg as u32 * sb + 128) >> 8;
        let ps_b = (cb as u32 * sb + 128) >> 8;
        let br = ((tr * (256 - sw) + ps_r * sw + 128) >> 8) as u8;
        let bg = ((tg * (256 - sw) + ps_g * sw + 128) >> 8) as u8;
        let bb = ((tb * (256 - sw) + ps_b * sw + 128) >> 8) as u8;
        pix_rgba[i] = u32::from_le_bytes([cb, cg, cr, alpha_base[i]]);
        back_rgba[i] = u32::from_le_bytes([bb, bg, br, shadow_rev[i]]);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
#[inline]
unsafe fn pack_pt_source_row_arm_neon(
    pix_rgba: &mut [u32],
    back_rgba: &mut [u32],
    r: &[u8],
    g: &[u8],
    b: &[u8],
    sat_w: &[u8],
    alpha_base: &[u8],
    shadow_rev: &[u8],
    tint_rgb: [u8; 3],
    sat_backing_q8: u8,
) {
    use core::arch::asm;
    let n = r.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let dpix = pix_rgba.as_mut_ptr();
        let dback = back_rgba.as_mut_ptr();
        let pr = r.as_ptr();
        let pg = g.as_ptr();
        let pb = b.as_ptr();
        let psw = sat_w.as_ptr();
        let pab = alpha_base.as_ptr();
        let psr = shadow_rev.as_ptr();
        let cnt = chunks;
        let tint: u32 = (tint_rgb[0] as u32)
            | ((tint_rgb[1] as u32) << 8)
            | ((tint_rgb[2] as u32) << 16)
            | ((sat_backing_q8 as u32) << 24);
        asm!(
            "vdup.8 d24, {tint}",
            "lsr {tint}, {tint}, #8",
            "vdup.8 d25, {tint}",
            "lsr {tint}, {tint}, #8",
            "vdup.8 d26, {tint}",
            "lsr {tint}, {tint}, #8",
            "vdup.8 d27, {tint}",
            "2:",
            "vld1.8 {{d16}}, [{pb}]!",
            "vld1.8 {{d17}}, [{pg}]!",
            "vld1.8 {{d18}}, [{pr}]!",
            "vld1.8 {{d19}}, [{pab}]!",
            "vld1.8 {{d4}},  [{psw}]!",
            "vld1.8 {{d23}}, [{psr}]!",
            "vst4.8 {{d16, d17, d18, d19}}, [{dpix}]!",
            "vmull.u8 q0, d16, d27",
            "vmull.u8 q1, d17, d27",
            "vmull.u8 q3, d18, d27",
            "vshll.u8 q8,  d26, #8",
            "vshll.u8 q9,  d25, #8",
            "vshll.u8 q14, d24, #8",
            "vrshrn.i16 d0, q0, #8",
            "vrshrn.i16 d2, q1, #8",
            "vrshrn.i16 d6, q3, #8",
            "vmlsl.u8 q8,  d26, d4",
            "vmlsl.u8 q9,  d25, d4",
            "vmlsl.u8 q14, d24, d4",
            "vmlal.u8 q8,  d0,  d4",
            "vmlal.u8 q9,  d2,  d4",
            "vmlal.u8 q14, d6,  d4",
            "vrshrn.i16 d20, q8,  #8",
            "vrshrn.i16 d21, q9,  #8",
            "vrshrn.i16 d22, q14, #8",
            "vst4.8 {{d20, d21, d22, d23}}, [{dback}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dpix = inout(reg) dpix => _,
            dback = inout(reg) dback => _,
            pr = inout(reg) pr => _,
            pg = inout(reg) pg => _,
            pb = inout(reg) pb => _,
            psw = inout(reg) psw => _,
            pab = inout(reg) pab => _,
            psr = inout(reg) psr => _,
            cnt = inout(reg) cnt => _,
            tint = inout(reg) tint => _,
            out("q0") _, out("q1") _, out("q2") _, out("q3") _,
            out("q8") _, out("q9") _, out("q10") _, out("q11") _,
            out("q12") _, out("q13") _, out("q14") _,
            options(nostack),
        );
    }
    let (tr, tg, tb) = (tint_rgb[0] as u32, tint_rgb[1] as u32, tint_rgb[2] as u32);
    let sb = sat_backing_q8 as u32;
    let mut i = done;
    while i < n {
        let cr = *r.get_unchecked(i);
        let cg = *g.get_unchecked(i);
        let cb = *b.get_unchecked(i);
        let sw = *sat_w.get_unchecked(i) as u32;
        let ps_r = (cr as u32 * sb + 128) >> 8;
        let ps_g = (cg as u32 * sb + 128) >> 8;
        let ps_b = (cb as u32 * sb + 128) >> 8;
        let br = ((tr * (256 - sw) + ps_r * sw + 128) >> 8) as u8;
        let bg = ((tg * (256 - sw) + ps_g * sw + 128) >> 8) as u8;
        let bb = ((tb * (256 - sw) + ps_b * sw + 128) >> 8) as u8;
        *pix_rgba.get_unchecked_mut(i) = u32::from_le_bytes([cb, cg, cr, *alpha_base.get_unchecked(i)]);
        *back_rgba.get_unchecked_mut(i) = u32::from_le_bytes([bb, bg, br, *shadow_rev.get_unchecked(i)]);
        i += 1;
    }
}

/// Expands a `u8` planar source row by exact integer `k` (`2`, `3`, or `4`) using ARMv7 NEON `vst2.8`/`vst3.8`/`vst4.8`.
#[inline]
fn expand_u8_int(src: &[u8], dst: &mut [u8], k: u8) {
    debug_assert!(dst.len() >= src.len() * k as usize);
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; `dst` has at least `src.len() * k` bytes.
        unsafe { expand_u8_int_arm_neon(src, dst, k) };
        return;
    }
    expand_u8_int_scalar(src, dst, k);
}

#[allow(dead_code)]
#[inline]
fn expand_u8_int_scalar(src: &[u8], dst: &mut [u8], k: u8) {
    let ku = k as usize;
    for (i, &v) in src.iter().enumerate() {
        dst[i * ku..(i + 1) * ku].fill(v);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn expand_u8_int_arm_neon(src: &[u8], dst: &mut [u8], k: u8) {
    use core::arch::asm;
    let n = src.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let sptr = src.as_ptr();
        let dptr = dst.as_mut_ptr();
        let cnt = chunks;
        match k {
            2 => asm!(
                "2:",
                "vld1.8 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vst2.8 {{d0, d1}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _,
                options(nostack),
            ),
            3 => asm!(
                "2:",
                "vld1.8 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vst3.8 {{d0, d1, d2}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            4 => asm!(
                "2:",
                "vld1.8 {{d0}}, [{sptr}]!",
                "vmov d1, d0",
                "vmov d2, d0",
                "vmov d3, d0",
                "vst4.8 {{d0, d1, d2, d3}}, [{dptr}]!",
                "subs {cnt}, {cnt}, #1",
                "bne 2b",
                sptr = inout(reg) sptr => _,
                dptr = inout(reg) dptr => _,
                cnt = inout(reg) cnt => _,
                out("q0") _, out("q1") _,
                options(nostack),
            ),
            _ => {}
        }
    }
    let ku = k as usize;
    let mut i = done;
    while i < n {
        let v = *src.get_unchecked(i);
        let base = i * ku;
        for c in 0..ku {
            *dst.get_unchecked_mut(base + c) = v;
        }
        i += 1;
    }
}

/// Expands a `u8` planar source row using precomputed `runs`.
/// When `runs_le4` is true and `dst` has 4 slack bytes past `rw`, uses branchless 32-bit broadcast stores.
#[inline]
fn expand_u8_runs(src: &[u8], runs: &[CleanRun], runs_le4: bool, rw: usize, dst: &mut [u8]) {
    if runs_le4 && dst.len() >= rw + 4 {
        let mut pos = 0usize;
        let ptr = dst.as_mut_ptr();
        for &run in runs {
            let v = src[run.sx as usize];
            let v4 = (v as u32).wrapping_mul(0x0101_0101);
            // SAFETY: `pos < rw` and `dst.len() >= rw + 4`, so 4-byte unaligned write is strictly in bounds.
            unsafe { ptr.add(pos).cast::<u32>().write_unaligned(v4) };
            pos += run.count as usize;
        }
        return;
    }
    let mut pos = 0usize;
    for &run in runs {
        let v = src[run.sx as usize];
        let n = run.count as usize;
        dst[pos..pos + n].fill(v);
        pos += n;
    }
}

/// Expands a `u8` planar source row for a sub-strip `[strip_x..strip_x + strip_len]`.
fn expand_u8_strip(src: &[u8], runs: &[CleanRun], strip_x: usize, strip_len: usize, dst: &mut [u8]) {
    let mut x = 0usize;
    let end = strip_x + strip_len;
    for &run in runs {
        let n = run.count as usize;
        let lo = x.max(strip_x);
        let hi = (x + n).min(end);
        if lo < hi {
            dst[lo - strip_x..hi - strip_x].fill(src[run.sx as usize]);
        }
        x += n;
        if x >= end {
            break;
        }
    }
}

/// Computes packed `[w_dk_x, w_bg_x] = ((grid_pair * gap_mix_x + 128) >> 8)` in one 8-wide ARMv7 NEON pass.
#[inline]
fn mul_grid_pair_q8(dst: &mut [u16], grid_pair: &[u16], gap_mix_x: &[u8]) {
    debug_assert_eq!(dst.len(), grid_pair.len());
    debug_assert_eq!(dst.len(), gap_mix_x.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; slices have identical length.
        unsafe { mul_grid_pair_q8_arm_neon(dst, grid_pair, gap_mix_x) };
        return;
    }
    mul_grid_pair_q8_scalar(dst, grid_pair, gap_mix_x);
}

#[allow(dead_code)]
#[inline]
fn mul_grid_pair_q8_scalar(dst: &mut [u16], grid_pair: &[u16], gap_mix_x: &[u8]) {
    for i in 0..dst.len() {
        let [dk, bg] = grid_pair[i].to_le_bytes();
        let gx = gap_mix_x[i] as u16;
        let wdk = ((dk as u16 * gx + 128) >> 8) as u8;
        let wbg = ((bg as u16 * gx + 128) >> 8) as u8;
        dst[i] = u16::from_le_bytes([wdk, wbg]);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn mul_grid_pair_q8_arm_neon(dst: &mut [u16], grid_pair: &[u16], gap_mix_x: &[u8]) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let dptr = dst.as_mut_ptr();
        let gptr = grid_pair.as_ptr();
        let xptr = gap_mix_x.as_ptr();
        let cnt = chunks;
        asm!(
            "2:",
            "vld2.8 {{d0, d1}}, [{gptr}]!",
            "vld1.8 {{d2}}, [{xptr}]!",
            "vmull.u8 q8, d0, d2",
            "vmull.u8 q9, d1, d2",
            "vrshrn.i16 d4, q8, #8",
            "vrshrn.i16 d5, q9, #8",
            "vst2.8 {{d4, d5}}, [{dptr}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dptr = inout(reg) dptr => _,
            gptr = inout(reg) gptr => _,
            xptr = inout(reg) xptr => _,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q1") _, out("q2") _,
            out("q8") _, out("q9") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        let [dk, bg] = (*grid_pair.get_unchecked(i)).to_le_bytes();
        let gx = *gap_mix_x.get_unchecked(i) as u16;
        let wdk = ((dk as u16 * gx + 128) >> 8) as u8;
        let wbg = ((bg as u16 * gx + 128) >> 8) as u8;
        *dst.get_unchecked_mut(i) = u16::from_le_bytes([wdk, wbg]);
        i += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_logical_row_planar_luma_sat(
    src_bytes: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    src_w: usize,
    src_h: usize,
    rotation: Rotation,
    ly: usize,
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    luma: &mut [u8],
    sat: &mut [u8],
) {
    if rotation == Rotation::Deg0 && fmt == PixelFormat::Rgb565 {
        decode_rgb565_planar_luma_sat(&src_bytes[ly * pitch..], r, g, b, luma, sat);
        return;
    }
    let n = r.len();
    for lx in 0..n {
        let (rx, ry) = map_rotated_coords(lx, ly, src_w, src_h, rotation);
        let (cr, cg, cb) = decode_raw_rgb8(&src_bytes[ry * pitch..], rx, fmt);
        r[lx] = cr;
        g[lx] = cg;
        b[lx] = cb;
        let (l, s) = rgb8_luma_sat(cr, cg, cb);
        luma[lx] = l;
        sat[lx] = s;
    }
}

/// Decodes one logical source row, computes source-resolution Pixel Transparency properties, packs
/// them into `[pix_rgba, back_rgba, grid_pair]`, and expands horizontally into the output-width caches.
#[allow(clippy::too_many_arguments)]
fn prepare_pt_row(
    src_bytes: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    gba_lcd: bool,
    src_w: usize,
    src_h: usize,
    eff_w: usize,
    rotation: Rotation,
    sy: usize,
    pt: &PtPlan,
    strip_x: usize,
    strip_len: usize,
    rw: usize,
    sc: &mut PtSrcScratch,
    pix_rgba: &mut [u32; STRIP_W + 4],
    back_rgba: &mut [u32; STRIP_W + 4],
    grid_pair: &mut [u16; STRIP_W + 4],
    luma_out: &mut [u8; STRIP_W + PT_LUMA_PAD + 4],
) {
    let white_alpha_q8 = pt.white_alpha_q8;

    if eff_w <= PT_SRC_W {
        decode_logical_row_planar_luma_sat(
            src_bytes,
            pitch,
            fmt,
            src_w,
            src_h,
            rotation,
            sy,
            &mut sc.r[..eff_w],
            &mut sc.g[..eff_w],
            &mut sc.b[..eff_w],
            &mut sc.luma[..eff_w],
            &mut sc.sat[..eff_w],
        );

        if gba_lcd {
            if pt.colour_mix_q8 >= 256 {
                apply_gba_planar(&mut sc.r[..eff_w], &mut sc.g[..eff_w], &mut sc.b[..eff_w]);
            } else if pt.colour_mix_q8 > 0 {
                apply_gba_planar_mixed(&mut sc.r[..eff_w], &mut sc.g[..eff_w], &mut sc.b[..eff_w], pt.colour_mix_q8);
            }
        }

        // Source-pixel curve lookups (all 7 tables fit inside 1.75 KiB of L1D cache).
        for sx in 0..eff_w {
            let l = sc.luma[sx] as usize;
            let s = sc.sat[sx] as usize;
            sc.sat_w[sx] = pt.sat_w[s];
            let ab = pt.alpha_luma[l];
            let wm = (pt.white_luma[l] as u16 * pt.inv_sat[s] as u16 + 128) >> 8;
            let wa = ab.max(white_alpha_q8);
            sc.alpha[sx] = ab + (((wa - ab) as u16 * wm + 128) >> 8) as u8;
            sc.srev[sx] = pt.shadow_rev[l];
            sc.grid_pair[sx] = u16::from_le_bytes([pt.grid_dk[l], pt.grid_bg[l]]);
        }

        pack_pt_source_row(
            &mut sc.pix_rgba[..eff_w],
            &mut sc.back_rgba[..eff_w],
            &sc.r[..eff_w],
            &sc.g[..eff_w],
            &sc.b[..eff_w],
            &sc.sat_w[..eff_w],
            &sc.alpha[..eff_w],
            &sc.srev[..eff_w],
            pt.tint_rgb,
            pt.sat_backing_q8,
        );

        let luma_body = &mut luma_out[PT_LUMA_PAD..];
        if strip_len == rw && pt.int_x != 0 {
            let k = pt.int_x;
            expand_u32_int(&sc.pix_rgba[..eff_w], pix_rgba, k);
            expand_u32_int(&sc.back_rgba[..eff_w], back_rgba, k);
            expand_u16_int(&sc.grid_pair[..eff_w], grid_pair, k);
            expand_u8_int(&sc.luma[..eff_w], luma_body, k);
        } else if strip_len == rw {
            let runs = &pt.x_runs;
            let le4 = pt.runs_le4;
            expand_u32_runs_fast(&sc.pix_rgba[..eff_w], runs, le4, rw, pix_rgba);
            expand_u32_runs_fast(&sc.back_rgba[..eff_w], runs, le4, rw, back_rgba);
            expand_u16_runs(&sc.grid_pair[..eff_w], runs, le4, rw, grid_pair);
            expand_u8_runs(&sc.luma[..eff_w], runs, le4, rw, luma_body);
        } else {
            let runs = &pt.x_runs;
            expand_u32_strip(&sc.pix_rgba[..eff_w], runs, strip_x, strip_len, pix_rgba);
            expand_u32_strip(&sc.back_rgba[..eff_w], runs, strip_x, strip_len, back_rgba);
            expand_u16_strip(&sc.grid_pair[..eff_w], runs, strip_x, strip_len, grid_pair);
            expand_u8_strip(&sc.luma[..eff_w], runs, strip_x, strip_len, luma_body);
            // Fill left pad from the real columns immediately preceding `strip_x`.
            if strip_x > 0 {
                let pad_start = strip_x.saturating_sub(PT_LUMA_PAD);
                let mut pad_tmp = [0u8; PT_LUMA_PAD];
                let pad_n = strip_x - pad_start;
                expand_u8_strip(&sc.luma[..eff_w], runs, pad_start, pad_n, &mut pad_tmp[..pad_n]);
                for k in 0..PT_LUMA_PAD {
                    luma_out[k] = if k + pad_n >= PT_LUMA_PAD {
                        pad_tmp[k + pad_n - PT_LUMA_PAD]
                    } else {
                        pad_tmp[0]
                    };
                }
                return;
            }
        }
        let edge = luma_out[PT_LUMA_PAD];
        luma_out[..PT_LUMA_PAD].fill(edge);
        return;
    }

    // Wide fallback (`eff_w > PT_SRC_W`): decode per-run with zero heap allocation.
    let lut = gba_lcd.then(gba_colour_lut);
    let mut x = 0usize;
    let end = strip_x + strip_len;
    for &run in &pt.x_runs {
        let n = run.count as usize;
        let lo = x.max(strip_x);
        let hi = (x + n).min(end);
        if lo < hi {
            let (rx, ry) = map_rotated_coords(run.sx as usize, sy, src_w, src_h, rotation);
            let (cr, cg, cb) = decode_raw_rgb8(&src_bytes[ry * pitch..], rx, fmt);
            let (l, s) = rgb8_luma_sat(cr, cg, cb);
            let (pr, pg, pb) = match lut {
                Some(l_tbl) if pt.colour_mix_q8 >= 256 => apply_gba_colour_lut_rgb8(l_tbl, cr, cg, cb),
                Some(l_tbl) if pt.colour_mix_q8 > 0 => {
                    let (gr, gg, gb) = apply_gba_colour_lut_rgb8(l_tbl, cr, cg, cb);
                    let m = pt.colour_mix_q8;
                    let inv = 256 - m;
                    (
                        ((cr as u16 * inv + gr as u16 * m + 128) >> 8) as u8,
                        ((cg as u16 * inv + gg as u16 * m + 128) >> 8) as u8,
                        ((cb as u16 * inv + gb as u16 * m + 128) >> 8) as u8,
                    )
                }
                _ => (cr, cg, cb),
            };
            let sw = pt.sat_w[s as usize] as u32;
            let sb = pt.sat_backing_q8 as u32;
            let br = ((pt.tint_rgb[0] as u32 * (256 - sw) + ((pr as u32 * sb + 128) >> 8) * sw + 128) >> 8) as u8;
            let bg = ((pt.tint_rgb[1] as u32 * (256 - sw) + ((pg as u32 * sb + 128) >> 8) * sw + 128) >> 8) as u8;
            let bb = ((pt.tint_rgb[2] as u32 * (256 - sw) + ((pb as u32 * sb + 128) >> 8) * sw + 128) >> 8) as u8;
            let ab = pt.alpha_luma[l as usize];
            let wm = (pt.white_luma[l as usize] as u16 * pt.inv_sat[s as usize] as u16 + 128) >> 8;
            let wa = ab.max(white_alpha_q8);
            let a = ab + (((wa - ab) as u16 * wm + 128) >> 8) as u8;
            let sr = pt.shadow_rev[l as usize];
            let gp = u16::from_le_bytes([pt.grid_dk[l as usize], pt.grid_bg[l as usize]]);
            let a0 = lo - strip_x;
            let a1 = hi - strip_x;
            pix_rgba[a0..a1].fill(u32::from_le_bytes([pb, pg, pr, a]));
            back_rgba[a0..a1].fill(u32::from_le_bytes([bb, bg, br, sr]));
            grid_pair[a0..a1].fill(gp);
            luma_out[PT_LUMA_PAD + a0..PT_LUMA_PAD + a1].fill(l);
        }
        x += n;
        if x >= end {
            break;
        }
    }
    let edge = luma_out[PT_LUMA_PAD];
    luma_out[..PT_LUMA_PAD].fill(edge);
}

/// Decodes only the luma plane for source row `sy` (rare path used when `sh_y` is not in the 2-row cache).
#[allow(clippy::too_many_arguments)]
fn prepare_pt_luma_only(
    src_bytes: &[u8],
    pitch: usize,
    fmt: PixelFormat,
    src_w: usize,
    src_h: usize,
    eff_w: usize,
    rotation: Rotation,
    sy: usize,
    pt: &PtPlan,
    strip_x: usize,
    strip_len: usize,
    rw: usize,
    src_luma: &mut [u8; PT_SRC_W],
    luma_out: &mut [u8; STRIP_W + PT_LUMA_PAD + 4],
) {
    if eff_w <= PT_SRC_W {
        for lx in 0..eff_w {
            let (rx, ry) = map_rotated_coords(lx, sy, src_w, src_h, rotation);
            let (cr, cg, cb) = decode_raw_rgb8(&src_bytes[ry * pitch..], rx, fmt);
            src_luma[lx] = rgb8_luma_sat(cr, cg, cb).0;
        }
        let body = &mut luma_out[PT_LUMA_PAD..];
        if strip_len == rw && pt.int_x != 0 {
            expand_u8_int(&src_luma[..eff_w], body, pt.int_x);
        } else if strip_len == rw {
            expand_u8_runs(&src_luma[..eff_w], &pt.x_runs, pt.runs_le4, rw, body);
        } else {
            expand_u8_strip(&src_luma[..eff_w], &pt.x_runs, strip_x, strip_len, body);
        }
        let edge = luma_out[PT_LUMA_PAD];
        luma_out[..PT_LUMA_PAD].fill(edge);
        return;
    }
    let mut x = 0usize;
    let end = strip_x + strip_len;
    for &run in &pt.x_runs {
        let n = run.count as usize;
        let lo = x.max(strip_x);
        let hi = (x + n).min(end);
        if lo < hi {
            let (rx, ry) = map_rotated_coords(run.sx as usize, sy, src_w, src_h, rotation);
            let (cr, cg, cb) = decode_raw_rgb8(&src_bytes[ry * pitch..], rx, fmt);
            let l = rgb8_luma_sat(cr, cg, cb).0;
            luma_out[PT_LUMA_PAD + (lo - strip_x)..PT_LUMA_PAD + (hi - strip_x)].fill(l);
        }
        x += n;
        if x >= end {
            break;
        }
    }
    let edge = luma_out[PT_LUMA_PAD];
    luma_out[..PT_LUMA_PAD].fill(edge);
}

#[inline(always)]
fn pt_mix_ch_scalar(p: u8, b: u8, d_pix: u8, k_back: u8) -> u8 {
    let t = p as u32 * (256 - d_pix as u32) + b as u32 * k_back as u32;
    ((t + 128) >> 8).min(255) as u8
}

/// Composes one Pixel Transparency output row on non-horizontal-gap rows (`gap_mix_y == 0`, ~60% of rows).
/// Hand-scheduled 8-wide ARMv7 NEON inline asm (`vld4.8`/`vld2.8`/`vst4.8`, zero stack spills);
/// scalar fallback is 100% bit-identical.
#[allow(clippy::too_many_arguments)]
#[inline]
fn pt_compose_row_cy0(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    w_pair_x: &[u16],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
) {
    debug_assert_eq!(grain_row.len(), PT_GRAIN_SIZE);
    debug_assert_eq!(dst.len(), pix_rgba.len());
    debug_assert_eq!(dst.len(), back_rgba.len());
    debug_assert_eq!(dst.len(), w_pair_x.len());
    debug_assert_eq!(dst.len(), luma_curr.len());
    debug_assert_eq!(dst.len(), nb_luma.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; all row slices share `dst.len()` and `grain_row.len() == 64`.
        unsafe {
            pt_compose_row_cy0_arm_neon(dst, pix_rgba, back_rgba, w_pair_x, luma_curr, nb_luma, grain_row, shadow_op);
        }
        return;
    }
    pt_compose_row_cy0_scalar(dst, pix_rgba, back_rgba, w_pair_x, luma_curr, nb_luma, grain_row, shadow_op);
}

#[allow(dead_code, clippy::too_many_arguments)]
#[inline]
fn pt_compose_row_cy0_scalar(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    w_pair_x: &[u16],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
) {
    let sh_op = shadow_op as u16;
    for i in 0..dst.len() {
        let [pb, pg, pr, alpha_base] = pix_rgba[i].to_le_bytes();
        let [bb, bg, br, shadow_rev] = back_rgba[i].to_le_bytes();
        let [w_dk, w_bg] = w_pair_x[i].to_le_bytes();
        let diff = luma_curr[i].saturating_sub(nb_luma[i]);
        let diff_q = diff.saturating_add(diff >> 2);
        let sh_k = ((diff_q as u16 * sh_op + 128) >> 8) as u8;
        let g = grain_row[i & (PT_GRAIN_SIZE - 1)];
        let bg_mod = g.saturating_sub(((g as u16 * sh_k as u16 + 128) >> 8) as u8);
        let a_sh = ((diff_q as u16 * shadow_rev as u16 + 128) >> 8) as u8;
        let alpha = alpha_base.max(a_sh);
        let aw = ((alpha as u16 * w_dk as u16 + 128) >> 8) as u8;
        let a_sub = alpha - aw;
        let d_pix = a_sub + w_dk;
        let k_bg = a_sub + w_bg;
        let k_back = ((bg_mod as u16 * k_bg as u16 + 64) >> 7) as u8;
        let or = pt_mix_ch_scalar(pr, br, d_pix, k_back) as u32;
        let og = pt_mix_ch_scalar(pg, bg, d_pix, k_back) as u32;
        let ob = pt_mix_ch_scalar(pb, bb, d_pix, k_back) as u32;
        dst[i] = BLACK | (or << 16) | (og << 8) | ob;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
#[inline]
unsafe fn pt_compose_row_cy0_arm_neon(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    w_pair_x: &[u16],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let p_dst = dst.as_mut_ptr();
        let p_pix = pix_rgba.as_ptr();
        let p_back = back_rgba.as_ptr();
        let p_grid = w_pair_x.as_ptr();
        let p_luma = luma_curr.as_ptr();
        let p_nb = nb_luma.as_ptr();
        let p_grain = grain_row.as_ptr();
        let goff: usize = 0;
        let cnt = chunks;
        let tmp: u32 = shadow_op as u32;
        asm!(
            "vdup.8 d30, {tmp}",
            "vmov.i8 d31, #0xff",
            "2:",
            "vld1.8 {{d0}}, [{luma}]!",
            "vld1.8 {{d1}}, [{nb}]!",
            "add {tmp}, {grain}, {goff}",
            "vld1.8 {{d4}}, [{tmp}]",
            "add {goff}, {goff}, #8",
            "and {goff}, {goff}, #56",
            "vqsub.u8 d2, d0, d1",
            "vld4.8 {{d16, d17, d18, d19}}, [{pix}]!",
            "vshr.u8 d3, d2, #2",
            "vld4.8 {{d20, d21, d22, d23}}, [{back}]!",
            "vqadd.u8 d2, d2, d3",
            "vld2.8 {{d6, d7}}, [{grid}]!",
            "vmull.u8 q0, d2, d30",
            "vmull.u8 q12, d2, d23",
            "vrshrn.i16 d3, q0, #8",
            "vrshrn.i16 d5, q12, #8",
            "vmull.u8 q0, d4, d3",
            "vmax.u8 d19, d19, d5",
            "vrshrn.i16 d5, q0, #8",
            "vmull.u8 q13, d19, d6",
            "vqsub.u8 d4, d4, d5",
            "vrshrn.i16 d3, q13, #8",
            "vsub.i8 d19, d19, d3",
            "vshll.u8 q12, d16, #8",
            "vadd.i8 d6, d19, d6",
            "vshll.u8 q13, d17, #8",
            "vadd.i8 d7, d19, d7",
            "vshll.u8 q14, d18, #8",
            "vmull.u8 q0, d4, d7",
            "vmlsl.u8 q12, d16, d6",
            "vmlsl.u8 q13, d17, d6",
            "vmlsl.u8 q14, d18, d6",
            "vrshrn.i16 d7, q0, #7",
            "vmlal.u8 q12, d20, d7",
            "vmlal.u8 q13, d21, d7",
            "vmlal.u8 q14, d22, d7",
            "vqrshrn.u16 d16, q12, #8",
            "vqrshrn.u16 d17, q13, #8",
            "vqrshrn.u16 d18, q14, #8",
            "vmov d19, d31",
            "vst4.8 {{d16, d17, d18, d19}}, [{dst}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dst = inout(reg) p_dst => _,
            pix = inout(reg) p_pix => _,
            back = inout(reg) p_back => _,
            grid = inout(reg) p_grid => _,
            luma = inout(reg) p_luma => _,
            nb = inout(reg) p_nb => _,
            grain = in(reg) p_grain,
            goff = inout(reg) goff => _,
            cnt = inout(reg) cnt => _,
            tmp = inout(reg) tmp => _,
            out("q0") _, out("q1") _, out("q2") _, out("q3") _,
            out("q8") _, out("q9") _, out("q10") _, out("q11") _,
            out("q12") _, out("q13") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let sh_op = shadow_op as u16;
    let mut i = done;
    while i < n {
        let [pb, pg, pr, alpha_base] = (*pix_rgba.get_unchecked(i)).to_le_bytes();
        let [bb, bg, br, shadow_rev] = (*back_rgba.get_unchecked(i)).to_le_bytes();
        let [w_dk, w_bg] = (*w_pair_x.get_unchecked(i)).to_le_bytes();
        let diff = (*luma_curr.get_unchecked(i)).saturating_sub(*nb_luma.get_unchecked(i));
        let diff_q = diff.saturating_add(diff >> 2);
        let sh_k = ((diff_q as u16 * sh_op + 128) >> 8) as u8;
        let g = *grain_row.get_unchecked(i & (PT_GRAIN_SIZE - 1));
        let bg_mod = g.saturating_sub(((g as u16 * sh_k as u16 + 128) >> 8) as u8);
        let a_sh = ((diff_q as u16 * shadow_rev as u16 + 128) >> 8) as u8;
        let alpha = alpha_base.max(a_sh);
        let aw = ((alpha as u16 * w_dk as u16 + 128) >> 8) as u8;
        let a_sub = alpha - aw;
        let d_pix = a_sub + w_dk;
        let k_bg = a_sub + w_bg;
        let k_back = ((bg_mod as u16 * k_bg as u16 + 64) >> 7) as u8;
        let or = pt_mix_ch_scalar(pr, br, d_pix, k_back) as u32;
        let og = pt_mix_ch_scalar(pg, bg, d_pix, k_back) as u32;
        let ob = pt_mix_ch_scalar(pb, bb, d_pix, k_back) as u32;
        *dst.get_unchecked_mut(i) = BLACK | (or << 16) | (og << 8) | ob;
        i += 1;
    }
}

/// Composes one Pixel Transparency output row on horizontal-gap rows (`gap_mix_y > 0`, ~40% of rows).
/// Hand-scheduled 8-wide ARMv7 NEON inline asm; scalar fallback is 100% bit-identical.
#[allow(clippy::too_many_arguments)]
#[inline]
fn pt_compose_row_cy(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    grid_pair: &[u16],
    gap_mix_x: &[u8],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
    gap_mix_y: u8,
    inv_cy: u8,
) {
    debug_assert_eq!(grain_row.len(), PT_GRAIN_SIZE);
    debug_assert_eq!(dst.len(), pix_rgba.len());
    debug_assert_eq!(dst.len(), back_rgba.len());
    debug_assert_eq!(dst.len(), grid_pair.len());
    debug_assert_eq!(dst.len(), gap_mix_x.len());
    debug_assert_eq!(dst.len(), luma_curr.len());
    debug_assert_eq!(dst.len(), nb_luma.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; all row slices share `dst.len()` and `grain_row.len() == 64`.
        unsafe {
            pt_compose_row_cy_arm_neon(dst, pix_rgba, back_rgba, grid_pair, gap_mix_x, luma_curr, nb_luma, grain_row, shadow_op, gap_mix_y, inv_cy);
        }
        return;
    }
    pt_compose_row_cy_scalar(dst, pix_rgba, back_rgba, grid_pair, gap_mix_x, luma_curr, nb_luma, grain_row, shadow_op, gap_mix_y, inv_cy);
}

#[allow(dead_code, clippy::too_many_arguments)]
#[inline]
fn pt_compose_row_cy_scalar(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    grid_pair: &[u16],
    gap_mix_x: &[u8],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
    gap_mix_y: u8,
    inv_cy: u8,
) {
    let sh_op = shadow_op as u16;
    let inv_c = inv_cy as u16;
    for i in 0..dst.len() {
        let [pb, pg, pr, alpha_base] = pix_rgba[i].to_le_bytes();
        let [bb, bg, br, shadow_rev] = back_rgba[i].to_le_bytes();
        let [grid_dk, grid_bg] = grid_pair[i].to_le_bytes();
        let diff = luma_curr[i].saturating_sub(nb_luma[i]);
        let diff_q = diff.saturating_add(diff >> 2);
        let sh_k = ((diff_q as u16 * sh_op + 128) >> 8) as u8;
        let g = grain_row[i & (PT_GRAIN_SIZE - 1)];
        let bg_mod = g.saturating_sub(((g as u16 * sh_k as u16 + 128) >> 8) as u8);
        let a_sh = ((diff_q as u16 * shadow_rev as u16 + 128) >> 8) as u8;
        let alpha = alpha_base.max(a_sh);
        let m = gap_mix_y + ((gap_mix_x[i] as u16 * inv_c + 128) >> 8) as u8;
        let w_dk = ((m as u16 * grid_dk as u16 + 128) >> 8) as u8;
        let w_bg = ((m as u16 * grid_bg as u16 + 128) >> 8) as u8;
        let aw = ((alpha as u16 * w_dk as u16 + 128) >> 8) as u8;
        let a_sub = alpha - aw;
        let d_pix = a_sub + w_dk;
        let k_bg = a_sub + w_bg;
        let k_back = ((bg_mod as u16 * k_bg as u16 + 64) >> 7) as u8;
        let or = pt_mix_ch_scalar(pr, br, d_pix, k_back) as u32;
        let og = pt_mix_ch_scalar(pg, bg, d_pix, k_back) as u32;
        let ob = pt_mix_ch_scalar(pb, bb, d_pix, k_back) as u32;
        dst[i] = BLACK | (or << 16) | (og << 8) | ob;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
#[inline]
unsafe fn pt_compose_row_cy_arm_neon(
    dst: &mut [u32],
    pix_rgba: &[u32],
    back_rgba: &[u32],
    grid_pair: &[u16],
    gap_mix_x: &[u8],
    luma_curr: &[u8],
    nb_luma: &[u8],
    grain_row: &[u8],
    shadow_op: u8,
    gap_mix_y: u8,
    inv_cy: u8,
) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 3;
    let done = chunks << 3;
    if chunks > 0 {
        let p_dst = dst.as_mut_ptr();
        let p_pix = pix_rgba.as_ptr();
        let p_back = back_rgba.as_ptr();
        let p_grid = grid_pair.as_ptr();
        let p_gapx = gap_mix_x.as_ptr();
        let p_luma = luma_curr.as_ptr();
        let p_nb = nb_luma.as_ptr();
        let p_grain = grain_row.as_ptr();
        let goff: usize = 0;
        let cnt = chunks;
        let tmp: u32 = (shadow_op as u32) | ((gap_mix_y as u32) << 8) | ((inv_cy as u32) << 16);
        asm!(
            "vdup.8 d30, {tmp}",
            "lsr {tmp}, {tmp}, #8",
            "vdup.8 d8, {tmp}",
            "lsr {tmp}, {tmp}, #8",
            "vdup.8 d9, {tmp}",
            "vmov.i8 d31, #0xff",
            "2:",
            "vld1.8 {{d0}}, [{luma}]!",
            "vld1.8 {{d1}}, [{nb}]!",
            "add {tmp}, {grain}, {goff}",
            "vld1.8 {{d4}}, [{tmp}]",
            "add {goff}, {goff}, #8",
            "and {goff}, {goff}, #56",
            "vqsub.u8 d2, d0, d1",
            "vld4.8 {{d16, d17, d18, d19}}, [{pix}]!",
            "vshr.u8 d3, d2, #2",
            "vld4.8 {{d20, d21, d22, d23}}, [{back}]!",
            "vqadd.u8 d2, d2, d3",
            "vld2.8 {{d6, d7}}, [{grid}]!",
            "vld1.8 {{d5}}, [{gapx}]!",
            "vmull.u8 q0, d2, d30",
            "vmull.u8 q12, d2, d23",
            "vmull.u8 q14, d5, d9",
            "vrshrn.i16 d3, q0, #8",
            "vrshrn.i16 d5, q12, #8",
            "vrshrn.i16 d0, q14, #8",
            "vmull.u8 q12, d4, d3",
            "vmax.u8 d19, d19, d5",
            "vadd.i8 d0, d0, d8",
            "vmull.u8 q13, d0, d6",
            "vmull.u8 q14, d0, d7",
            "vrshrn.i16 d5, q12, #8",
            "vrshrn.i16 d6, q13, #8",
            "vrshrn.i16 d7, q14, #8",
            "vqsub.u8 d4, d4, d5",
            "vmull.u8 q13, d19, d6",
            "vshll.u8 q12, d16, #8",
            "vshll.u8 q14, d18, #8",
            "vrshrn.i16 d3, q13, #8",
            "vsub.i8 d19, d19, d3",
            "vshll.u8 q13, d17, #8",
            "vadd.i8 d6, d19, d6",
            "vadd.i8 d7, d19, d7",
            "vmull.u8 q0, d4, d7",
            "vmlsl.u8 q12, d16, d6",
            "vmlsl.u8 q13, d17, d6",
            "vmlsl.u8 q14, d18, d6",
            "vrshrn.i16 d7, q0, #7",
            "vmlal.u8 q12, d20, d7",
            "vmlal.u8 q13, d21, d7",
            "vmlal.u8 q14, d22, d7",
            "vqrshrn.u16 d16, q12, #8",
            "vqrshrn.u16 d17, q13, #8",
            "vqrshrn.u16 d18, q14, #8",
            "vmov d19, d31",
            "vst4.8 {{d16, d17, d18, d19}}, [{dst}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dst = inout(reg) p_dst => _,
            pix = inout(reg) p_pix => _,
            back = inout(reg) p_back => _,
            grid = inout(reg) p_grid => _,
            gapx = inout(reg) p_gapx => _,
            luma = inout(reg) p_luma => _,
            nb = inout(reg) p_nb => _,
            grain = in(reg) p_grain,
            goff = inout(reg) goff => _,
            cnt = inout(reg) cnt => _,
            tmp = inout(reg) tmp => _,
            out("q0") _, out("q1") _, out("q2") _, out("q3") _,
            out("q4") _,
            out("q8") _, out("q9") _, out("q10") _, out("q11") _,
            out("q12") _, out("q13") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let sh_op = shadow_op as u16;
    let inv_c = inv_cy as u16;
    let mut i = done;
    while i < n {
        let [pb, pg, pr, alpha_base] = (*pix_rgba.get_unchecked(i)).to_le_bytes();
        let [bb, bg, br, shadow_rev] = (*back_rgba.get_unchecked(i)).to_le_bytes();
        let [grid_dk, grid_bg] = (*grid_pair.get_unchecked(i)).to_le_bytes();
        let diff = (*luma_curr.get_unchecked(i)).saturating_sub(*nb_luma.get_unchecked(i));
        let diff_q = diff.saturating_add(diff >> 2);
        let sh_k = ((diff_q as u16 * sh_op + 128) >> 8) as u8;
        let g = *grain_row.get_unchecked(i & (PT_GRAIN_SIZE - 1));
        let bg_mod = g.saturating_sub(((g as u16 * sh_k as u16 + 128) >> 8) as u8);
        let a_sh = ((diff_q as u16 * shadow_rev as u16 + 128) >> 8) as u8;
        let alpha = alpha_base.max(a_sh);
        let m = gap_mix_y + ((*gap_mix_x.get_unchecked(i) as u16 * inv_c + 128) >> 8) as u8;
        let w_dk = ((m as u16 * grid_dk as u16 + 128) >> 8) as u8;
        let w_bg = ((m as u16 * grid_bg as u16 + 128) >> 8) as u8;
        let aw = ((alpha as u16 * w_dk as u16 + 128) >> 8) as u8;
        let a_sub = alpha - aw;
        let d_pix = a_sub + w_dk;
        let k_bg = a_sub + w_bg;
        let k_back = ((bg_mod as u16 * k_bg as u16 + 64) >> 7) as u8;
        let or = pt_mix_ch_scalar(pr, br, d_pix, k_back) as u32;
        let og = pt_mix_ch_scalar(pg, bg, d_pix, k_back) as u32;
        let ob = pt_mix_ch_scalar(pb, bb, d_pix, k_back) as u32;
        *dst.get_unchecked_mut(i) = BLACK | (or << 16) | (og << 8) | ob;
        i += 1;
    }
}

#[inline(always)]
fn scale_px_q8(px: u32, gain: u32) -> u32 {
    let r = ((((px >> 16) & 0xff) * gain + 128) >> 8).min(255);
    let g = ((((px >> 8) & 0xff) * gain + 128) >> 8).min(255);
    let b = (((px & 0xff) * gain + 128) >> 8).min(255);
    BLACK | (r << 16) | (g << 8) | b
}

/// Applies the recessed-bezel edge shadow across a full top/bottom perimeter row (`bezel_y < 255`).
#[inline]
fn apply_bezel_full_row(dst: &mut [u32], bezel_x: &[u8], bezel_y: u8, bezel_shadow_q8: u32) {
    let by = bezel_y as u32;
    for (px, &bx) in dst.iter_mut().zip(bezel_x) {
        let edge = (bx as u32 * by + 128) >> 8;
        let gain = (256 - bezel_shadow_q8) + ((bezel_shadow_q8 * edge + 128) >> 8);
        *px = scale_px_q8(*px, gain);
    }
}

/// Applies the recessed-bezel edge shadow only to the outer left/right columns of an interior row (`bezel_y == 255`).
#[inline]
fn apply_bezel_edges(dst: &mut [u32], bezel_x: &[u8], strip_x: usize, rw: usize, edge_cols: usize, bezel_shadow_q8: u32) {
    let strip_len = dst.len();
    // Left border columns within this strip.
    if strip_x < edge_cols {
        let left_end = (edge_cols - strip_x).min(strip_len);
        for i in 0..left_end {
            let edge = bezel_x[i] as u32;
            let gain = (256 - bezel_shadow_q8) + ((bezel_shadow_q8 * edge + 128) >> 8);
            dst[i] = scale_px_q8(dst[i], gain);
        }
    }
    // Right border columns within this strip.
    let right_start_global = rw.saturating_sub(edge_cols);
    let strip_end = strip_x + strip_len;
    if strip_end > right_start_global {
        let local_start = right_start_global.saturating_sub(strip_x);
        for i in local_start..strip_len {
            let edge = bezel_x[i] as u32;
            if edge < 255 {
                let gain = (256 - bezel_shadow_q8) + ((bezel_shadow_q8 * edge + 128) >> 8);
                dst[i] = scale_px_q8(dst[i], gain);
            }
        }
    }
}

/// Self-check proving bit-identical parity between ARMv7 NEON inline-asm kernels and scalar references.
/// Runs both in host unit tests and on real ARMv7 hardware (`pocket-mini bench --video` / `--core`).
pub fn verify_neon_parity() -> Result<(), String> {
    let len = 73usize; // non-multiple of 8 and 4 to exercise both NEON main loop and scalar tail
    let mut rgb565_bytes = Vec::with_capacity(len * 2);
    for i in 0..len {
        let p = ((i as u16).wrapping_mul(1031) ^ 0x5a3c).wrapping_add(i as u16 * 17);
        rgb565_bytes.extend_from_slice(&p.to_le_bytes());
    }
    let mut xrgb_fast = vec![0u32; len];
    let mut xrgb_ref = vec![0u32; len];
    decode_rgb565_row_xrgb8888(&rgb565_bytes, &mut xrgb_fast);
    decode_rgb565_row_xrgb8888_scalar(&rgb565_bytes, &mut xrgb_ref);
    if xrgb_fast != xrgb_ref {
        return Err("decode_rgb565_row_xrgb8888 mismatch".into());
    }

    let (mut r0, mut g0, mut b0, mut l0, mut s0) = (vec![0u8; len], vec![0u8; len], vec![0u8; len], vec![0u8; len], vec![0u8; len]);
    let (mut r1, mut g1, mut b1, mut l1, mut s1) = (vec![0u8; len], vec![0u8; len], vec![0u8; len], vec![0u8; len], vec![0u8; len]);
    decode_rgb565_planar_luma_sat(&rgb565_bytes, &mut r0, &mut g0, &mut b0, &mut l0, &mut s0);
    decode_rgb565_planar_luma_sat_scalar(&rgb565_bytes, &mut r1, &mut g1, &mut b1, &mut l1, &mut s1);
    if (r0 != r1) || (g0 != g1) || (b0 != b1) || (l0 != l1) || (s0 != s1) {
        return Err("decode_rgb565_planar_luma_sat mismatch".into());
    }

    let mut gr0 = r0.clone();
    let mut gg0 = g0.clone();
    let mut gb0 = b0.clone();
    let mut gr1 = r1.clone();
    let mut gg1 = g1.clone();
    let mut gb1 = b1.clone();
    apply_gba_planar(&mut gr0, &mut gg0, &mut gb0);
    apply_gba_planar_scalar(gba_colour_lut(), &mut gr1, &mut gg1, &mut gb1);
    if (gr0 != gr1) || (gg0 != gg1) || (gb0 != gb1) {
        return Err("apply_gba_planar mismatch".into());
    }

    let (mut mr0, mut mg0, mut mb0) = (r0.clone(), g0.clone(), b0.clone());
    let (mut mr1, mut mg1, mut mb1) = (r1.clone(), g1.clone(), b1.clone());
    apply_gba_planar_mixed(&mut mr0, &mut mg0, &mut mb0, 90);
    apply_gba_planar_mixed_scalar(gba_colour_lut(), &mut mr1, &mut mg1, &mut mb1, 90);
    if (mr0 != mr1) || (mg0 != mg1) || (mb0 != mb1) {
        return Err("apply_gba_planar_mixed mismatch".into());
    }

    let pt = build_pt_plan(73, 16, 73, 16, PtProfile::Gbc, PtStrength::Authentic);
    let sat_w: Vec<u8> = (0..len).map(|i| ((i * 19) % 206) as u8).collect();
    let alpha_base: Vec<u8> = l0.iter().map(|&l| pt.alpha_luma[l as usize]).collect();
    let shadow_rev: Vec<u8> = l0.iter().map(|&l| pt.shadow_rev[l as usize]).collect();
    let mut pix0 = vec![0u32; len];
    let mut back0 = vec![0u32; len];
    let mut pix1 = vec![0u32; len];
    let mut back1 = vec![0u32; len];
    for sb in [243u8, 230, 218] {
        pack_pt_source_row(&mut pix0, &mut back0, &gr0, &gg0, &gb0, &sat_w, &alpha_base, &shadow_rev, pt.tint_rgb, sb);
        pack_pt_source_row_scalar(&mut pix1, &mut back1, &gr0, &gg0, &gb0, &sat_w, &alpha_base, &shadow_rev, pt.tint_rgb, sb);
        if pix0 != pix1 || back0 != back1 {
            return Err(format!("pack_pt_source_row mismatch for sat_backing_q8={sb}"));
        }
    }

    let grid_pair: Vec<u16> = l0.iter().map(|&l| u16::from_le_bytes([pt.grid_dk[l as usize], pt.grid_bg[l as usize]])).collect();
    for k in [2u8, 3, 4] {
        let mut e32_0 = vec![0u32; len * k as usize];
        let mut e32_1 = vec![0u32; len * k as usize];
        expand_u32_int(&pix0, &mut e32_0, k);
        expand_u32_int_scalar(&pix0, &mut e32_1, k);
        if e32_0 != e32_1 {
            return Err(format!("expand_u32_int mismatch for k={k}"));
        }
        let mut e16_0 = vec![0u16; len * k as usize];
        let mut e16_1 = vec![0u16; len * k as usize];
        expand_u16_int(&grid_pair, &mut e16_0, k);
        expand_u16_int_scalar(&grid_pair, &mut e16_1, k);
        if e16_0 != e16_1 {
            return Err(format!("expand_u16_int mismatch for k={k}"));
        }
        let mut e8_0 = vec![0u8; len * k as usize];
        let mut e8_1 = vec![0u8; len * k as usize];
        expand_u8_int(&r0, &mut e8_0, k);
        expand_u8_int_scalar(&r0, &mut e8_1, k);
        if e8_0 != e8_1 {
            return Err(format!("expand_u8_int mismatch for k={k}"));
        }
    }

    let gap_mix_x: Vec<u8> = (0..len).map(|i| if i % 3 == 0 { 64 } else { 0 }).collect();
    let mut wp0 = vec![0u16; len];
    let mut wp1 = vec![0u16; len];
    mul_grid_pair_q8(&mut wp0, &grid_pair, &gap_mix_x);
    mul_grid_pair_q8_scalar(&mut wp1, &grid_pair, &gap_mix_x);
    if wp0 != wp1 {
        return Err("mul_grid_pair_q8 mismatch".into());
    }

    let grain_row = &pt.grain_q7[0..PT_GRAIN_SIZE];
    let nb_luma: Vec<u8> = (0..len).map(|i| l0[i.saturating_sub(2)]).collect();
    let mut out0 = vec![0u32; len];
    let mut out1 = vec![0u32; len];
    pt_compose_row_cy0(&mut out0, &pix0, &back0, &wp0, &l0, &nb_luma, grain_row, 123);
    pt_compose_row_cy0_scalar(&mut out1, &pix0, &back0, &wp0, &l0, &nb_luma, grain_row, 123);
    if out0 != out1 {
        return Err("pt_compose_row_cy0 mismatch".into());
    }

    pt_compose_row_cy(&mut out0, &pix0, &back0, &grid_pair, &gap_mix_x, &l0, &nb_luma, grain_row, 123, 56, 127);
    pt_compose_row_cy_scalar(&mut out1, &pix0, &back0, &grid_pair, &gap_mix_x, &l0, &nb_luma, grain_row, 123, 56, 127);
    if out0 != out1 {
        return Err("pt_compose_row_cy mismatch".into());
    }

    // Also check Sharp/LCD/Scanline row kernels.
    blend_rows_u8(&mut out0, &xrgb_fast, &pix0, 173);
    blend_rows_u8_scalar(&mut out1, &xrgb_fast, &pix0, 173);
    if out0 != out1 {
        return Err("blend_rows_u8 mismatch".into());
    }
    scale_row_rgb(&mut out0, &xrgb_fast, 134, 128, 119);
    scale_row_rgb_scalar(&mut out1, &xrgb_fast, 134, 128, 119);
    if out0 != out1 {
        return Err("scale_row_rgb mismatch".into());
    }
    blend_and_scale_rows_rgb(&mut out0, &xrgb_fast, &pix0, 173, 134, 128, 119);
    blend_and_scale_rows_rgb_scalar(&mut out1, &xrgb_fast, &pix0, 173, 134, 128, 119);
    if out0 != out1 {
        return Err("blend_and_scale_rows_rgb mismatch".into());
    }
    Ok(())
}

/// Blends two XRGB8888 pixels with weight `w` in `1..=255` (`((a * (256 - w) + b * w + 128) >> 8)` per channel).
#[inline(always)]
fn blend_px_u8(a: u32, b: u32, w: u16) -> u32 {
    let w0 = 256 - w;
    let r = ((((a >> 16) & 0xff) as u16 * w0 + ((b >> 16) & 0xff) as u16 * w + 128) >> 8) as u32;
    let g = ((((a >> 8) & 0xff) as u16 * w0 + ((b >> 8) & 0xff) as u16 * w + 128) >> 8) as u32;
    let bl = (((a & 0xff) as u16 * w0 + (b & 0xff) as u16 * w + 128) >> 8) as u32;
    BLACK | (r << 16) | (g << 8) | bl
}

/// Scales one XRGB8888 pixel uniformly by `gain` (`128 == 1.0`, saturating at 255).
#[inline(always)]
fn scale_px_uniform(px: u32, gain: u8) -> u32 {
    scale_px_rgb(px, gain, gain, gain)
}

/// Scales one XRGB8888 pixel with per-channel fixed-point gains (`128 == 1.0`, saturating at 255).
#[inline(always)]
fn scale_px_rgb(px: u32, gr: u8, gg: u8, gb: u8) -> u32 {
    let r = ((((px >> 16) & 0xff) * gr as u32 + 64) >> 7).min(255);
    let g = ((((px >> 8) & 0xff) * gg as u32 + 64) >> 7).min(255);
    let b = (((px & 0xff) * gb as u32 + 64) >> 7).min(255);
    BLACK | (r << 16) | (g << 8) | b
}

/// Blends two rows of XRGB8888 pixels into `dst` with weight `w` (`1..=255`).
/// Uses ARMv7 NEON inline assembly on NEON-capable ARMv7 Linux handhelds, with a bit-identical scalar fallback.
#[inline]
fn blend_rows_u8(dst: &mut [u32], row0: &[u32], row1: &[u32], w: u16) {
    debug_assert_eq!(dst.len(), row0.len());
    debug_assert_eq!(dst.len(), row1.len());
    debug_assert!((1..=255).contains(&w));
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; all three slices have identical length.
        unsafe { blend_rows_u8_arm_neon(dst, row0, row1, w as u8) };
        return;
    }
    blend_rows_u8_scalar(dst, row0, row1, w);
}

#[allow(dead_code)]
#[inline]
fn blend_rows_u8_scalar(dst: &mut [u32], row0: &[u32], row1: &[u32], w: u16) {
    for ((d, &a), &b) in dst.iter_mut().zip(row0).zip(row1) {
        *d = blend_px_u8(a, b, w);
    }
}

/// Scales a row of XRGB8888 pixels by fixed-point RGB gains (`128 == 1.0`, saturating at 255).
/// Uses ARMv7 NEON inline assembly on NEON-capable ARMv7 Linux handhelds, with a bit-identical scalar fallback.
#[inline]
fn scale_row_rgb(dst: &mut [u32], src: &[u32], gr: u8, gg: u8, gb: u8) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; slices have identical length.
        unsafe { scale_row_rgb_arm_neon(dst, src, gr, gg, gb) };
        return;
    }
    scale_row_rgb_scalar(dst, src, gr, gg, gb);
}

#[allow(dead_code)]
#[inline]
fn scale_row_rgb_scalar(dst: &mut [u32], src: &[u32], gr: u8, gg: u8, gb: u8) {
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = scale_px_rgb(s, gr, gg, gb);
    }
}

/// Fused vertical blend + per-channel RGB gain in one pass (`w` in `1..=255`, gains `128 == 1.0`).
#[inline]
fn blend_and_scale_rows_rgb(dst: &mut [u32], row0: &[u32], row1: &[u32], w: u16, gr: u8, gg: u8, gb: u8) {
    debug_assert_eq!(dst.len(), row0.len());
    debug_assert_eq!(dst.len(), row1.len());
    debug_assert!((1..=255).contains(&w));
    #[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
    if has_arm_neon() {
        // SAFETY: runtime HWCAP_NEON verified; all three slices have identical length.
        unsafe { blend_and_scale_rows_rgb_arm_neon(dst, row0, row1, w as u8, gr, gg, gb) };
        return;
    }
    blend_and_scale_rows_rgb_scalar(dst, row0, row1, w, gr, gg, gb);
}

#[allow(dead_code)]
#[inline]
fn blend_and_scale_rows_rgb_scalar(dst: &mut [u32], row0: &[u32], row1: &[u32], w: u16, gr: u8, gg: u8, gb: u8) {
    for ((d, &a), &b) in dst.iter_mut().zip(row0).zip(row1) {
        *d = scale_px_rgb(blend_px_u8(a, b, w), gr, gg, gb);
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn blend_rows_u8_arm_neon(dst: &mut [u32], row0: &[u32], row1: &[u32], w: u8) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 2;
    let done = chunks << 2;
    if chunks > 0 {
        let dptr = dst.as_mut_ptr();
        let p0 = row0.as_ptr();
        let p1 = row1.as_ptr();
        let cnt = chunks;
        let w0: u32 = 256u32 - w as u32;
        let w1: u32 = w as u32;
        asm!(
            "vdup.8 d28, {w0}",
            "vdup.8 d29, {w1}",
            "vmov.i32 q15, #0xff000000",
            "2:",
            "vld1.8 {{d0, d1}}, [{p0}]!",
            "vld1.8 {{d2, d3}}, [{p1}]!",
            "vmull.u8 q8, d0, d28",
            "vmull.u8 q9, d1, d28",
            "vmlal.u8 q8, d2, d29",
            "vmlal.u8 q9, d3, d29",
            "vrshrn.i16 d0, q8, #8",
            "vrshrn.i16 d1, q9, #8",
            "vorr q0, q0, q15",
            "vst1.8 {{d0, d1}}, [{dptr}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dptr = inout(reg) dptr => _,
            p0 = inout(reg) p0 => _,
            p1 = inout(reg) p1 => _,
            cnt = inout(reg) cnt => _,
            w0 = in(reg) w0,
            w1 = in(reg) w1,
            out("q0") _, out("q1") _, out("q8") _, out("q9") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        *dst.get_unchecked_mut(i) = blend_px_u8(*row0.get_unchecked(i), *row1.get_unchecked(i), w as u16);
        i += 1;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn scale_row_rgb_arm_neon(dst: &mut [u32], src: &[u32], gr: u8, gg: u8, gb: u8) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 2;
    let done = chunks << 2;
    if chunks > 0 {
        let g_arr: [u8; 8] = [gb, gg, gr, GAIN_ONE, gb, gg, gr, GAIN_ONE];
        let dptr = dst.as_mut_ptr();
        let sptr = src.as_ptr();
        let gptr = g_arr.as_ptr();
        let cnt = chunks;
        asm!(
            "vld1.8 {{d28}}, [{gptr}]",
            "vmov.i32 q15, #0xff000000",
            "2:",
            "vld1.8 {{d0, d1}}, [{sptr}]!",
            "vmull.u8 q8, d0, d28",
            "vmull.u8 q9, d1, d28",
            "vqrshrn.u16 d0, q8, #7",
            "vqrshrn.u16 d1, q9, #7",
            "vorr q0, q0, q15",
            "vst1.8 {{d0, d1}}, [{dptr}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dptr = inout(reg) dptr => _,
            sptr = inout(reg) sptr => _,
            gptr = in(reg) gptr,
            cnt = inout(reg) cnt => _,
            out("q0") _, out("q8") _, out("q9") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        *dst.get_unchecked_mut(i) = scale_px_rgb(*src.get_unchecked(i), gr, gg, gb);
        i += 1;
    }
}

#[cfg(all(target_arch = "arm", target_endian = "little", target_os = "linux"))]
#[inline]
unsafe fn blend_and_scale_rows_rgb_arm_neon(
    dst: &mut [u32],
    row0: &[u32],
    row1: &[u32],
    w: u8,
    gr: u8,
    gg: u8,
    gb: u8,
) {
    use core::arch::asm;
    let n = dst.len();
    let chunks = n >> 2;
    let done = chunks << 2;
    if chunks > 0 {
        let g_arr: [u8; 8] = [gb, gg, gr, GAIN_ONE, gb, gg, gr, GAIN_ONE];
        let dptr = dst.as_mut_ptr();
        let p0 = row0.as_ptr();
        let p1 = row1.as_ptr();
        let gptr = g_arr.as_ptr();
        let cnt = chunks;
        let w0: u32 = 256u32 - w as u32;
        let w1: u32 = w as u32;
        asm!(
            "vdup.8 d28, {w0}",
            "vdup.8 d29, {w1}",
            "vld1.8 {{d30}}, [{gptr}]",
            "vmov.i32 q10, #0xff000000",
            "2:",
            "vld1.8 {{d0, d1}}, [{p0}]!",
            "vld1.8 {{d2, d3}}, [{p1}]!",
            "vmull.u8 q8, d0, d28",
            "vmull.u8 q9, d1, d28",
            "vmlal.u8 q8, d2, d29",
            "vmlal.u8 q9, d3, d29",
            "vrshrn.i16 d0, q8, #8",
            "vrshrn.i16 d1, q9, #8",
            "vmull.u8 q8, d0, d30",
            "vmull.u8 q9, d1, d30",
            "vqrshrn.u16 d0, q8, #7",
            "vqrshrn.u16 d1, q9, #7",
            "vorr q0, q0, q10",
            "vst1.8 {{d0, d1}}, [{dptr}]!",
            "subs {cnt}, {cnt}, #1",
            "bne 2b",
            dptr = inout(reg) dptr => _,
            p0 = inout(reg) p0 => _,
            p1 = inout(reg) p1 => _,
            gptr = in(reg) gptr,
            cnt = inout(reg) cnt => _,
            w0 = in(reg) w0,
            w1 = in(reg) w1,
            out("q0") _, out("q1") _, out("q8") _, out("q9") _,
            out("q10") _, out("q14") _, out("q15") _,
            options(nostack),
        );
    }
    let mut i = done;
    while i < n {
        let b = blend_px_u8(*row0.get_unchecked(i), *row1.get_unchecked(i), w as u16);
        *dst.get_unchecked_mut(i) = scale_px_rgb(b, gr, gg, gb);
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
        (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
    }

    fn pack_rgb1555(r: u8, g: u8, b: u8) -> u16 {
        (((r as u16) >> 3) << 10) | (((g as u16) >> 3) << 5) | ((b as u16) >> 3)
    }

    fn encode_frame(w: usize, h: usize, pitch: usize, fmt: PixelFormat, f: impl Fn(usize, usize) -> (u8, u8, u8)) -> Vec<u8> {
        let mut buf = vec![0xA5u8; h * pitch];
        for y in 0..h {
            let row = &mut buf[y * pitch..y * pitch + pitch];
            for x in 0..w {
                let (r, g, b) = f(x, y);
                match fmt {
                    PixelFormat::Rgb565 => {
                        let bytes = pack_rgb565(r, g, b).to_le_bytes();
                        row[x * 2] = bytes[0];
                        row[x * 2 + 1] = bytes[1];
                    }
                    PixelFormat::Rgb1555 => {
                        let bytes = pack_rgb1555(r, g, b).to_le_bytes();
                        row[x * 2] = bytes[0];
                        row[x * 2 + 1] = bytes[1];
                    }
                    PixelFormat::Xrgb8888 => {
                        let off = x * 4;
                        row[off] = b;
                        row[off + 1] = g;
                        row[off + 2] = r;
                        row[off + 3] = 0x12; // arbitrary X byte; must become 0xff on output
                    }
                }
            }
        }
        buf
    }

    fn rgb_of(px: u32) -> (u8, u8, u8) {
        (((px >> 16) & 0xff) as u8, ((px >> 8) & 0xff) as u8, (px & 0xff) as u8)
    }

    #[test]
    fn all_three_pixel_formats_and_padded_pitch_decode_exact_colours() {
        let samples = [
            (0u8, 0u8, 0u8),
            (255, 255, 255),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (132, 198, 66),
        ];
        for fmt in [PixelFormat::Rgb565, PixelFormat::Xrgb8888, PixelFormat::Rgb1555] {
            let w = samples.len();
            let h = 2;
            // Extra 19 bytes of sentinel padding per row beyond w * bpp.
            let pitch = w * fmt.bytes_per_pixel() + 19;
            let src = encode_frame(w, h, pitch, fmt, |x, y| if y == 0 { samples[x] } else { samples[w - 1 - x] });
            let plan = BlitPlan::prepare(w as u32, h as u32, 0.0, w as u32, h as u32, ScaleMode::Integer, CoreLook::Clean, false);
            assert_eq!(plan.rect(), Rect { x: 0, y: 0, w: w as u32, h: h as u32 });
            let mut dst = vec![0u32; w * h];
            plan.blit_to_xrgb8888(&src, pitch, fmt, &mut dst, w);

            for y in 0..h {
                for x in 0..w {
                    let got = dst[y * w + x];
                    assert_eq!(got >> 24, 0xff, "{fmt:?} ({x},{y}) must set opaque alpha");
                    let (er, eg, eb) = if y == 0 { samples[x] } else { samples[w - 1 - x] };
                    let (gr, gg, gb) = rgb_of(got);
                    let tol = match fmt {
                        PixelFormat::Xrgb8888 => 0,
                        PixelFormat::Rgb565 | PixelFormat::Rgb1555 => 8,
                    };
                    assert!(gr.abs_diff(er) <= tol && gg.abs_diff(eg) <= tol && gb.abs_diff(eb) <= tol,
                        "{fmt:?} ({x},{y}): got ({gr},{gg},{gb}), expected ({er},{eg},{eb})");
                }
            }
        }
    }

    #[test]
    fn scale_modes_compute_exact_rects_on_750x560_and_640x480_and_clear_borders() {
        // GBA 240x160 (3:2) on 750x560
        let gba_aspect_750 = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::Clean, false);
        assert_eq!(gba_aspect_750.rect(), Rect { x: 0, y: 30, w: 750, h: 500 });
        let gba_int_750 = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Integer, CoreLook::Clean, false);
        assert_eq!(gba_int_750.rect(), Rect { x: 15, y: 40, w: 720, h: 480 });
        let gba_full_750 = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Full, CoreLook::Clean, false);
        assert_eq!(gba_full_750.rect(), Rect { x: 0, y: 0, w: 750, h: 560 });

        // GBA 240x160 (3:2) on 640x480
        let gba_aspect_640 = BlitPlan::prepare(240, 160, 1.5, 640, 480, ScaleMode::Aspect, CoreLook::Clean, false);
        assert_eq!(gba_aspect_640.rect(), Rect { x: 0, y: 26, w: 640, h: 427 });
        let gba_int_640 = BlitPlan::prepare(240, 160, 1.5, 640, 480, ScaleMode::Integer, CoreLook::Clean, false);
        assert_eq!(gba_int_640.rect(), Rect { x: 80, y: 80, w: 480, h: 320 });

        // GB 160x144 (10:9) on 750x560 and 640x480
        let gb_750 = BlitPlan::prepare(160, 144, 10.0 / 9.0, 750, 560, ScaleMode::Aspect, CoreLook::Lcd, false);
        assert_eq!(gb_750.rect(), Rect { x: 64, y: 0, w: 622, h: 560 });
        let gb_640 = BlitPlan::prepare(160, 144, 10.0 / 9.0, 640, 480, ScaleMode::Aspect, CoreLook::Lcd, false);
        assert_eq!(gb_640.rect(), Rect { x: 53, y: 0, w: 533, h: 480 });

        // SNES 256x224 (4:3) on 750x560 and 640x480
        let snes_750 = BlitPlan::prepare(256, 224, 4.0 / 3.0, 750, 560, ScaleMode::Aspect, CoreLook::Scanlines, false);
        assert_eq!(snes_750.rect(), Rect { x: 1, y: 0, w: 747, h: 560 });
        let snes_640 = BlitPlan::prepare(256, 224, 4.0 / 3.0, 640, 480, ScaleMode::Aspect, CoreLook::Scanlines, false);
        assert_eq!(snes_640.rect(), Rect { x: 0, y: 0, w: 640, h: 480 });

        // Border clearing writes BLACK outside rect and preserves inside until blit overwrites it.
        let mut dst = vec![0xff12_3456u32; 750 * 560];
        gba_int_750.clear_borders(&mut dst, 750);
        assert_eq!(dst[0], BLACK, "top-left border cleared");
        assert_eq!(dst[40 * 750 + 14], BLACK, "left pillarbox cleared");
        assert_eq!(dst[40 * 750 + 735], BLACK, "right pillarbox cleared");
        assert_eq!(dst[520 * 750 + 100], BLACK, "bottom border cleared");
        assert_eq!(dst[40 * 750 + 15], 0xff12_3456, "inside rect left untouched by clear_borders");

        // Blitting writes inside rect and does not clobber already-cleared borders.
        let src = encode_frame(240, 160, 240 * 2, PixelFormat::Rgb565, |_, _| (255, 128, 0));
        gba_int_750.blit_to_xrgb8888(&src, 240 * 2, PixelFormat::Rgb565, &mut dst, 750);
        assert_eq!(dst[40 * 750 + 14], BLACK);
        assert_eq!(dst[40 * 750 + 735], BLACK);
        assert_ne!(dst[40 * 750 + 15], BLACK);
        assert_ne!(dst[519 * 750 + 734], BLACK);
    }

    #[test]
    fn sharp_is_nearest_at_integer_scale_and_blends_only_boundary_pixels_at_fractional_scale() {
        // Integer 3x: alternating black/white columns must stay 100% pure black or white (no intermediate greys).
        let src = encode_frame(8, 4, 8 * 2, PixelFormat::Rgb565, |x, _| {
            if x % 2 == 0 { (0, 0, 0) } else { (255, 255, 255) }
        });
        let int_plan = BlitPlan::prepare(8, 4, 0.0, 24, 12, ScaleMode::Integer, CoreLook::Sharp, false);
        let mut int_dst = vec![0u32; 24 * 12];
        int_plan.blit_to_xrgb8888(&src, 8 * 2, PixelFormat::Rgb565, &mut int_dst, 24);
        for &px in &int_dst {
            assert!(px == 0xff00_0000 || px == 0xffff_ffff, "integer Sharp must not blur, got {px:#x}");
        }

        // Fractional 3.125x (GBA 240->750): texel interiors stay pure, edges get balanced intermediate weights.
        let gba_src = encode_frame(240, 160, 240 * 2, PixelFormat::Rgb565, |x, _| {
            if x % 2 == 0 { (0, 0, 0) } else { (255, 255, 255) }
        });
        let frac_plan = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::Sharp, false);
        let mut frac_dst = vec![BLACK; 750 * 560];
        frac_plan.blit_to_xrgb8888(&gba_src, 240 * 2, PixelFormat::Rgb565, &mut frac_dst, 750);
        let row = &frac_dst[30 * 750..30 * 750 + 750];
        let pure_white = row.iter().filter(|&&p| p == 0xffff_ffff).count();
        let pure_black = row.iter().filter(|&&p| p == 0xff00_0000).count();
        let blended = 750 - pure_white - pure_black;
        assert!(pure_white > 200 && pure_black > 200, "interiors must stay razor sharp: w={pure_white} b={pure_black}");
        assert!(blended > 50 && blended < 350, "only fractional boundary pixels should blend: blended={blended}");
    }

    #[test]
    fn lcd_grid_is_visible_bright_and_moire_free_on_both_panel_sizes() {
        for (src_w, src_h, aspect, dst_w, dst_h) in [
            (240u32, 160u32, 1.5f32, 750u32, 560u32),
            (240, 160, 1.5, 640, 480),
            (160, 144, 10.0 / 9.0, 750, 560),
            (160, 144, 10.0 / 9.0, 640, 480),
        ] {
            let src = encode_frame(src_w as usize, src_h as usize, src_w as usize * 2, PixelFormat::Rgb565, |_, _| {
                (180, 180, 180)
            });
            let plan = BlitPlan::prepare(src_w, src_h, aspect, dst_w, dst_h, ScaleMode::Aspect, CoreLook::Lcd, false);
            let mut dst = vec![BLACK; (dst_w * dst_h) as usize];
            plan.blit_to_xrgb8888(&src, src_w as usize * 2, PixelFormat::Rgb565, &mut dst, dst_w as usize);
            let r = plan.rect();
            // Pick an interior (non-gap) row and compute full 2D mean brightness across the picture.
            let mut sum_2d = 0u64;
            let mut count_2d = 0u64;
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    sum_2d += rgb_of(dst[y as usize * dst_w as usize + x as usize]).1 as u64;
                    count_2d += 1;
                }
            }
            let mean_2d = sum_2d as f32 / count_2d as f32;
            assert!(mean_2d > 158.0 && mean_2d < 190.0, "LCD grid must preserve 2D brightness on {dst_w}x{dst_h}: mean={mean_2d}");

            let sample_y = (r.y + r.h / 2 + 1) as usize;
            let row: Vec<u8> = (r.x..r.x + r.w).map(|x| rgb_of(dst[sample_y * dst_w as usize + x as usize]).1).collect();
            let min_v = *row.iter().min().unwrap();
            let max_v = *row.iter().max().unwrap();
            let mean_row = row.iter().map(|&v| v as f32).sum::<f32>() / row.len() as f32;
            assert!(max_v - min_v >= 20, "LCD vertical grid must be visible on {dst_w}x{dst_h}: min={min_v} max={max_v}");

            let sample_x = (r.x + r.w / 2 + 1) as usize;
            let col: Vec<u8> = (r.y..r.y + r.h).map(|y| rgb_of(dst[y as usize * dst_w as usize + sample_x]).1).collect();
            let col_min = *col.iter().min().unwrap();
            let col_max = *col.iter().max().unwrap();
            assert!(col_max - col_min >= 20, "LCD horizontal grid must be visible on {dst_w}x{dst_h}: min={col_min} max={col_max}");

            // Check low-frequency moire ripple across 32-pixel sliding windows on both axes: spread < 3% of mean.
            let win = 32;
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            for start in (0..row.len() - win).step_by(4) {
                let avg = row[start..start + win].iter().map(|&v| v as f32).sum::<f32>() / win as f32;
                lo = lo.min(avg);
                hi = hi.max(avg);
            }
            assert!((hi - lo) / mean_row < 0.03, "LCD X moire ripple too large on {dst_w}x{dst_h}: lo={lo:.2} hi={hi:.2}");

            let mean_col = col.iter().map(|&v| v as f32).sum::<f32>() / col.len() as f32;
            let mut clo = f32::MAX;
            let mut chi = f32::MIN;
            for start in (0..col.len() - win).step_by(4) {
                let avg = col[start..start + win].iter().map(|&v| v as f32).sum::<f32>() / win as f32;
                clo = clo.min(avg);
                chi = chi.max(avg);
            }
            assert!((chi - clo) / mean_col < 0.03, "LCD Y moire ripple too large on {dst_w}x{dst_h}: lo={clo:.2} hi={chi:.2}");
        }
    }

    #[test]
    fn scanlines_are_warm_compensated_and_visible_on_750x560_and_640x480() {
        for (src_w, src_h, dst_w, dst_h) in [
            (256u32, 224u32, 750u32, 560u32),
            (320, 240, 750, 560),
            (256, 224, 640, 480),
            (320, 240, 640, 480),
        ] {
            let src = encode_frame(src_w as usize, src_h as usize, src_w as usize * 2, PixelFormat::Rgb565, |_, _| {
                (160, 160, 160)
            });
            let plan = BlitPlan::prepare(src_w, src_h, 4.0 / 3.0, dst_w, dst_h, ScaleMode::Aspect, CoreLook::Scanlines, false);
            let mut dst = vec![BLACK; (dst_w * dst_h) as usize];
            plan.blit_to_xrgb8888(&src, src_w as usize * 2, PixelFormat::Rgb565, &mut dst, dst_w as usize);
            let r = plan.rect();
            let col_x = (r.x + r.w / 2) as usize;
            let col_rgb: Vec<(u8, u8, u8)> = (r.y..r.y + r.h).map(|y| rgb_of(dst[y as usize * dst_w as usize + col_x])).collect();
            let g_vals: Vec<u8> = col_rgb.iter().map(|c| c.1).collect();
            let min_g = *g_vals.iter().min().unwrap();
            let max_g = *g_vals.iter().max().unwrap();
            let mean_r = col_rgb.iter().map(|c| c.0 as f32).sum::<f32>() / col_rgb.len() as f32;
            let mean_g = col_rgb.iter().map(|c| c.1 as f32).sum::<f32>() / col_rgb.len() as f32;
            let mean_b = col_rgb.iter().map(|c| c.2 as f32).sum::<f32>() / col_rgb.len() as f32;

            assert!(max_g - min_g >= 20, "scanlines must be visible on {src_w}x{src_h}->{dst_w}x{dst_h}: min={min_g} max={max_g}");
            assert!(max_g > 160, "brightness compensation must boost scanline peaks on {src_w}x{src_h}->{dst_w}x{dst_h}: max={max_g}");
            assert!(mean_g > 142.0 && mean_g < 172.0, "scanlines must not crush brightness: mean_g={mean_g}");
            assert!(mean_r > mean_g && mean_g > mean_b, "scanlines must have subtle warm tint: r={mean_r:.1} g={mean_g:.1} b={mean_b:.1}");

            // Check low-frequency moire ripple across 32-row windows: spread < 3% of mean.
            let win = 32;
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            for start in (0..g_vals.len() - win).step_by(4) {
                let avg = g_vals[start..start + win].iter().map(|&v| v as f32).sum::<f32>() / win as f32;
                lo = lo.min(avg);
                hi = hi.max(avg);
            }
            assert!((hi - lo) / mean_g < 0.03, "scanlines moire ripple too large on {src_w}x{src_h}->{dst_w}x{dst_h}: lo={lo:.2} hi={hi:.2}");
        }

        // 480i interlaced (1.0x vertical scale): scanlines fade out cleanly to avoid zebra aliasing.
        let src_480i = encode_frame(640, 480, 640 * 2, PixelFormat::Rgb565, |_, _| (160, 160, 160));
        let plan_480i = BlitPlan::prepare(640, 480, 4.0 / 3.0, 640, 480, ScaleMode::Aspect, CoreLook::Scanlines, false);
        let mut dst_480i = vec![BLACK; 640 * 480];
        plan_480i.blit_to_xrgb8888(&src_480i, 640 * 2, PixelFormat::Rgb565, &mut dst_480i, 640);
        let first = dst_480i[320];
        assert!(dst_480i.iter().all(|&p| p == first), "1.0x 480i must fade scanlines completely out");
    }

    #[test]
    fn gba_lcd_colours_match_authentic_warm_profile_across_all_input_formats() {
        let mut results = Vec::new();
        for fmt in [PixelFormat::Rgb565, PixelFormat::Rgb1555, PixelFormat::Xrgb8888] {
            let src = encode_frame(4, 1, 4 * fmt.bytes_per_pixel(), fmt, |x, _| match x {
                0 => (255, 255, 255), // white
                1 => (0, 255, 0),     // neon GBA green
                2 => (255, 0, 0),     // pure red
                _ => (128, 128, 128), // mid grey
            });
            let plan_off = BlitPlan::prepare(4, 1, 0.0, 4, 1, ScaleMode::Integer, CoreLook::Clean, false);
            let plan_on = BlitPlan::prepare(4, 1, 0.0, 4, 1, ScaleMode::Integer, CoreLook::Clean, true);
            let mut off = vec![0u32; 4];
            let mut on = vec![0u32; 4];
            plan_off.blit_to_xrgb8888(&src, 4 * fmt.bytes_per_pixel(), fmt, &mut off, 4);
            plan_on.blit_to_xrgb8888(&src, 4 * fmt.bytes_per_pixel(), fmt, &mut on, 4);

            let (wr, wg, wb) = rgb_of(on[0]);
            assert!(wr > 240 && wg > 240 && wb > 240 && wr.abs_diff(wb) <= 2, "{fmt:?} white: ({wr},{wg},{wb})");
            let (gr, gg, gb) = rgb_of(on[1]);
            assert!(gr > 110 && gg < 220 && gb > 60, "{fmt:?} GBA green must be warm/desaturated: ({gr},{gg},{gb})");
            let (rr, rg, rb) = rgb_of(on[2]);
            assert!(rr < 245 && rg > 80 && rb > 100, "{fmt:?} GBA red must soften: ({rr},{rg},{rb})");
            let mid_on = rgb_of(on[3]).1;
            let mid_off = rgb_of(off[3]).1;
            assert!(mid_on < mid_off - 10, "{fmt:?} mid-grey must deepen on GBA profile: {mid_on} vs {mid_off}");
            results.push(on);
        }
        // RGB565, 0RGB1555 and XRGB8888 produce near-identical GBA colours (exact for primary corners).
        assert_eq!(results[0][0], results[1][0]);
        assert_eq!(results[0][1], results[1][1]);
        assert_eq!(results[0][2], results[2][2]);
    }

    #[test]
    fn all_four_rotations_place_corners_correctly_across_all_looks() {
        // 4x2 source:
        //   TL=(255,0,0) Red      TR=(0,255,0) Green
        //   BL=(0,0,255) Blue     BR=(255,255,0) Yellow
        let src = encode_frame(4, 2, 4 * 2, PixelFormat::Rgb565, |x, y| match (x >= 2, y >= 1) {
            (false, false) => (255, 0, 0),
            (true, false) => (0, 255, 0),
            (false, true) => (0, 0, 255),
            (true, true) => (255, 255, 0),
        });

        let dominant = |px: u32| -> &'static str {
            let (r, g, b) = rgb_of(px);
            if r > 150 && g > 150 && b < 80 {
                "yellow"
            } else if r > 150 && g < 80 && b < 80 {
                "red"
            } else if g > 150 && r < 80 && b < 80 {
                "green"
            } else if b > 150 && r < 80 && g < 80 {
                "blue"
            } else {
                "other"
            }
        };

        // Expected (TL, TR, BL, BR) after counter-clockwise rotation (libretro SET_ROTATION):
        let expected = [
            (Rotation::Deg0, ("red", "green", "blue", "yellow")),
            (Rotation::Deg90, ("green", "yellow", "red", "blue")),
            (Rotation::Deg180, ("yellow", "blue", "green", "red")),
            (Rotation::Deg270, ("blue", "red", "yellow", "green")),
        ];

        for look in [CoreLook::Clean, CoreLook::Sharp, CoreLook::Lcd, CoreLook::Scanlines, CoreLook::PixelTransparency(PtProfile::Gbc, PtStrength::Authentic)] {
            for (rot, (e_tl, e_tr, e_bl, e_br)) in expected {
                let plan = BlitPlan::prepare_rotated(4, 2, 0.0, 40, 40, ScaleMode::Integer, look, false, rot);
                let mut dst = vec![BLACK; 40 * 40];
                plan.blit_to_xrgb8888(&src, 4 * 2, PixelFormat::Rgb565, &mut dst, 40);
                let r = plan.rect();
                // Average the interior of each quadrant so LCD grid borders or scanline gaps never skew the check.
                let quad_avg = |qx0: u32, qy0: u32, qx1: u32, qy1: u32| -> u32 {
                    let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u64);
                    for fy in qy0..qy1 {
                        for fx in qx0..qx1 {
                            let (cr, cg, cb) = rgb_of(dst[(r.y + fy) as usize * 40 + (r.x + fx) as usize]);
                            sr += cr as u64;
                            sg += cg as u64;
                            sb += cb as u64;
                            n += 1;
                        }
                    }
                    BLACK | (((sr / n) as u32) << 16) | (((sg / n) as u32) << 8) | ((sb / n) as u32)
                };
                let (mw, mh) = (r.w / 2, r.h / 2);
                let tl = dominant(quad_avg(1, 1, mw - 1, mh - 1));
                let tr = dominant(quad_avg(mw + 1, 1, r.w - 1, mh - 1));
                let bl = dominant(quad_avg(1, mh + 1, mw - 1, r.h - 1));
                let br = dominant(quad_avg(mw + 1, mh + 1, r.w - 1, r.h - 1));
                assert_eq!((tl, tr, bl, br), (e_tl, e_tr, e_bl, e_br), "look={look:?} rot={rot:?}");
            }
        }
    }

    #[test]
    fn make_thumbnail_box_averages_and_handles_all_formats_and_pitch() {
        for fmt in [PixelFormat::Rgb565, PixelFormat::Xrgb8888, PixelFormat::Rgb1555] {
            let sw = 16usize;
            let sh = 12usize;
            let pitch = sw * fmt.bytes_per_pixel() + 14;
            // Left half: red/white checkerboard -> averages to (255, 128, 128); right half: pure blue.
            let src = encode_frame(sw, sh, pitch, fmt, |x, y| {
                if x < sw / 2 {
                    if (x + y) % 2 == 0 { (255, 0, 0) } else { (255, 255, 255) }
                } else {
                    (0, 0, 255)
                }
            });
            let thumb = make_thumbnail(&src, pitch, fmt, sw as u32, sh as u32, 4, 3);
            assert_eq!(thumb.len(), 12);
            let (lr, lg, lb) = rgb_of(thumb[0]);
            assert!(lr >= 245 && lg.abs_diff(128) <= 6 && lb.abs_diff(128) <= 6, "{fmt:?} left avg: ({lr},{lg},{lb})");
            let (rr, rg, rb) = rgb_of(thumb[3]);
            assert!(rr == 0 && rg == 0 && rb >= 245, "{fmt:?} right avg: ({rr},{rg},{rb})");
        }
        assert!(make_thumbnail(&[], 0, PixelFormat::Rgb565, 16, 16, 0, 10).is_empty());
        assert_eq!(make_thumbnail(&[], 0, PixelFormat::Rgb565, 16, 16, 2, 2), vec![BLACK; 4]);
    }

    #[test]
    fn row_helpers_match_scalar_reference_exactly() {
        let row0: Vec<u32> = (0..37).map(|i| BLACK | ((i * 7) << 16) | ((i * 5) << 8) | (i * 3)).collect();
        let row1: Vec<u32> = (0..37).map(|i| BLACK | ((255 - i * 6) << 16) | ((i * 3 + 40) << 8) | (200 - i * 4)).collect();
        let mut out = vec![0u32; 37];
        let mut ref_out = vec![0u32; 37];

        for w in [1u16, 64, 128, 193, 255] {
            blend_rows_u8(&mut out, &row0, &row1, w);
            blend_rows_u8_scalar(&mut ref_out, &row0, &row1, w);
            assert_eq!(out, ref_out, "blend_rows_u8 mismatch for w={w}");
        }
        for (gr, gg, gb) in [(96u8, 96u8, 96u8), (128, 128, 128), (145, 138, 122), (200, 180, 160)] {
            scale_row_rgb(&mut out, &row0, gr, gg, gb);
            scale_row_rgb_scalar(&mut ref_out, &row0, gr, gg, gb);
            assert_eq!(out, ref_out, "scale_row_rgb mismatch for ({gr},{gg},{gb})");

            blend_and_scale_rows_rgb(&mut out, &row0, &row1, 137, gr, gg, gb);
            blend_and_scale_rows_rgb_scalar(&mut ref_out, &row0, &row1, 137, gr, gg, gb);
            assert_eq!(out, ref_out, "blend_and_scale_rows_rgb mismatch for ({gr},{gg},{gb})");
        }
        verify_neon_parity().expect("all NEON helpers must match scalar bit-for-bit");
    }

    #[test]
    fn gba_l1_colour_lut_matches_exact_profile_across_all_rgb565_colours() {
        let lut = gba_colour_lut();
        let inv_gamma = 1.0 / GBA_GAMMA;
        let mut max_err = 0u8;
        for p in (0u32..65536).step_by(3) {
            let r5 = ((p >> 11) & 0x1f) as u8;
            let g6 = ((p >> 5) & 0x3f) as u8;
            let b5 = (p & 0x1f) as u8;
            let r = (r5 << 3) | (r5 >> 2);
            let g = (g6 << 2) | (g6 >> 4);
            let b = (b5 << 3) | (b5 >> 2);
            let c = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
            let l = c.map(|x| (x.powf(GBA_GAMMA + GBA_DARKEN) * GBA_LUM).min(1.0));
            let m = GBA_MATRIX;
            let exact = [0, 1, 2].map(|row| {
                let v = (m[0][row] * l[0] + m[1][row] * l[1] + m[2][row] * l[2]).clamp(0.0, 1.0);
                (v.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8
            });
            let (fr, fg, fb) = apply_gba_colour_lut_rgb8(lut, r, g, b);
            max_err = max_err.max(fr.abs_diff(exact[0])).max(fg.abs_diff(exact[1])).max(fb.abs_diff(exact[2]));
        }
        assert!(max_err <= 2, "L1 GBA colour LUT drifted by {max_err} LSB (> 2)");
    }

    #[test]
    fn pixel_transparency_reveals_reflective_backing_drop_shadow_grain_grid_bezel_and_gba_colours() {
        // 1. Reflective LCD backing tint differs visibly by handheld profile (GB sage, GBC warm silver, GBA bright silver),
        //    while pure black outlines stay opaque and crisp.
        let white_black = encode_frame(160, 144, 160 * 2, PixelFormat::Rgb565, |x, y| {
            if (60..80).contains(&x) && (50..70).contains(&y) { (0, 0, 0) } else { (255, 255, 255) }
        });
        let sample_interior = |profile: PtProfile, gba_lcd: bool| -> ((u8, u8, u8), (u8, u8, u8), Vec<u32>, Rect) {
            let plan = BlitPlan::prepare(160, 144, 10.0 / 9.0, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(profile, PtStrength::Authentic), gba_lcd);
            let mut dst = vec![BLACK; 750 * 560];
            plan.blit_to_xrgb8888(&white_black, 160 * 2, PixelFormat::Rgb565, &mut dst, 750);
            let r = plan.rect();
            // Bright interior region well away from the dark block and bezel edges.
            let mut wr = 0u64;
            let mut wg = 0u64;
            let mut wb = 0u64;
            let mut wn = 0u64;
            for dy in 40..120 {
                for dx in 40..160 {
                    let (cr, cg, cb) = rgb_of(dst[(r.y + dy) as usize * 750 + (r.x + dx) as usize]);
                    wr += cr as u64;
                    wg += cg as u64;
                    wb += cb as u64;
                    wn += 1;
                }
            }
            // Center of dark block (src ~70,60 -> dst ~272,233).
            let (dr, dg, db) = rgb_of(dst[(r.y + 233) as usize * 750 + (r.x + 272) as usize]);
            (((wr / wn) as u8, (wg / wn) as u8, (wb / wn) as u8), (dr, dg, db), dst, r)
        };

        let (gb_w, gb_d, gb_dst, gb_r) = sample_interior(PtProfile::Gb, false);
        let (gbc_w, gbc_d, _, _) = sample_interior(PtProfile::Gbc, false);
        let (gba_w, gba_d, _, _) = sample_interior(PtProfile::Gba, true);

        // White cells reveal the tinted backing (< 245, not raw 255 white).
        assert!(gb_w.1 > gb_w.2 + 12 && gb_w.0 < 238, "GB backing must have reflective sage tint: {gb_w:?}");
        assert!(gbc_w.2 > gb_w.2 + 10 && gbc_w.1 < 245, "GBC backing must be warmer silver than GB: {gbc_w:?} vs {gb_w:?}");
        assert!(gba_w.0 > gbc_w.0 && gba_w.2 > gbc_w.2, "GBA backing must be brighter silver than GBC: {gba_w:?} vs {gbc_w:?}");
        // Dark pixels stay crisp and opaque (never washed out by backing).
        for (tag, d) in [("GB", gb_d), ("GBC", gbc_d), ("GBA", gba_d)] {
            assert!(d.0 < 12 && d.1 < 12 && d.2 < 12, "{tag} dark pixel must stay opaque black, got {d:?}");
        }

        // 2. Directional down-right optical drop shadow: pixels immediately down-right of the dark block
        //    (right edge x=80 -> dst ~311, bottom edge y=70 -> dst ~272) must be visibly darker than symmetric
        //    up-left white pixels (left of x=60 -> dst ~231, above y=50 -> dst ~192).
        let avg_luma = |dst: &[u32], r: Rect, x0: u32, y0: u32, w: u32, h: u32| -> f32 {
            let mut s = 0u64;
            let mut n = 0u64;
            for dy in y0..y0 + h {
                for dx in x0..x0 + w {
                    let (cr, cg, cb) = rgb_of(dst[(r.y + dy) as usize * 750 + (r.x + dx) as usize]);
                    s += (cr as u64 + cg as u64 + cb as u64) / 3;
                    n += 1;
                }
            }
            s as f32 / n as f32
        };
        // Exact integer 3x test for crisp shadow geometry check: block at src (10..20, 10..20) -> dst (30..60, 30..60).
        let shadow_src = encode_frame(40, 40, 40 * 2, PixelFormat::Rgb565, |x, y| {
            if (10..20).contains(&x) && (10..20).contains(&y) { (0, 0, 0) } else { (255, 255, 255) }
        });
        let shadow_plan = BlitPlan::prepare(40, 40, 1.0, 120, 120, ScaleMode::Integer, CoreLook::PixelTransparency(PtProfile::Gb, PtStrength::Authentic), false);
        let mut shadow_dst = vec![BLACK; 120 * 120];
        shadow_plan.blit_to_xrgb8888(&shadow_src, 40 * 2, PixelFormat::Rgb565, &mut shadow_dst, 120);
        let sr = shadow_plan.rect();
        let region_avg = |x0: u32, y0: u32, w: u32, h: u32| -> f32 {
            let mut s = 0u64;
            let mut n = 0u64;
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let (cr, cg, cb) = rgb_of(shadow_dst[(sr.y + y) as usize * 120 + (sr.x + x) as usize]);
                    s += (cr as u64 + cg as u64 + cb as u64) / 3;
                    n += 1;
                }
            }
            s as f32 / n as f32
        };
        // Right of block (x=60..62, y=35..58): casts shadow; left of block (x=28..30, y=35..58): unshadowed white.
        let shadow_right = region_avg(60, 35, 2, 23);
        let unshadow_left = region_avg(28, 35, 2, 23);
        assert!(
            unshadow_left - shadow_right >= 25.0,
            "down-right drop shadow on right side must visibly darken backing: shadow={shadow_right:.1} vs left={unshadow_left:.1}"
        );
        // Below block (x=35..58, y=60..62): casts shadow; above block (x=35..58, y=28..30): unshadowed white.
        let shadow_bottom = region_avg(35, 60, 23, 2);
        let unshadow_top = region_avg(35, 28, 23, 2);
        assert!(
            unshadow_top - shadow_bottom >= 25.0,
            "down-right drop shadow below block must visibly darken backing: shadow={shadow_bottom:.1} vs top={unshadow_top:.1}"
        );

        // 3. Matte-paper 64x64 grain: non-gap interior pixels over flat white must exhibit subtle organic texture
        //    (not a single uniform colour), and the baked 64x64 tile must have exact zero mean around 128.
        let tile = pt_grain_base_tile();
        let tile_sum: i64 = tile.iter().map(|&b| b as i64).sum();
        assert_eq!(tile_sum, PT_GRAIN_MID as i64 * (PT_GRAIN_SIZE * PT_GRAIN_SIZE) as i64, "grain tile must be exact zero-mean");
        let mut distinct = std::collections::HashSet::new();
        for sy in 10..35 {
            for sx in 10..35 {
                // Center pixel (sub-offset +1, +1) of each 3x3 cell has zero grid gap coverage -> pure grain variation.
                let px = shadow_dst[(sr.y + sy * 3 + 1) as usize * 120 + (sr.x + sx * 3 + 1) as usize];
                if sx >= 22 || sy >= 22 {
                    distinct.insert(rgb_of(px).1);
                }
            }
        }
        assert!(distinct.len() >= 5, "paper grain must produce subtle organic luminance texture, got {} distinct levels", distinct.len());

        // 4. Recessed-bezel edge shadow: outermost perimeter rows/columns are measurably darker than interior.
        let edge_top = avg_luma(&gb_dst, gb_r, 80, 0, 120, 2);
        let inner_mid = avg_luma(&gb_dst, gb_r, 80, 50, 120, 2);
        assert!(inner_mid - edge_top >= 15.0, "bezel edge must gently darken perimeter: top={edge_top:.1} inner={inner_mid:.1}");

        // 5. Analytical Moire-free pixel grid on both 750x560 and 640x480 for GB and GBA.
        for (src_w, src_h, aspect, dst_w, dst_h, profile, gba_lcd) in [
            (160u32, 144u32, 10.0 / 9.0, 750u32, 560u32, PtProfile::Gb, false),
            (160, 144, 10.0 / 9.0, 640, 480, PtProfile::Gbc, false),
            (240, 160, 1.5, 750, 560, PtProfile::Gba, true),
            (240, 160, 1.5, 640, 480, PtProfile::Gba, true),
        ] {
            let flat = encode_frame(src_w as usize, src_h as usize, src_w as usize * 2, PixelFormat::Rgb565, |_, _| (210, 210, 210));
            let plan = BlitPlan::prepare(src_w, src_h, aspect, dst_w, dst_h, ScaleMode::Aspect, CoreLook::PixelTransparency(profile, PtStrength::Authentic), gba_lcd);
            let mut dst = vec![BLACK; (dst_w * dst_h) as usize];
            plan.blit_to_xrgb8888(&flat, src_w as usize * 2, PixelFormat::Rgb565, &mut dst, dst_w as usize);
            let r = plan.rect();
            let mid_y = (r.y + r.h / 2) as usize;
            let row: Vec<u8> = (r.x + 24..r.x + r.w - 24).map(|x| rgb_of(dst[mid_y * dst_w as usize + x as usize]).1).collect();
            let mean = row.iter().map(|&v| v as f32).sum::<f32>() / row.len() as f32;
            let min_v = *row.iter().min().unwrap();
            let max_v = *row.iter().max().unwrap();
            assert!(max_v - min_v >= 12, "PT pixel grid must be visible on {src_w}x{src_h}->{dst_w}x{dst_h}: min={min_v} max={max_v}");
            let win = 32;
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for start in (0..row.len() - win).step_by(4) {
                let avg = row[start..start + win].iter().map(|&v| v as f32).sum::<f32>() / win as f32;
                lo = lo.min(avg);
                hi = hi.max(avg);
            }
            assert!((hi - lo) / mean < 0.03, "PT grid X moire ripple too large on {src_w}x{src_h}->{dst_w}x{dst_h}: lo={lo:.2} hi={hi:.2}");
        }

        // 6. GBA warm LCD colours visibly soften neon GBA green inside Pixel Transparency.
        let green = encode_frame(240, 160, 240 * 2, PixelFormat::Rgb565, |_, _| (0, 255, 0));
        let p_raw = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gba, PtStrength::Authentic), false);
        let p_gba = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gba, PtStrength::Authentic), true);
        let (mut d_raw, mut d_gba) = (vec![BLACK; 750 * 560], vec![BLACK; 750 * 560]);
        p_raw.blit_to_xrgb8888(&green, 240 * 2, PixelFormat::Rgb565, &mut d_raw, 750);
        p_gba.blit_to_xrgb8888(&green, 240 * 2, PixelFormat::Rgb565, &mut d_gba, 750);
        let c_raw = rgb_of(d_raw[280 * 750 + 375]);
        let c_gba = rgb_of(d_gba[280 * 750 + 375]);
        assert!(c_gba.0 > c_raw.0 + 60 && c_gba.1 < c_raw.1 - 20, "GBA PT must warm neon green: gba={c_gba:?} vs raw={c_raw:?}");
    }

    #[test]
    fn pixel_transparency_matches_f32_shader_reference_closely() {
        // Exact f32 reference of `video.frag` (`EFFECT 8`, inspired by PT-SkyWalker541, MIT).
        let pt_f32_ref = |raw_e: [f32; 3], nb_e: [f32; 3], cx: f32, cy: f32, scale: f32, uv: [f32; 2], profile: PtProfile, gba_lcd: bool| -> [f32; 3] {
            let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let raw_luma = luma(raw_e);
            let sat = raw_e[0].max(raw_e[1]).max(raw_e[2]) - raw_e[0].min(raw_e[1]).min(raw_e[2]);
            let pix = if gba_lcd {
                let l = raw_e.map(|x| (x.max(0.0).powf(GBA_GAMMA + GBA_DARKEN) * GBA_LUM).min(1.0));
                let m = GBA_MATRIX;
                [0, 1, 2].map(|row| (m[0][row] * l[0] + m[1][row] * l[1] + m[2][row] * l[2]).clamp(0.0, 1.0).powf(1.0 / GBA_GAMMA))
            } else {
                raw_e
            };
            let fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, scale);
            let nb_luma = luma(nb_e);
            let shadow_diff = ((raw_luma - nb_luma) * 1.25).clamp(0.0, 1.0);
            let shadow_k = shadow_diff * fade * PT_SHADOW_OPACITY;
            let sys_tint = profile.backing_tint();
            let sat_w = (sat * PT_SAT_KEEP).clamp(0.0, 0.80);
            let shadow_m = 1.0 - shadow_k;
            // Zero-mean grain averaged out when comparing 4x4 texel patch means.
            let bg = [0, 1, 2].map(|ch| ((sys_tint[ch] + (pix[ch] * PT_SAT_BACKING - sys_tint[ch]) * sat_w) * shadow_m).clamp(0.0, 1.0));
            let wth = profile.white_threshold();
            let wm = smoothstep(wth - 0.12, wth, raw_luma) * (1.0 - smoothstep(0.08, 0.28, sat));
            let bt = smoothstep(0.10, 1.0, raw_luma);
            let mut alpha = PT_BASE_ALPHA * bt * bt;
            alpha = alpha + (alpha.max(PT_WHITE_ALPHA) - alpha) * wm;
            alpha = alpha.max(shadow_diff * bt * PT_SHADOW_REVEAL);
            let mut res = [0, 1, 2].map(|ch| pix[ch] + (bg[ch] - pix[ch]) * alpha);
            let cover = cx + cy - cx * cy;
            let gb = smoothstep(0.28, 0.62, raw_luma);
            let gm = cover * fade * PT_GRID_OPACITY;
            res = [0, 1, 2].map(|ch| {
                let dk = res[ch] * PT_GRID_DARK_SHADE;
                let gap = dk + (bg[ch] * PT_GRID_SHADE - dk) * gb;
                res[ch] + (gap - res[ch]) * gm
            });
            let ex = ((1.0 - (uv[0] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
            let ey = ((1.0 - (uv[1] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
            let bm = (1.0 - PT_BEZEL_SHADOW) + PT_BEZEL_SHADOW * ex * ey;
            res.map(|ch| (ch * bm).clamp(0.0, 1.0))
        };

        let src = encode_frame(64, 48, 64 * 2, PixelFormat::Rgb565, |x, y| {
            if (20..28).contains(&x) && (16..24).contains(&y) {
                (0, 0, 0)
            } else if x < 20 {
                (255, 255, 255)
            } else if y < 24 {
                (230, 70, 60)
            } else {
                (90, 190, 80)
            }
        });
        for (profile, gba_lcd) in [(PtProfile::Gb, false), (PtProfile::Gbc, false), (PtProfile::Gba, true)] {
            let plan = BlitPlan::prepare(64, 48, 4.0 / 3.0, 192, 144, ScaleMode::Integer, CoreLook::PixelTransparency(profile, PtStrength::Authentic), gba_lcd);
            let mut dst = vec![BLACK; 192 * 144];
            plan.blit_to_xrgb8888(&src, 64 * 2, PixelFormat::Rgb565, &mut dst, 192);
            for (sx0, sy0, label) in [(6usize, 6usize, "white"), (22, 18, "black"), (34, 10, "red"), (34, 30, "green")] {
                let mut sum_mini = [0.0f32; 3];
                let mut sum_ref = [0.0f32; 3];
                let mut cnt = 0.0f32;
                for dy in sy0 * 3..(sy0 + 4) * 3 {
                    for dx in sx0 * 3..(sx0 + 4) * 3 {
                        let got = rgb_of(dst[dy * 192 + dx]);
                        sum_mini[0] += got.0 as f32;
                        sum_mini[1] += got.1 as f32;
                        sum_mini[2] += got.2 as f32;

                        let sx = dx / 3;
                        let sy = dy / 3;
                        let shx = dx.saturating_sub(2) / 3;
                        let shy = dy.saturating_sub(2) / 3;
                        let raw_px = decode_raw_rgb8(&src[sy * 64 * 2..], sx, PixelFormat::Rgb565);
                        let nb_px = decode_raw_rgb8(&src[shy * 64 * 2..], shx, PixelFormat::Rgb565);
                        let raw_e = [raw_px.0 as f32 / 255.0, raw_px.1 as f32 / 255.0, raw_px.2 as f32 / 255.0];
                        let nb_e = [nb_px.0 as f32 / 255.0, nb_px.1 as f32 / 255.0, nb_px.2 as f32 / 255.0];
                        let cx = gap_cover((dx as f32 + 0.5) / 3.0, 3.0, PT_GAP);
                        let cy = gap_cover((dy as f32 + 0.5) / 3.0, 3.0, PT_GAP);
                        let uv = [(dx as f32 + 0.5) / 192.0, (dy as f32 + 0.5) / 144.0];
                        let ref_rgb = pt_f32_ref(raw_e, nb_e, cx, cy, 3.0, uv, profile, gba_lcd);
                        sum_ref[0] += ref_rgb[0] * 255.0;
                        sum_ref[1] += ref_rgb[1] * 255.0;
                        sum_ref[2] += ref_rgb[2] * 255.0;
                        cnt += 1.0;
                    }
                }
                for ch in 0..3 {
                    let diff = (sum_mini[ch] / cnt - sum_ref[ch] / cnt).abs();
                    assert!(
                        diff <= 4.0,
                        "{profile:?} {label} ch {ch}: mini={:.1} vs f32 ref={:.1} (diff={diff:.1})",
                        sum_mini[ch] / cnt,
                        sum_ref[ch] / cnt
                    );
                }
            }
        }
    }

    #[test]
    fn pixel_transparency_handles_wide_strip_slicing_and_all_pixel_formats() {
        for fmt in [PixelFormat::Rgb565, PixelFormat::Rgb1555, PixelFormat::Xrgb8888] {
            let sw = 64usize;
            let sh = 32usize;
            let pitch = sw * fmt.bytes_per_pixel() + 8;
            let src = encode_frame(sw, sh, pitch, fmt, |x, y| {
                if (x / 8 + y / 8) % 2 == 0 { (248, 248, 248) } else { (16, 48, 32) }
            });
            // Output width 1280 > STRIP_W (1024) exercises multi-strip slicing and left-pad handoff.
            let plan = BlitPlan::prepare(sw as u32, sh as u32, 2.0, 1280, 640, ScaleMode::Full, CoreLook::PixelTransparency(PtProfile::Gbc, PtStrength::Authentic), false);
            let mut dst = vec![BLACK; 1280 * 640];
            plan.blit_to_xrgb8888(&src, pitch, fmt, &mut dst, 1280);
            // Verify opaque alpha everywhere and no seam artifact at x=1024 strip boundary.
            for &px in &dst {
                assert_eq!(px >> 24, 0xff, "{fmt:?}: alpha must stay opaque");
            }
            let left_of_seam = rgb_of(dst[320 * 1280 + 1022]);
            let right_of_seam = rgb_of(dst[320 * 1280 + 1025]);
            assert!(
                left_of_seam.1.abs_diff(right_of_seam.1) < 35,
                "{fmt:?}: strip boundary seam artifact: {left_of_seam:?} vs {right_of_seam:?}"
            );
        }
    }

    #[test]
    fn pixel_transparency_dual_core_band_split_matches_single_thread_bit_exact() {
        // The worker comes from an unbound thread, as in the player; then the caller stays on one CPU, as a busy
        // player thread mostly does, and the worker must run elsewhere.
        #[cfg(target_os = "linux")]
        let parallel = pt_parallel_available() && pt_band_worker().is_some();
        #[cfg(target_os = "linux")]
        let here = unsafe {
            let cpu = libc::sched_getcpu();
            let mut one: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(cpu as usize, &mut one);
            assert_eq!(libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &one), 0);
            cpu
        };
        for (sw, sh, aspect, profile, gba) in [
            (160u32, 144u32, 10.0 / 9.0, PtProfile::Gb, false),
            (160, 144, 10.0 / 9.0, PtProfile::Gbc, false),
            (240, 160, 1.5, PtProfile::Gba, true),
        ] {
            let pitch = sw as usize * 2;
            let src = encode_frame(sw as usize, sh as usize, pitch, PixelFormat::Rgb565, |x, y| {
                let b = ((x / 8 + y / 8) % 3) as u8;
                match b {
                    0 => (248, 248, 240),
                    1 => (24, 32, 24),
                    _ => ((x * 3) as u8, (y * 5) as u8, ((x + y) * 2) as u8),
                }
            });
            let plan = BlitPlan::prepare(sw, sh, aspect, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(profile, PtStrength::Authentic), gba);
            let r = plan.rect();
            let rh = r.h as usize;
            let mut st = vec![BLACK; 750 * 560];
            plan.rows_pixel_transparency_range(&src, pitch, PixelFormat::Rgb565, 0, rh, &mut |dy, x, row| {
                let off = (r.y as usize + dy) * 750 + r.x as usize + x;
                st[off..off + row.len()].copy_from_slice(row);
            });

            // Two threads write rows into one picture at once: every row exactly once, and the CPU each came from.
            let shared = std::sync::Mutex::new((vec![BLACK; 750 * 560], vec![0u8; rh], vec![-1i32; rh]));
            plan.blit_rows_shared(&src, pitch, PixelFormat::Rgb565, &|dy, x, row| {
                #[cfg(target_os = "linux")]
                let cpu = unsafe { libc::sched_getcpu() };
                #[cfg(not(target_os = "linux"))]
                let cpu = 0;
                let mut g = shared.lock().unwrap();
                let off = (r.y as usize + dy) * 750 + r.x as usize + x;
                g.0[off..off + row.len()].copy_from_slice(row);
                g.1[dy] += 1;
                g.2[dy] = cpu;
            });
            let (mt, count, cpus) = shared.into_inner().unwrap();
            assert!(count.iter().all(|&n| n == 1), "{profile:?}: every picture row exactly once");
            assert_eq!(mt, st, "{profile:?}: dual-core band split must match single-thread bit-for-bit");

            #[cfg(target_os = "linux")]
            if parallel {
                let worker = pt_band_worker().expect("worker thread");
                let tid = worker.tid.load(std::sync::atomic::Ordering::Relaxed);
                let mut mask: libc::cpu_set_t = unsafe { std::mem::zeroed() };
                assert_eq!(unsafe { libc::sched_getaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &mut mask) }, 0);
                let bound: Vec<usize> = (0..8 * std::mem::size_of::<libc::cpu_set_t>()).filter(|&c| unsafe { libc::CPU_ISSET(c, &mask) }).collect();
                assert_eq!(bound.len(), 1, "{profile:?}: the worker is bound to one CPU, not left where the kernel wakes it");
                assert_ne!(bound[0] as i32, here, "{profile:?}: the worker's CPU is not the caller's");
                assert!(cpus[..rh / 2].iter().all(|&c| c == here), "{profile:?}: the top band on the caller's CPU");
                assert!(cpus[rh / 2..].iter().all(|&c| c == bound[0] as i32), "{profile:?}: the bottom band on the worker's CPU");
            }
        }
    }

    fn fnv1a_u32(pixels: &[u32]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for &px in pixels {
            for b in px.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        h
    }

    #[test]
    fn pt_strength_authentic_matches_0121_constants_and_never_overflows_neon_u16() {
        // 1. Authentic plan fields must exactly match 0.12.1 fixed-point constants.
        let auth = build_pt_plan(240, 160, 750, 500, PtProfile::Gba, PtStrength::Authentic);
        assert_eq!(auth.white_alpha_q8, 118);
        assert_eq!(auth.sat_backing_q8, 230);
        assert_eq!(auth.colour_mix_q8, 256);
        assert_eq!(auth.bezel_shadow_q8, 41);
        assert_eq!(auth.shadow_op, 123);

        // 2. Verify ARMv7 NEON u16 accumulator `pix * (256 - d_pix) + back * k_back` never wraps 65535
        //    for any strength, profile, luma/saturation, grid coverage or grain value.
        for strength in PtStrength::ALL {
            for profile in [PtProfile::Gb, PtProfile::Gbc, PtProfile::Gba, PtProfile::Neutral] {
                let pt = build_pt_plan(240, 160, 750, 500, profile, strength);
                let max_grain = *pt.grain_q7.iter().max().unwrap() as u16;
                let max_gap = *pt.gap_mix_x.iter().max().unwrap() as u16;
                let sb = pt.sat_backing_q8 as u32;
                let samples = [
                    (0u8, 0u8, 0u8),
                    (255, 255, 255),
                    (255, 0, 0),
                    (0, 255, 0),
                    (0, 0, 255),
                    (255, 255, 0),
                    (240, 220, 200),
                ];
                for &(r, g, b) in &samples {
                    let (l, s) = rgb8_luma_sat(r, g, b);
                    let sw = pt.sat_w[s as usize] as u32;
                    let ab = pt.alpha_luma[l as usize];
                    let wm = (pt.white_luma[l as usize] as u16 * pt.inv_sat[s as usize] as u16 + 128) >> 8;
                    let wa = ab.max(pt.white_alpha_q8);
                    let alpha_base = ab + (((wa - ab) as u16 * wm + 128) >> 8) as u8;
                    let srev = pt.shadow_rev[l as usize];
                    // Worst-case positive grain (shadow_k = 0 -> bg_mod = max_grain) and worst-case shadow reveal.
                    for &alpha in &[alpha_base, alpha_base.max(srev)] {
                        let w_dk = ((max_gap * pt.grid_dk[l as usize] as u16 + 128) >> 8) as u8;
                        let w_bg = ((max_gap * pt.grid_bg[l as usize] as u16 + 128) >> 8) as u8;
                        let aw = ((alpha as u16 * w_dk as u16 + 128) >> 8) as u8;
                        let a_sub = alpha - aw;
                        let d_pix = a_sub + w_dk;
                        let k_bg = a_sub + w_bg;
                        let k_back = ((max_grain * k_bg as u16 + 64) >> 7) as u8;
                        for (ch, &c) in [r, g, b].iter().enumerate() {
                            let ps = (c as u32 * sb + 128) >> 8;
                            let back = ((pt.tint_rgb[ch] as u32 * (256 - sw) + ps * sw + 128) >> 8) as u32;
                            let acc = c as u32 * (256 - d_pix as u32) + back * k_back as u32;
                            assert!(
                                acc <= 65535,
                                "{strength:?} {profile:?} rgb=({r},{g},{b}) ch={ch}: NEON u16 overflow acc={acc}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pt_strength_subtle_preserves_gba_saturation_and_strong_deepens_shadows_and_grid() {
        // 1. GBA vivid colours (Advance Wars style grass + red tank + white HUD with dark outline).
        let gba_src = encode_frame(240, 160, 240 * 2, PixelFormat::Rgb565, |x, y| {
            if (60..80).contains(&x) && (50..70).contains(&y) {
                (0, 0, 0)
            } else if x < 120 {
                (0, 248, 48)
            } else if y < 80 {
                (248, 32, 32)
            } else {
                (255, 255, 255)
            }
        });
        let render_gba = |strength: PtStrength| -> Vec<u32> {
            let plan = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gba, strength), true);
            let mut dst = vec![BLACK; 750 * 560];
            plan.blit_to_xrgb8888(&gba_src, 240 * 2, PixelFormat::Rgb565, &mut dst, 750);
            dst
        };
        let d_subtle = render_gba(PtStrength::Subtle);
        let d_auth = render_gba(PtStrength::Authentic);
        let d_strong = render_gba(PtStrength::Strong);

        // Compare clean (no PT) to prove Subtle still visibly transforms pixels.
        let p_clean = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::Clean, false);
        let mut d_clean = vec![BLACK; 750 * 560];
        p_clean.blit_to_xrgb8888(&gba_src, 240 * 2, PixelFormat::Rgb565, &mut d_clean, 750);
        assert_ne!(d_subtle, d_clean, "Subtle must visibly differ from Clean");
        assert_ne!(d_subtle, d_auth, "Subtle must differ from Authentic");
        assert_ne!(d_strong, d_auth, "Strong must differ from Authentic");

        let avg_sat = |buf: &[u32], x0: usize, y0: usize, w: usize, h: usize| -> f32 {
            let mut sum = 0u64;
            let mut n = 0u64;
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let (r, g, b) = rgb_of(buf[y * 750 + x]);
                    sum += (r.max(g).max(b) - r.min(g).min(b)) as u64;
                    n += 1;
                }
            }
            sum as f32 / n as f32
        };
        // Green patch interior: src (10..50, 10..40) -> dst ~(40..150, 65..150)
        let green_sat_subtle = avg_sat(&d_subtle, 40, 65, 90, 70);
        let green_sat_auth = avg_sat(&d_auth, 40, 65, 90, 70);
        assert!(
            green_sat_subtle > green_sat_auth + 45.0,
            "GBA Subtle must keep noticeably richer green saturation than Authentic: subtle={green_sat_subtle:.1} auth={green_sat_auth:.1}"
        );
        // Red patch interior: src (140..200, 10..60) -> dst ~(440..600, 65..200)
        let red_sat_subtle = avg_sat(&d_subtle, 440, 65, 140, 120);
        let red_sat_auth = avg_sat(&d_auth, 440, 65, 140, 120);
        assert!(
            red_sat_subtle > red_sat_auth + 35.0,
            "GBA Subtle must keep noticeably richer red saturation than Authentic: subtle={red_sat_subtle:.1} auth={red_sat_auth:.1}"
        );

        // 2. Monotonic drop-shadow depth: Strong > Authentic > Subtle > 10.
        let shadow_src = encode_frame(40, 40, 40 * 2, PixelFormat::Rgb565, |x, y| {
            if (10..20).contains(&x) && (10..20).contains(&y) { (0, 0, 0) } else { (255, 255, 255) }
        });
        let measure_shadow_drop = |strength: PtStrength| -> f32 {
            let plan = BlitPlan::prepare(40, 40, 1.0, 120, 120, ScaleMode::Integer, CoreLook::PixelTransparency(PtProfile::Gb, strength), false);
            let mut dst = vec![BLACK; 120 * 120];
            plan.blit_to_xrgb8888(&shadow_src, 40 * 2, PixelFormat::Rgb565, &mut dst, 120);
            let avg = |x0: usize, y0: usize, w: usize, h: usize| -> f32 {
                let mut s = 0u64;
                let mut n = 0u64;
                for y in y0..y0 + h {
                    for x in x0..x0 + w {
                        let (r, g, b) = rgb_of(dst[y * 120 + x]);
                        s += (r as u64 + g as u64 + b as u64) / 3;
                        n += 1;
                    }
                }
                s as f32 / n as f32
            };
            avg(28, 35, 2, 23) - avg(60, 35, 2, 23)
        };
        let sh_subtle = measure_shadow_drop(PtStrength::Subtle);
        let sh_auth = measure_shadow_drop(PtStrength::Authentic);
        let sh_strong = measure_shadow_drop(PtStrength::Strong);
        assert!(
            sh_strong > sh_auth + 8.0 && sh_auth > sh_subtle + 8.0 && sh_subtle > 12.0,
            "drop shadow depth must be strictly ordered Strong > Authentic > Subtle: subtle={sh_subtle:.1} auth={sh_auth:.1} strong={sh_strong:.1}"
        );

        // 3. Monotonic grid modulation and bezel darkening on a flat bright frame.
        let flat = encode_frame(160, 144, 160 * 2, PixelFormat::Rgb565, |_, _| (210, 210, 210));
        let measure_grid_and_bezel = |strength: PtStrength| -> (u8, f32) {
            let plan = BlitPlan::prepare(160, 144, 10.0 / 9.0, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gbc, strength), false);
            let mut dst = vec![BLACK; 750 * 560];
            plan.blit_to_xrgb8888(&flat, 160 * 2, PixelFormat::Rgb565, &mut dst, 750);
            let r = plan.rect();
            let mid_y = (r.y + r.h / 2) as usize;
            let row: Vec<u8> = (r.x + 24..r.x + r.w - 24).map(|x| rgb_of(dst[mid_y * 750 + x as usize]).1).collect();
            let grid_span = *row.iter().max().unwrap() - *row.iter().min().unwrap();
            let avg_y = |y0: u32| -> f32 {
                let mut s = 0u64;
                for x in r.x + 80..r.x + 200 {
                    s += rgb_of(dst[(r.y + y0) as usize * 750 + x as usize]).1 as u64;
                }
                s as f32 / 120.0
            };
            let bezel_drop = avg_y(50) - avg_y(0);
            (grid_span, bezel_drop)
        };
        let (g_subtle, b_subtle) = measure_grid_and_bezel(PtStrength::Subtle);
        let (g_auth, b_auth) = measure_grid_and_bezel(PtStrength::Authentic);
        let (g_strong, b_strong) = measure_grid_and_bezel(PtStrength::Strong);
        assert!(
            g_strong > g_auth && g_auth > g_subtle && g_subtle >= 8,
            "grid modulation must increase with strength: subtle={g_subtle} auth={g_auth} strong={g_strong}"
        );
        assert!(
            b_strong > b_auth + 4.0 && b_auth > b_subtle + 4.0 && b_subtle > 6.0,
            "bezel shadow must increase with strength: subtle={b_subtle:.1} auth={b_auth:.1} strong={b_strong:.1}"
        );

        // 4. Dual-core `blit_rows_shared` matches single-thread bit-for-bit across all 3 strengths.
        for strength in PtStrength::ALL {
            let plan = BlitPlan::prepare(240, 160, 1.5, 750, 560, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gba, strength), true);
            let r = plan.rect();
            let mut st = vec![BLACK; 750 * 560];
            plan.rows_pixel_transparency_range(&gba_src, 240 * 2, PixelFormat::Rgb565, 0, r.h as usize, &mut |dy, x, row| {
                let off = (r.y as usize + dy) * 750 + r.x as usize + x;
                st[off..off + row.len()].copy_from_slice(row);
            });
            let shared = std::sync::Mutex::new(vec![BLACK; 750 * 560]);
            plan.blit_rows_shared(&gba_src, 240 * 2, PixelFormat::Rgb565, &|dy, x, row| {
                let mut g = shared.lock().unwrap();
                let off = (r.y as usize + dy) * 750 + r.x as usize + x;
                g[off..off + row.len()].copy_from_slice(row);
            });
            assert_eq!(shared.into_inner().unwrap(), st, "{strength:?}: dual-core band split must match single-thread");
        }

        // 5. Parameterized f32 shader reference matches all 3 strengths closely (within <= 4 LSB).
        let pt_f32 = |raw_e: [f32; 3], nb_e: [f32; 3], cx: f32, cy: f32, scale: f32, uv: [f32; 2], profile: PtProfile, strength: PtStrength, gba_lcd: bool| -> [f32; 3] {
            let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let raw_luma = luma(raw_e);
            let sat = raw_e[0].max(raw_e[1]).max(raw_e[2]) - raw_e[0].min(raw_e[1]).min(raw_e[2]);
            let pix = if gba_lcd {
                let l = raw_e.map(|x| (x.max(0.0).powf(GBA_GAMMA + GBA_DARKEN) * GBA_LUM).min(1.0));
                let m = GBA_MATRIX;
                let gba = [0, 1, 2].map(|row| (m[0][row] * l[0] + m[1][row] * l[1] + m[2][row] * l[2]).clamp(0.0, 1.0).powf(1.0 / GBA_GAMMA));
                let cm = strength.colour_mix();
                [0, 1, 2].map(|ch| raw_e[ch] + (gba[ch] - raw_e[ch]) * cm)
            } else {
                raw_e
            };
            let fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, scale);
            let nb_luma = luma(nb_e);
            let shadow_diff = ((raw_luma - nb_luma) * 1.25).clamp(0.0, 1.0);
            let shadow_k = shadow_diff * fade * strength.shadow_opacity();
            let sys_tint = profile.backing_tint();
            let sat_w = (sat * PT_SAT_KEEP).clamp(0.0, 0.80);
            let shadow_m = 1.0 - shadow_k;
            let bg = [0, 1, 2].map(|ch| ((sys_tint[ch] + (pix[ch] * strength.sat_backing() - sys_tint[ch]) * sat_w) * shadow_m).clamp(0.0, 1.0));
            let wth = profile.white_threshold();
            let wm = smoothstep(wth - 0.12, wth, raw_luma) * (1.0 - smoothstep(0.08, 0.28, sat));
            let bt = smoothstep(0.10, 1.0, raw_luma);
            let mut alpha = strength.base_alpha() * bt * bt;
            alpha = alpha + (alpha.max(strength.white_alpha()) - alpha) * wm;
            alpha = alpha.max(shadow_diff * bt * PT_SHADOW_REVEAL);
            let mut res = [0, 1, 2].map(|ch| pix[ch] + (bg[ch] - pix[ch]) * alpha);
            let cover = cx + cy - cx * cy;
            let gb = smoothstep(0.28, 0.62, raw_luma);
            let gm = cover * fade * strength.grid_opacity();
            res = [0, 1, 2].map(|ch| {
                let dk = res[ch] * PT_GRID_DARK_SHADE;
                let gap = dk + (bg[ch] * PT_GRID_SHADE - dk) * gb;
                res[ch] + (gap - res[ch]) * gm
            });
            let ex = ((1.0 - (uv[0] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
            let ey = ((1.0 - (uv[1] * 2.0 - 1.0).abs()) * profile.bezel_scale()).clamp(0.0, 1.0);
            let bm = (1.0 - strength.bezel_shadow()) + strength.bezel_shadow() * ex * ey;
            res.map(|ch| (ch * bm).clamp(0.0, 1.0))
        };
        let small = encode_frame(64, 48, 64 * 2, PixelFormat::Rgb565, |x, y| {
            if (20..28).contains(&x) && (16..24).contains(&y) {
                (0, 0, 0)
            } else if x < 20 {
                (255, 255, 255)
            } else if y < 24 {
                (230, 70, 60)
            } else {
                (90, 190, 80)
            }
        });
        for strength in PtStrength::ALL {
            let plan = BlitPlan::prepare(64, 48, 4.0 / 3.0, 192, 144, ScaleMode::Integer, CoreLook::PixelTransparency(PtProfile::Gba, strength), true);
            let mut dst = vec![BLACK; 192 * 144];
            plan.blit_to_xrgb8888(&small, 64 * 2, PixelFormat::Rgb565, &mut dst, 192);
            for (sx0, sy0, label) in [(6usize, 6usize, "white"), (22, 18, "black"), (34, 10, "red"), (34, 30, "green")] {
                let (mut sm, mut sr, mut cnt) = ([0.0f32; 3], [0.0f32; 3], 0.0f32);
                for dy in sy0 * 3..(sy0 + 4) * 3 {
                    for dx in sx0 * 3..(sx0 + 4) * 3 {
                        let got = rgb_of(dst[dy * 192 + dx]);
                        sm[0] += got.0 as f32;
                        sm[1] += got.1 as f32;
                        sm[2] += got.2 as f32;
                        let (sx, sy) = (dx / 3, dy / 3);
                        let (shx, shy) = (dx.saturating_sub(2) / 3, dy.saturating_sub(2) / 3);
                        let raw_px = decode_raw_rgb8(&small[sy * 64 * 2..], sx, PixelFormat::Rgb565);
                        let nb_px = decode_raw_rgb8(&small[shy * 64 * 2..], shx, PixelFormat::Rgb565);
                        let raw_e = [raw_px.0 as f32 / 255.0, raw_px.1 as f32 / 255.0, raw_px.2 as f32 / 255.0];
                        let nb_e = [nb_px.0 as f32 / 255.0, nb_px.1 as f32 / 255.0, nb_px.2 as f32 / 255.0];
                        let cx = gap_cover((dx as f32 + 0.5) / 3.0, 3.0, PT_GAP);
                        let cy = gap_cover((dy as f32 + 0.5) / 3.0, 3.0, PT_GAP);
                        let uv = [(dx as f32 + 0.5) / 192.0, (dy as f32 + 0.5) / 144.0];
                        let ref_rgb = pt_f32(raw_e, nb_e, cx, cy, 3.0, uv, PtProfile::Gba, strength, true);
                        sr[0] += ref_rgb[0] * 255.0;
                        sr[1] += ref_rgb[1] * 255.0;
                        sr[2] += ref_rgb[2] * 255.0;
                        cnt += 1.0;
                    }
                }
                for ch in 0..3 {
                    let diff = (sm[ch] / cnt - sr[ch] / cnt).abs();
                    assert!(diff <= 4.0, "{strength:?} {label} ch {ch}: diff={diff:.1}");
                }
            }
        }

        // 6. Keep deterministic hash helper exercised and verify Authentic hashes are non-zero & distinct from Subtle/Strong.
        let h_auth = fnv1a_u32(&d_auth);
        let h_subtle = fnv1a_u32(&d_subtle);
        let h_strong = fnv1a_u32(&d_strong);
        assert_ne!(h_auth, h_subtle);
        assert_ne!(h_auth, h_strong);
        assert_ne!(h_subtle, h_strong);
    }
}
