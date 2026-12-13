//! Living cases: angle-dependent tilt glint on plastic cases (and sealed film) during turns and flips,
//! and gentle playtime patina baked once into cached cardboard box pictures.
//!
//! Patina is painted once when a cardboard case's `Pic` is built (zero per-frame cost) and never appears
//! while the game is still in shrink-wrap. Tilt glint is evaluated analytically during turning frames only
//! (zero extra textures, zero idle cost).

use crate::cabinet_art::Pic;
use crate::gfx::mix;
use crate::media::Medium;

/// Playtime threshold for gentle edge patina on cardboard boxes (15 hours).
pub const LOVED_SECS: u64 = 15 * 3600;
/// Playtime threshold for deeper classic patina on cardboard boxes (50 hours).
pub const CLASSIC_SECS: u64 = 50 * 3600;

/// Warm archival cream paper fiber colour revealed softly along rubbed cardboard edges.
const PAPER_FIBER: u32 = 0xE8D8BC;
/// Subtle warm paper core along high-wear corner tips.
const PAPER_CORE: u32 = 0xF4E7CF;
/// Specular highlight colour for clear plastic cases.
pub const PLASTIC_GLINT: u32 = 0xFFFBF2;
/// Warm antique-gold highlight colour for completed/favourite foil shimmer.
pub const GOLD_FOIL_GLINT: u32 = 0xF2CA6E;

/// How much gentle playtime patina a cardboard case has earned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PatinaTier {
    /// New or under 15 hours (or sealed in shrink-wrap, or non-cardboard).
    #[default]
    None,
    /// Well-loved (15 hours or more): subtle warm fiber lightening on corners and flap edge.
    Loved,
    /// Classic favourite (50 hours or more): soft warm paper wear along corners, flap and fold edges.
    Classic,
}

impl PatinaTier {
    /// Returns the patina tier for `medium` with `play_secs` played.
    /// Sealed games and plastic cases always return `PatinaTier::None`.
    pub fn of(medium: Medium, play_secs: u64, sealed: bool) -> PatinaTier {
        if sealed || !is_cardboard(medium) {
            return PatinaTier::None;
        }
        if play_secs >= CLASSIC_SECS {
            PatinaTier::Classic
        } else if play_secs >= LOVED_SECS {
            PatinaTier::Loved
        } else {
            PatinaTier::None
        }
    }
}

/// True for printed cardboard boxes (SNES, N64, NES, GB, GBA).
pub fn is_cardboard(medium: Medium) -> bool {
    matches!(medium, Medium::Snes | Medium::N64 | Medium::Nes | Medium::Gb | Medium::Gba)
}

/// True for clear or glossy plastic cases (jewel cases, clamshells, DVD, UMD, DS/3DS/Vita cards).
pub fn is_plastic(medium: Medium) -> bool {
    !is_cardboard(medium)
}

/// True when a case surface reflects a moving specular glint while turning (plastic cases or sealed film).
pub fn glint_eligible(medium: Medium, sealed: bool) -> bool {
    is_plastic(medium) || sealed
}

/// Parameters for a single-pass diagonal specular light streak across a turning case face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glint {
    /// Position of the streak centre along the diagonal `u * 0.78 + v * 0.42`.
    pub pos: f32,
    /// Half-width of the main specular band.
    pub width: f32,
    /// Peak mix strength (0-255).
    pub strength: u32,
    /// Highlight colour (clear plastic white or warm antique gold).
    pub tint: u32,
}

/// Computes the angle-dependent specular glint for a turning face at normalised turn progress `angle_t` (0.0..=1.0).
/// Returns `None` at rest (`angle_t <= 0.01` or `angle_t >= 0.99`) or on matte cardboard without foil.
pub fn tilt_glint(medium: Medium, sealed: bool, angle_t: f32, gold_foil: bool) -> Option<Glint> {
    if !glint_eligible(medium, sealed) && !gold_foil {
        return None;
    }
    let t = angle_t.clamp(0.0, 1.0);
    if t <= 0.01 || t >= 0.99 {
        return None;
    }
    // Smooth bell envelope peaking mid-turn so the streak appears and vanishes without popping.
    let envelope = (std::f32::consts::PI * t).sin();
    let base_strength = if is_plastic(medium) {
        86.0
    } else if sealed {
        72.0
    } else {
        // Warm foil shimmer on a loved cardboard box.
        56.0
    };
    let strength = (base_strength * envelope).round() as u32;
    if strength < 4 {
        return None;
    }
    Some(Glint {
        pos: 0.14 + t * 0.94,
        width: if is_plastic(medium) { 0.14 } else { 0.16 },
        strength: strength.min(120),
        tint: if gold_foil { GOLD_FOIL_GLINT } else { PLASTIC_GLINT },
    })
}

