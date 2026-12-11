//! Collector's "Fan Edition" obi banderole for soft-patched games without a custom cover.
//!
//! Painted across the bottom edge of a case's cover artwork (shelf, cabinet, game box) and on the
//! game card's cover or header pill so fan translations and ROM hacks look intentional and
//! collectible in both dark and light themes and in both Barlow and Retro type styles.

use crate::cabinet_art::Pic;
use crate::gfx::Canvas;
use crate::text::{Face, Text};
use crate::type_scale;

/// Label shown on the collector's banderole (translated through `i18n` at paint time).
pub const LABEL: &str = "Fan Edition";

/// Warm espresso-ink body: AAA contrast against cream lettering over any cover artwork or theme.
const BAND_BG: u32 = 0x22_1d_19;
/// Warm antique brass-gold top trim and collector's diamond ornaments.
const GOLD_BRIGHT: u32 = 0xe0_ad_4e;
/// Subtle gold bottom hairline.
const GOLD_DIM: u32 = 0x8f_6b_2e;
/// Warm parchment-cream lettering.
const CREAM_INK: u32 = 0xf6_ef_e2;
/// Soft shadow lifting the banderole off the artwork behind it.
const SHADOW: u32 = 0x10_0c_09;

fn display_label(text: &Text) -> String {
    if text.translating() {
        crate::i18n::tr(LABEL)
    } else {
        LABEL.to_string()
    }
}

/// Paints a small rotated diamond ornament centered at `(cx, cy)` with half-radius `r` on a `Pic`.
fn diamond_pic(p: &mut Pic, cx: i32, cy: i32, r: i32, color: u32, alpha: u32) {
    for dy in -r..=r {
        let span = r - dy.abs();
        for dx in -span..=span {
            p.blend(cx + dx, cy + dy, color, alpha);
        }
    }
}

/// Paints a small rotated diamond ornament centered at `(cx, cy)` with half-radius `r` on a `Canvas`.
fn diamond_canvas(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32) {
    for dy in -r..=r {
        let span = r - dy.abs();
        c.rect(cx - span, cy + dy, span * 2 + 1, 1, color);
    }
}

