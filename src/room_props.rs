//! What the Shelf and the Cabinet stand on their boards after the cases: the plant at its stage, the framed "100 %" with
//! its words, and which decorations a shelf shows (`room_deco` says what was earned). Shared by the Linux app
//! (`app_room_extras`) and the Android app; pure apart from the picture cache the caller keeps.

use std::collections::HashMap;
use std::rc::Rc;

use crate::cabinet_art::Pic;
use crate::gfx::Canvas;
use crate::media::{self, Prop};
use crate::room_deco::Earned;
use crate::text::{Face, Text};

/// The picture cache of [`prop_pic`]: per (prop, scale x 100).
pub type PropPics = HashMap<(Prop, i32), Rc<Pic>>;

/// The picture of `prop` at scale `f` (screen pixels a template pixel) with what was earned: the plant at its stage;
/// the framed "100 %" with its words. Made once per prop and scale.
pub fn prop_pic(pics: &mut PropPics, text: &mut Text, prop: Prop, earned: &Earned, f: f32) -> Rc<Pic> {
    let prop = prop.grown(earned.plant);
    let key = (prop, (f * 100.0) as i32);
    if let Some(p) = pics.get(&key) {
        return p.clone();
    }
    let mut pic = if (f - media::SHELF_SCALE).abs() < 0.01 { prop.pic().clone() } else { media::rescaled(prop.pic(), f / media::SHELF_SCALE) };
    if prop == Prop::Hundred {
        hundred_words(text, &mut pic);
    }
    let pic = Rc::new(pic);
    if pics.len() > 40 {
        pics.clear();
    }
    pics.insert(key, pic.clone());
    pic
}

/// "100 %" painted on the framed paper's empty middle.
pub fn hundred_words(text: &mut Text, pic: &mut Pic) {
    let (px, py, pw, ph, png_w) = media::FRAME_PAPER;
    let k = pic.w as f32 / png_w as f32;
    let (x0, y0, w, h) = ((px as f32 * k) as i32, (py as f32 * k) as i32, (pw as f32 * k) as i32, (ph as f32 * k) as i32);
    if w > 4 && h > 4 && x0 + w <= pic.w && y0 + h <= pic.h {
        let paper = pic.px[((y0 + h / 2) * pic.w + x0 + w / 2) as usize] & 0xff_ffff;
        let mut buf = vec![paper; (w * h) as usize];
        let fit = {
            let mut c = Canvas::new(&mut buf, w as u32, h as u32);
            let _fixed = crate::type_scale::fixed();
            let fit = hundred_fit(text, w, h);
            if let Some((words, size)) = fit {
                let tw = text.width(Face::Title, size, words);
                text.draw(&mut c, Face::Title, size, (w - tw) / 2, h / 2 + size as i32 * 7 / 20, 0x5a3a1e, words);
            }
            fit
        };
        if fit.is_none() {
            hundred_digits(&mut buf, w, h, 0x5a3a1e);
        }
        for y in 0..h {
            for x in 0..w {
                pic.px[((y0 + y) * pic.w + x0 + x) as usize] = 0xff00_0000 | buf[(y * w + x) as usize];
            }
        }
    }
}

/// The words and size for a paper `w` x `h` pixels wide: "100 %" as large as fits, else "100%"; None when neither fits
/// (the Retro letters are wide and stop shrinking at their pixel size: on screens under 900 lines the paper is about 32
/// pixels, and "100 %" drawn there anyway lost both ends and read "00"): then [`hundred_digits`] paint it.
pub fn hundred_fit(text: &mut Text, w: i32, h: i32) -> Option<(&'static str, u32)> {
    let start = ((h as f32 * 0.8) as u32).max(5);
    for (words, min) in [("100 %", 7), ("100%", 6)] {
        let mut size = start;
        while size > min && text.width(Face::Title, size, words) > w - 2 {
            size -= 1;
        }
        if text.width(Face::Title, size, words) <= w - 2 {
            return Some((words, size));
        }
    }
    None
}

/// "100" in pixel digits (3 x 5, a pixel apart) as large as fits `w` x `h` with a pixel to spare: their width.
pub fn hundred_digits(buf: &mut [u32], w: i32, h: i32, ink: u32) -> i32 {
    const D: [&str; 2] = ["010110010010111", "111101101101111"];
    let k = ((w - 2) / 11).min(h * 6 / 10 / 5).max(1);
    let (dw, dh) = (11 * k, 5 * k);
    let (x0, y0) = ((w - dw) / 2, (h - dh) / 2);
    for (i, d) in [D[0], D[1], D[1]].iter().enumerate() {
        for (j, bit) in d.bytes().enumerate() {
            if bit == b'1' {
                let (cx, cy) = (x0 + (i as i32 * 4 + j as i32 % 3) * k, y0 + (j as i32 / 3) * k);
                for y in cy..cy + k {
                    for x in cx..cx + k {
                        if (0..w).contains(&x) && (0..h).contains(&y) {
                            buf[(y * w + x) as usize] = ink;
                        }
                    }
                }
            }
        }
    }
    dw
}