/// Precomputed glint constants for a turned case face so the per-pixel loop executes zero float divisions
/// and rejects pixels outside the diagonal glint band in two comparisons.
#[derive(Clone, Copy, Debug)]
pub struct PreparedGlint {
    pos: f32,
    inv_width: f32,
    sec_pos: f32,
    inv_sec_width: f32,
    band_lo: f32,
    band_hi: f32,
    strength: f32,
    tint: u32,
}

impl Glint {
    /// Precomputes reciprocals and diagonal band bounds once per turned face.
    #[inline]
    pub fn prepare(self) -> PreparedGlint {
        let sec_w = self.width * 0.38;
        let sec_pos = self.pos - self.width * 0.85;
        PreparedGlint {
            pos: self.pos,
            inv_width: 1.0 / self.width,
            sec_pos,
            inv_sec_width: 1.0 / sec_w,
            band_lo: (self.pos - self.width).min(sec_pos - sec_w),
            band_hi: (self.pos + self.width).max(sec_pos + sec_w),
            strength: self.strength as f32,
            tint: self.tint,
        }
    }
}

impl PreparedGlint {
    /// Whether `(u, v)` falls inside the active diagonal glint band.
    #[inline(always)]
    pub fn hits(self, u: f32, v: f32) -> bool {
        let d = u * 0.78 + v * 0.42;
        d > self.band_lo && d < self.band_hi
    }

    /// Evaluates the specular mix alpha (0-255) without any floating-point division.
    #[inline(always)]
    pub fn strength(self, u: f32, v: f32) -> u32 {
        let d = u * 0.78 + v * 0.42;
        if d <= self.band_lo || d >= self.band_hi {
            return 0;
        }
        let main = (1.0 - (d - self.pos).abs() * self.inv_width).max(0.0);
        let core = main * main;
        let secondary = (1.0 - (d - self.sec_pos).abs() * self.inv_sec_width).max(0.0) * 0.35;
        ((core + secondary).min(1.0) * self.strength) as u32
    }

    /// Applies the prepared glint colour mix to a single RGB pixel.
    #[inline(always)]
    pub fn apply_px(self, rgb: u32, u: f32, v: f32) -> u32 {
        let a = self.strength(u, v);
        if a == 0 {
            rgb
        } else {
            mix(rgb & 0x00ff_ffff, self.tint, a)
        }
    }
}

/// Evaluates the specular mix alpha (0-255) at normalised face coordinates `(u, v)` in `0.0..=1.0`.
#[inline(always)]
pub fn glint_strength(g: Glint, u: f32, v: f32) -> u32 {
    let d = u * 0.78 + v * 0.42;
    let dist = (d - g.pos).abs();
    let main = (1.0 - dist / g.width).max(0.0);
    // Crisp narrow specular core + faint parallel edge reflection.
    let core = main * main;
    let secondary_dist = (d - (g.pos - g.width * 0.85)).abs();
    let secondary = (1.0 - secondary_dist / (g.width * 0.38)).max(0.0) * 0.35;
    let total = (core + secondary).min(1.0);
    (total * g.strength as f32) as u32
}

/// Applies a glint colour mix to a single RGB pixel.
#[inline(always)]
pub fn apply_glint_px(rgb: u32, g: Glint, u: f32, v: f32) -> u32 {
    g.prepare().apply_px(rgb, u, v)
}