/// Paints the warm "Fan Edition" obi banderole along the bottom edge of `label` (`(lx, ly, lw, lh)`)
/// on a case front `Pic`. Returns the painted rectangle so case stickers keep clear of it.
pub fn on_front(text: &mut Text, p: &mut Pic, label: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (lx, ly, lw, lh) = label;
    if lw < 18 || lh < 24 {
        return None;
    }
    let band_h = if lh >= 160 {
        (lh / 8).clamp(26, 40)
    } else if lh >= 72 {
        (lh / 7).clamp(16, 26)
    } else {
        (lh / 6).clamp(8, 15)
    };
    let band_y = ly + lh - band_h;
    // Soft lift shadow directly above the banderole.
    for row in 0..2 {
        let alpha = if row == 0 { 42 } else { 88 };
        let sy = band_y - 2 + row;
        if sy >= ly {
            for x in lx..lx + lw {
                p.blend(x, sy, SHADOW, alpha);
            }
        }
    }
    // Warm espresso-ink band body.
    for y in band_y..band_y + band_h {
        for x in lx..lx + lw {
            p.blend(x, y, BAND_BG, 238);
        }
    }
    // Gold top trim (2 px on full bands, 1 px on compact shelf thumbnails).
    let trim_h = if band_h >= 20 { 2 } else { 1 };
    for y in band_y..band_y + trim_h {
        for x in lx..lx + lw {
            p.blend(x, y, GOLD_BRIGHT, 248);
        }
    }
    // Subtle gold bottom hairline.
    if band_h >= 12 {
        for x in lx..lx + lw {
            p.blend(x, band_y + band_h - 1, GOLD_DIM, 185);
        }
    }
    let cy = band_y + trim_h + (band_h - trim_h) / 2;
    if band_h >= 18 && lw >= 64 {
        let word = display_label(text);
        let _fixed = type_scale::fixed();
        text.literal(|text| {
            let max_px = (band_h * 64 / 100).max(12) as u32;
            let pad_x = (lw / 14).clamp(6, 14);
            let max_tw = (lw - 2 * pad_x).max(20);
            let size = [24u32, 21, 18, 15, 13]
                .into_iter()
                .find(|&s| s <= max_px && text.width(Face::Title, s, &word) <= max_tw)
                .unwrap_or(13.min(max_px).max(12));
            let fitted = text.fit(Face::Title, size, &word, max_tw);
            let tw = text.width(Face::Title, size, &fitted).clamp(1, max_tw);
            let bh = (size as i32 * 3 / 2).max(1);
            let mut buf = vec![0u32; (tw * bh) as usize];
            {
                let mut scratch = Canvas::new(&mut buf, tw as u32, bh as u32);
                text.draw(&mut scratch, Face::Title, size, 0, size as i32, 0xffffff, &fitted);
            }
            let tx = lx + (lw - tw) / 2;
            let top = cy - size as i32 * 13 / 20;
            for ty in 0..bh {
                for tx2 in 0..tw {
                    let a = buf[(ty * tw + tx2) as usize] & 0xff;
                    if a != 0 {
                        p.blend(tx + tx2, top + ty, CREAM_INK, a);
                    }
                }
            }
            // Small gold collector's diamond ornaments flanking the centered label when there is room.
            if lw - tw >= 32 {
                let r = if band_h >= 26 { 2 } else { 1 };
                let gap = (r + 7).min((lw - tw) / 4);
                diamond_pic(p, tx - gap, cy, r, GOLD_BRIGHT, 230);
                diamond_pic(p, tx + tw + gap, cy, r, GOLD_BRIGHT, 230);
            }
        });
    } else {
        // Compact shelf thumbnail: centered gold diamond accent on the warm obi band.
        let r = if band_h >= 12 { 2 } else { 1 };
        diamond_pic(p, lx + lw / 2, cy, r, GOLD_BRIGHT, 235);
    }
    Some((lx, band_y, lw, band_h))
}

/// Paints the "Fan Edition" obi banderole along the bottom of a cover thumbnail on a `Canvas`
/// (game card label and info page).
pub fn on_card_cover(c: &mut Canvas, text: &mut Text, rect: (i32, i32, i32, i32)) {
    let (x, y, w, h) = rect;
    if w < 36 || h < 48 {
        return;
    }
    let word = display_label(text);
    let _fixed = type_scale::fixed();
    let band_h = (h / 6).clamp(26, 36);
    let band_y = y + h - band_h;
    c.rect(x, band_y, w, band_h, BAND_BG);
    c.rect(x, band_y, w, 2, GOLD_BRIGHT);
    c.rect(x, band_y + band_h - 1, w, 1, GOLD_DIM);
    text.literal(|text| {
        let max_tw = (w - 16).max(20);
        let size = [20u32, 18, 16, 14, 13]
            .into_iter()
            .find(|&s| s as i32 <= band_h * 58 / 100 && text.width(Face::Title, s, &word) <= max_tw)
            .unwrap_or(13);
        let fitted = text.fit(Face::Title, size, &word, max_tw);
        let tw = text.width(Face::Title, size, &fitted);
        let tx = x + (w - tw) / 2;
        let cy = band_y + 2 + (band_h - 3) / 2;
        let baseline = cy + size as i32 * 7 / 20;
        text.draw(c, Face::Title, size, tx, baseline, CREAM_INK, &fitted);
        if w - tw >= 28 {
            let r = if band_h >= 28 { 2 } else { 1 };
            let gap = (r + 6).min((w - tw) / 4);
            diamond_canvas(c, tx - gap, cy, r, GOLD_BRIGHT);
            diamond_canvas(c, tx + tw + gap, cy, r, GOLD_BRIGHT);
        }
    });
}

