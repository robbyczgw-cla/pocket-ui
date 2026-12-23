//! Gentle wear on well-played cardboard boxes, as the big pocket-ui's `case_patina` paints it: softly rubbed corners
//! and flap edges from 15 hours of play, a little more from 50. Baked once into the case's front and spine when the
//! picture is made (its tier is part of the picture's cache key), so scrolling costs nothing. Never on a sealed game,
//! never on plastic cases, never over the art in the middle (stickers and lettering are painted after it).
//!
//! The tier a game reached is kept (`patina.json` in the app's data, a few bytes per worn game): a game that drops out
//! of Recent does not look new again. A clock or count the shelf cannot trust leaves the case as it is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pocket_ui::cabinet_art::Pic;
use pocket_ui::gfx::mix;
use pocket_ui::media::Medium;

/// Playtime for gentle edge patina on cardboard boxes (15 hours).
pub const LOVED_SECS: u64 = 15 * 3600;
/// Playtime for deeper classic patina (50 hours).
pub const CLASSIC_SECS: u64 = 50 * 3600;

/// Warm archival cream paper fiber revealed softly along rubbed cardboard edges.
const PAPER_FIBER: u32 = 0xE8D8BC;
/// Warm paper core along high-wear corner tips.
const PAPER_CORE: u32 = 0xF4E7CF;

/// How much wear a cardboard case has earned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PatinaTier {
    #[default]
    None,
    /// 15 hours or more.
    Loved,
    /// 50 hours or more.
    Classic,
}

impl PatinaTier {
    /// The tier for `medium` with `play_secs` played; sealed games and plastic cases never wear.
    pub fn of(medium: Medium, play_secs: u64, sealed: bool) -> PatinaTier {
        if sealed || !is_cardboard(medium) {
            PatinaTier::None
        } else if play_secs >= CLASSIC_SECS {
            PatinaTier::Classic
        } else if play_secs >= LOVED_SECS {
            PatinaTier::Loved
        } else {
            PatinaTier::None
        }
    }

    pub fn bits(self) -> u8 {
        self as u8
    }

    fn from_bits(b: u8) -> PatinaTier {
        match b {
            1 => PatinaTier::Loved,
            2 => PatinaTier::Classic,
            _ => PatinaTier::None,
        }
    }
}

/// Printed cardboard boxes (SNES, N64, NES, GB, GBA).
pub fn is_cardboard(medium: Medium) -> bool {
    matches!(medium, Medium::Snes | Medium::N64 | Medium::Nes | Medium::Gb | Medium::Gba)
}

/// The highest tier each game reached, kept on the card (`patina.json`).
#[derive(Default)]
pub struct Kept {
    file: Option<PathBuf>,
    tiers: BTreeMap<PathBuf, u8>,
}

impl Kept {
    pub fn load(data_dir: &Path) -> Kept {
        let file = data_dir.join("patina.json");
        let tiers = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Kept { file: Some(file), tiers }
    }

    /// The tier the case shows: the higher of what it reached before and `now`. A higher one is written at once (it is
    /// rare: twice in a game's life at most).
    pub fn tier(&mut self, rom: &Path, now: PatinaTier) -> PatinaTier {
        let kept = PatinaTier::from_bits(self.tiers.get(rom).copied().unwrap_or(0));
        if now <= kept {
            return kept;
        }
        self.tiers.insert(rom.to_path_buf(), now.bits());
        if let Some(f) = &self.file {
            if let Ok(bytes) = serde_json::to_vec(&self.tiers) {
                let _ = pocket_ui::fsutil::write_atomic(f, &bytes);
            }
        }
        now
    }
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
    fn tiers_need_cardboard_and_play_time_and_never_wear_a_sealed_game() {
        assert_eq!(PatinaTier::of(Medium::Snes, 14 * 3600, false), PatinaTier::None);
        assert_eq!(PatinaTier::of(Medium::Gba, 15 * 3600, false), PatinaTier::Loved);
        assert_eq!(PatinaTier::of(Medium::Gb, 50 * 3600, false), PatinaTier::Classic);
        assert_eq!(PatinaTier::of(Medium::Snes, 80 * 3600, true), PatinaTier::None);
        assert_eq!(PatinaTier::of(Medium::Ps1, 80 * 3600, false), PatinaTier::None);
        assert_eq!(PatinaTier::of(Medium::MegaDrive, 80 * 3600, false), PatinaTier::None);
    }

    #[test]
    fn patina_rubs_the_edges_and_never_the_middle() {
        let base_color = 0xff22_3344;
        let base = Pic::new(120, 90, base_color);
        let (mut loved, mut classic, mut none) = (base.clone(), base.clone(), base.clone());
        apply_front(&mut loved, PatinaTier::Loved, 42);
        apply_front(&mut classic, PatinaTier::Classic, 42);
        apply_front(&mut none, PatinaTier::None, 42);
        assert_eq!(none.px, base.px);
        let diff = |a: &Pic| a.px.iter().zip(&base.px).filter(|(x, y)| x != y).count();
        assert!(diff(&loved) > 20 && diff(&classic) > diff(&loved));
        for y in 20..70 {
            for x in 25..95 {
                assert_eq!(classic.get(x, y), base_color, "the art in the middle at ({x},{y})");
            }
        }
        let mut spine = Pic::new(18, 120, base_color);
        apply_spine(&mut spine, PatinaTier::Classic, 7);
        assert!(spine.px.iter().zip(&Pic::new(18, 120, base_color).px).any(|(a, b)| a != b));
        // The middle of the spine, where its title is, stays.
        for y in 20..100 {
            for x in 3..15 {
                assert_eq!(spine.get(x, y), base_color);
            }
        }
    }

    /// A game that falls out of Recent keeps the wear it earned; a lower count never takes it away.
    #[test]
    fn the_highest_tier_stays_after_the_time_is_gone() {
        let d = std::env::temp_dir().join(format!("mini-patina-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let rom = Path::new("/mnt/SDCARD/Roms/GBA/Golden Sun.gba");
        let mut k = Kept::load(&d);
        assert_eq!(k.tier(rom, PatinaTier::None), PatinaTier::None);
        assert_eq!(k.tier(rom, PatinaTier::Loved), PatinaTier::Loved);
        let mut again = Kept::load(&d);
        assert_eq!(again.tier(rom, PatinaTier::None), PatinaTier::Loved, "kept on the card");
        assert_eq!(again.tier(rom, PatinaTier::Classic), PatinaTier::Classic);
        assert_eq!(Kept::load(&d).tier(rom, PatinaTier::Loved), PatinaTier::Classic);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