/// Deterministic xorshift64 helper so every game's patina is stable across runs.
#[inline]
fn next_u64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Blends warm paper fiber into an existing opaque pixel of `p`.
#[inline]
fn rub_px(p: &mut Pic, x: i32, y: i32, fiber: u32, alpha: u32) {
    if x < 0 || y < 0 || x >= p.w || y >= p.h || alpha == 0 {
        return;
    }
    let idx = (y * p.w + x) as usize;
    let cur = p.px[idx];
    let cur_a = cur >> 24;
    if cur_a < 180 {
        return;
    }
    let out = mix(cur & 0x00ff_ffff, fiber, alpha.min(180));
    p.px[idx] = (cur & 0xff00_0000) | out;
}

/// Bakes gentle playtime patina into a cardboard case's front picture (once in the `Pic` cache).
pub fn apply_front(p: &mut Pic, tier: PatinaTier, seed: u64) {
    if tier == PatinaTier::None || p.w < 12 || p.h < 12 {
        return;
    }
    p.changed();
    let classic = tier == PatinaTier::Classic;
    let unit = (p.h as f32 / 96.0).clamp(1.0, 4.0);
    let edge = (1.5 * unit).round().max(1.0) as i32;
    let corner_r = ((if classic { 6.5 } else { 4.2 }) * unit).round().max(3.0) as i32;
    let corner_peak = if classic { 118u32 } else { 64u32 };
    let edge_peak = if classic { 76u32 } else { 40u32 };
    let mut rng = seed ^ 0x517C_C1B7_2722_0A95;

    // 1. Softly warmed paper corners (top-left, top-right, bottom-left, bottom-right).
    let corners = [(0, 0, 1, 1), (p.w - 1, 0, -1, 1), (0, p.h - 1, 1, -1), (p.w - 1, p.h - 1, -1, -1)];
    for (cx, cy, dx_sign, dy_sign) in corners {
        // Slight per-corner variation so the four corners look naturally handled.
        let jitter = 0.8 + (next_u64(&mut rng) % 40) as f32 / 100.0;
        let r = ((corner_r as f32 * jitter).round() as i32).max(2);
        for dy in 0..=r {
            for dx in 0..=r {
                let d = (dx + dy) as f32 / (r as f32 + 0.5);
                if d >= 1.0 {
                    continue;
                }
                let falloff = (1.0 - d) * (1.0 - d);
                let grain = 0.72 + (next_u64(&mut rng) % 56) as f32 / 100.0;
                let alpha = (corner_peak as f32 * falloff * grain) as u32;
                let color = if d < 0.35 && classic { PAPER_CORE } else { PAPER_FIBER };
                rub_px(p, cx + dx * dx_sign, cy + dy * dy_sign, color, alpha);
            }
        }
    }

    // 2. Gentle paper-fiber rubbing along the top and bottom opening flaps and side creases.
    let stride = (unit.round() as i32).max(1);
    let mut x = corner_r / 2;
    while x < p.w - corner_r / 2 {
        let roll = next_u64(&mut rng) % 100;
        if roll < if classic { 68 } else { 42 } {
            let run = (1 + (next_u64(&mut rng) % 4) as i32) * stride;
            let a_top = edge_peak * (55 + (next_u64(&mut rng) % 45) as u32) / 100;
            let a_bot = edge_peak * (35 + (next_u64(&mut rng) % 40) as u32) / 100;
            for rx in 0..run {
                for ey in 0..edge {
                    let fade = edge_peak_fade(ey, edge);
                    rub_px(p, x + rx, ey, PAPER_FIBER, a_top * fade / 100);
                    rub_px(p, x + rx, p.h - 1 - ey, PAPER_FIBER, a_bot * fade / 100);
                }
            }
            x += run + stride;
        } else {
            x += stride * 2;
        }
    }

    let mut y = corner_r / 2;
    while y < p.h - corner_r / 2 {
        let roll = next_u64(&mut rng) % 100;
        if roll < if classic { 54 } else { 30 } {
            let run = (1 + (next_u64(&mut rng) % 4) as i32) * stride;
            let a_side = edge_peak * (42 + (next_u64(&mut rng) % 42) as u32) / 100;
            let side_right = (next_u64(&mut rng) & 1) == 0;
            for ry in 0..run {
                for ex in 0..edge {
                    let fade = edge_peak_fade(ex, edge);
                    let px = if side_right { p.w - 1 - ex } else { ex };
                    rub_px(p, px, y + ry, PAPER_FIBER, a_side * fade / 100);
                }
            }
            y += run + stride;
        } else {
            y += stride * 2;
        }
    }

    // 3. Classic tier (50h+): a very subtle warm flap crease line near the top edge.
    if classic {
        let crease_y = (p.h as f32 * 0.055).round().max(2.0) as i32;
        for cx in (corner_r / 2)..(p.w - corner_r / 2) {
            let wave = (next_u64(&mut rng) % 100) as u32;
            if wave < 58 {
                rub_px(p, cx, crease_y, PAPER_FIBER, 24 + (wave % 18));
            }
        }
    }
}