/// Measures the compact "Fan Edition" pill painted on the game card when no cover thumbnail is shown.
pub fn badge_pill_size(text: &mut Text, max_w: i32) -> (i32, i32) {
    let word = display_label(text);
    let px = 21u32;
    let h = (type_scale::px(px) as i32 + 16).clamp(32, 48);
    let tw = text.literal(|text| text.width(Face::Title, px, &word));
    let w = (tw + 38).min(max_w.max(60));
    (w, h)
}

/// Paints a compact warm "Fan Edition" collector's badge pill at `(x, y)` on the game card label
/// when there is no cover thumbnail.
pub fn paint_badge_pill(c: &mut Canvas, text: &mut Text, x: i32, y: i32, max_w: i32) -> (i32, i32) {
    let word = display_label(text);
    let px = 21u32;
    let (w, h) = badge_pill_size(text, max_w);
    crate::retro::pill(c, x, y, w, h, 8, BAND_BG);
    // Warm gold top accent bar inside the badge.
    c.rect(x + 2, y, w - 4, 2, GOLD_BRIGHT);
    c.rect(x + 2, y + h - 1, w - 4, 1, GOLD_DIM);
    let cy = y + h / 2;
    diamond_canvas(c, x + 13, cy, 3, GOLD_BRIGHT);
    text.literal(|text| {
        let fitted = text.fit(Face::Title, px, &word, (w - 32).max(20));
        let baseline = cy + type_scale::px(px) as i32 * 7 / 20;
        text.draw(c, Face::Title, px, x + 24, baseline, CREAM_INK, &fitted);
    });
    (w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obi_band_paints_distinct_gold_and_cream_pixels_over_light_and_dark_artwork() {
        let mut text = Text::new();
        for bg in [0xff_f5_f0_e6u32, 0xff_10_12_16u32] {
            let mut pic = Pic::new(220, 300, bg);
            let rect = on_front(&mut text, &mut pic, (10, 10, 200, 280)).expect("band painted");
            assert_eq!(rect.0, 10);
            assert_eq!(rect.2, 200);
            assert!(rect.3 >= 26 && rect.3 <= 40, "proportional obi height: {}", rect.3);
            assert_eq!(rect.1 + rect.3, 290, "flush with bottom of artwork");
            // Verify gold trim, dark espresso body, and bright cream text pixels all exist inside the band.
            let mut has_gold = false;
            let mut has_dark = false;
            let mut has_cream = false;
            for y in rect.1..rect.1 + rect.3 {
                for x in rect.0..rect.0 + rect.2 {
                    let px = pic.px[(y * pic.w + x) as usize] & 0xff_ffff;
                    let (r, g, b) = ((px >> 16) & 0xff, (px >> 8) & 0xff, px & 0xff);
                    if r > 180 && g > 130 && b < 110 { has_gold = true; }
                    if r < 60 && g < 55 && b < 50 { has_dark = true; }
                    if r > 200 && g > 195 && b > 180 { has_cream = true; }
                }
            }
            assert!(has_gold && has_dark && has_cream, "bg={bg:#x}: gold={has_gold} dark={has_dark} cream={has_cream}");
        }
    }

    #[test]
    fn card_cover_and_pill_render_without_panicking_in_normal_and_large_text() {
        let mut text = Text::new();
        for scale in [crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
            crate::type_scale::set(scale);
            let mut buf = vec![0x00_f3_ef_e7u32; 600 * 300];
            let mut c = Canvas::new(&mut buf, 600, 300);
            on_card_cover(&mut c, &mut text, (380, 12, 200, 276));
            let (pw, ph) = paint_badge_pill(&mut c, &mut text, 20, 20, 260);
            assert!(pw > 60 && pw <= 260 && ph >= 32);
        }
        crate::type_scale::set(crate::type_scale::TextSize::Normal);
    }
}