/// The decorations a shelf of `system` (None: not a system's shelf) shows after its bookend, most important first:
/// its figurine, then where `awards` (the Shelf look's single row; the Cabinet's first shelf with room for them) the
/// trophy and the framed "100 %", or with Trophies on (`earned.cups` not empty) the cups of the system's games instead,
/// best first (the Cabinet's other shelves then show neither: its cups stand on the Trophies shelf). Whatever doesn't fit
/// whole is left out by the caller (`room_deco::place`), so nothing ever stands over a case.
pub fn deco_for(earned: &Earned, system: Option<&str>, awards: bool) -> Vec<Prop> {
    let mut out = Vec::new();
    if let Some(f) = system.and_then(|s| earned.figure(s)) {
        out.push(Prop::Figure(f));
    }
    if !awards {
        return out;
    }
    if !earned.cups.is_empty() {
        if let Some(s) = system {
            out.extend(earned.cups_of(s).map(|c| Prop::Cup(c.tier)));
        }
        return out;
    }
    if earned.trophy {
        out.push(Prop::Trophy);
    }
    if earned.hundred {
        out.push(Prop::Hundred);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_deco::Figure;

    /// The framed "100 %" read "00" at 640x480 and 1024x768 (shelf scale 1.7, Retro letters): the words never run past
    /// the paper, in every style, at both shelf scales, and still say 100.
    #[test]
    fn the_framed_hundred_fits_its_paper_in_every_style_and_scale() {
        let mut text = Text::new();
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for f in [media::SHORT_SHELF_SCALE, media::SHELF_SCALE] {
                let pic = media::rescaled(Prop::Hundred.pic(), f / media::SHELF_SCALE);
                let (_, _, pw, ph, png_w) = media::FRAME_PAPER;
                let k = pic.w as f32 / png_w as f32;
                let (w, h) = ((pw as f32 * k) as i32, (ph as f32 * k) as i32);
                match hundred_fit(&mut text, w, h) {
                    Some((words, size)) => {
                        assert!(words.starts_with("100"), "{style:?} {f}");
                        assert!(text.width(Face::Title, size, words) <= w - 2, "{style:?} {letters:?} at {f}: {words:?} {size}px wider than the paper ({w})");
                    }
                    None => {
                        let mut buf = vec![0u32; (w * h) as usize];
                        let dw = hundred_digits(&mut buf, w, h, 1);
                        assert!(dw <= w - 2 && dw >= 11, "{style:?} {letters:?} at {f}: the digits fit ({dw} of {w})");
                        // The left "1" and the last "0" are both there: not cut to "00".
                        let col = |x: i32| (0..h).any(|y| buf[(y * w + x) as usize] == 1);
                        assert!(col((w - dw) / 2 + dw * 1 / 11) && col((w - dw) / 2 + dw - 1), "{style:?} at {f}: all of 100");
                    }
                }
            }
        }
    }

    #[test]
    fn cups_take_the_awards_place_on_their_systems_shelf() {
        use crate::trophies::{Cup, Tier};
        let cup = |system: &str, rom: &str, tier| Cup { system: system.into(), rom: rom.into(), name: rom.into(), tier, updated: 1 };
        let e = Earned {
            plant: 1,
            trophy: true,
            hundred: true,
            figures: vec!["snes".into()],
            cups: vec![cup("snes", "a", Tier::Gold), cup("snes", "b", Tier::Bronze), cup("gba", "c", Tier::Silver)],
        };
        assert_eq!(
            deco_for(&e, Some("snes"), true),
            vec![Prop::Figure(Figure::of("snes")), Prop::Cup(Tier::Gold), Prop::Cup(Tier::Bronze)]
        );
        assert_eq!(deco_for(&e, Some("gba"), true), vec![Prop::Cup(Tier::Silver)]);
        assert_eq!(deco_for(&e, None, true), vec![], "no room trophy beside the cups");
        assert_eq!(deco_for(&e, Some("gba"), false), vec![]);
    }

    #[test]
    fn awards_go_only_where_asked_and_the_figurine_first() {
        let e = Earned { plant: 1, trophy: true, hundred: true, figures: vec!["snes".into()], cups: Vec::new() };
        assert_eq!(deco_for(&e, Some("snes"), true), vec![Prop::Figure(Figure::of("snes")), Prop::Trophy, Prop::Hundred]);
        assert_eq!(deco_for(&e, Some("gba"), false), vec![]);
        assert_eq!(deco_for(&e, None, true), vec![Prop::Trophy, Prop::Hundred]);
        assert_eq!(deco_for(&Earned { plant: 2, ..Default::default() }, Some("snes"), true), vec![]);
    }
}