/// Bakes gentle playtime patina into a cardboard case's spine picture (once in the `Pic` cache),
/// so well-loved classics are subtly recognisable right on the shelf.
pub fn apply_spine(p: &mut Pic, tier: PatinaTier, seed: u64) {
    if tier == PatinaTier::None || p.w < 6 || p.h < 16 {
        return;
    }
    p.changed();
    let classic = tier == PatinaTier::Classic;
    let unit = (p.h as f32 / 90.0).clamp(1.0, 3.0);
    let cap_h = ((if classic { 3.0 } else { 2.0 }) * unit).round().max(1.0) as i32;
    let cap_alpha = if classic { 108u32 } else { 58u32 };
    let edge_alpha = if classic { 68u32 } else { 36u32 };
    let mut rng = seed ^ 0xA24B_AED4_963E_E407;

    // Warm paper wear along the top and bottom spine caps.
    for dy in 0..cap_h {
        let fade = 100 - (dy * 70 / cap_h.max(1)) as u32;
        for x in 0..p.w {
            let edge_boost = if x < 2 || x >= p.w - 2 { 125 } else { 85 };
            let grain = 75 + (next_u64(&mut rng) % 35) as u32;
            let a = (cap_alpha * fade * edge_boost * grain) / (100 * 100 * 100);
            let color = if dy == 0 && classic { PAPER_CORE } else { PAPER_FIBER };
            rub_px(p, x, dy, color, a);
            rub_px(p, x, p.h - 1 - dy, PAPER_FIBER, a * 75 / 100);
        }
    }

    // Delicate vertical fold ticks on the left and right spine edges.
    let stride = (unit.round() as i32).max(1);
    let mut y = cap_h + 2;
    while y < p.h - cap_h - 2 {
        if next_u64(&mut rng) % 100 < if classic { 56 } else { 30 } {
            let run = (1 + (next_u64(&mut rng) % 3) as i32) * stride;
            let a = edge_alpha * (50 + (next_u64(&mut rng) % 45) as u32) / 100;
            let left = (next_u64(&mut rng) & 1) == 0;
            let x = if left { 0 } else { p.w - 1 };
            let x_in = if left { 1 } else { p.w - 2 };
            for ry in 0..run {
                rub_px(p, x, y + ry, PAPER_FIBER, a);
                if classic {
                    rub_px(p, x_in, y + ry, PAPER_FIBER, a / 2);
                }
            }
            y += run + stride * 2;
        } else {
            y += stride * 3;
        }
    }
}

#[inline]
fn edge_peak_fade(offset: i32, edge: i32) -> u32 {
    if edge <= 1 {
        100
    } else {
        (100 - offset * 65 / edge).max(20) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patina_tier_rules_and_shrink_wrap_guard() {
        // Under 15h: none.
        assert_eq!(PatinaTier::of(Medium::Snes, 14 * 3600, false), PatinaTier::None);
        // 15h..50h: Loved.
        assert_eq!(PatinaTier::of(Medium::Snes, 15 * 3600, false), PatinaTier::Loved);
        assert_eq!(PatinaTier::of(Medium::Gba, 20 * 3600, false), PatinaTier::Loved);
        // 50h+: Classic.
        assert_eq!(PatinaTier::of(Medium::Gb, 50 * 3600, false), PatinaTier::Classic);
        assert_eq!(PatinaTier::of(Medium::N64, 64 * 3600, false), PatinaTier::Classic);
        // Sealed in shrink-wrap: NEVER gets patina, even with high playtime.
        assert_eq!(PatinaTier::of(Medium::Snes, 80 * 3600, true), PatinaTier::None);
        // Plastic cases: NEVER get cardboard patina.
        assert_eq!(PatinaTier::of(Medium::Ps1, 80 * 3600, false), PatinaTier::None);
        assert_eq!(PatinaTier::of(Medium::MegaDrive, 80 * 3600, false), PatinaTier::None);
        assert_eq!(PatinaTier::of(Medium::Ds, 80 * 3600, false), PatinaTier::None);
    }

    #[test]
    fn patina_modifies_edge_pixels_and_preserves_interior() {
        let base_color = 0xff22_3344;
        let base = Pic::new(120, 90, base_color);
        let mut loved = base.clone();
        apply_front(&mut loved, PatinaTier::Loved, 42);
        let mut classic = base.clone();
        apply_front(&mut classic, PatinaTier::Classic, 42);
        let mut none = base.clone();
        apply_front(&mut none, PatinaTier::None, 42);

        assert_eq!(none.px, base.px, "PatinaTier::None must leave pixels untouched");

        let count_diff = |a: &Pic, b: &Pic| a.px.iter().zip(&b.px).filter(|(x, y)| x != y).count();
        let loved_diff = count_diff(&base, &loved);
        let classic_diff = count_diff(&base, &classic);
        assert!(loved_diff > 20, "Loved patina must visibly lighten corner/edge pixels");
        assert!(classic_diff > loved_diff, "Classic patina must cover more edge area than Loved");

        // Interior artwork (centre 60%) must remain completely untouched.
        for y in 20..70 {
            for x in 25..95 {
                assert_eq!(classic.get(x, y), base_color, "Patina must never dirty the interior artwork at ({x},{y})");
            }
        }
    }

    #[test]
    fn tilt_glint_moves_with_angle_and_stops_at_rest() {
        assert!(tilt_glint(Medium::Ps1, false, 0.0, false).is_none());
        assert!(tilt_glint(Medium::Ps1, false, 1.0, false).is_none());
        let g1 = tilt_glint(Medium::Ps1, false, 0.25, false).expect("glint at 0.25");
        let g2 = tilt_glint(Medium::Ps1, false, 0.50, false).expect("glint at 0.50");
        let g3 = tilt_glint(Medium::Ps1, false, 0.75, false).expect("glint at 0.75");
        assert!(g1.pos < g2.pos && g2.pos < g3.pos, "glint streak must travel across the case as angle changes");
        assert!(g2.strength >= g1.strength && g2.strength >= g3.strength, "glint peaks near mid-turn");

        // Unsealed cardboard without foil has no plastic glint, while sealed cardboard film does.
        assert!(tilt_glint(Medium::Gba, false, 0.5, false).is_none());
        assert!(tilt_glint(Medium::Gba, true, 0.5, false).is_some());
        let foil = tilt_glint(Medium::Snes, false, 0.5, true).expect("gold foil glint");
        assert_eq!(foil.tint, GOLD_FOIL_GLINT);
    }

    #[test]
    fn prepared_glint_matches_reference_and_rejects_most_pixels() {
        let mut total = 0usize;
        let mut inside_band = 0usize;
        for step in [0.2f32, 0.5, 0.8] {
            let g = tilt_glint(Medium::Ps1, false, step, false).expect("glint");
            let pg = g.prepare();
            for iy in 0..=100 {
                let v = iy as f32 / 100.0;
                for ix in 0..=100 {
                    let u = ix as f32 / 100.0;
                    total += 1;
                    if pg.hits(u, v) {
                        inside_band += 1;
                    }
                    let ref_a = glint_strength(g, u, v);
                    let fast_a = pg.strength(u, v);
                    assert!(ref_a.abs_diff(fast_a) <= 1, "u={u} v={v}: ref={ref_a} fast={fast_a}");
                    if !pg.hits(u, v) {
                        assert_eq!(ref_a, 0, "band rejection must never skip a lit pixel");
                    }
                }
            }
        }
        // The diagonal glint band covers well under 40% of the case front across turns.
        assert!(inside_band * 10 < total * 4, "band should reject >60% of pixels ({inside_band}/{total})");
    }
}
