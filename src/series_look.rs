//! The shelf by series' own pictures (docs/SERIES-SHELF.md "Its cover and its spine"): a series' front is a small stack
//! of the cases of its games that have box art. Pure pictures and choices; the App picks the games and covers
//! (`app_cabinet`, `App::series_front`), made once and kept.
//!
//! - **Which games** (`ranked`): the series' key games first, as `series_facts` lists them, then the rest in shelf
//!   order (release year); one title on two systems once. The cover shows the first [`COLLAGE_MAX`] of them with box art.
//! - **The cover** (`collage`): none with box art, the series' plain front as before; one, that game's case alone;
//!   two to four, their cases leaning a little, one over the other, the first in front.

use crate::cabinet_art::Pic;
use crate::connections::{key, Kind};

/// The most cases on a series' cover.
pub const COLLAGE_MAX: usize = 4;

/// The widest a case of a stack of two or more is, a share of the cover's width: the ones behind still show.
pub const CASE_SHARE: f32 = 0.52;

/// A series' games in the order its cover takes them: its key games (`key_games`, as the facts list them)
/// first, every edition of each, then the others in shelf order. `names`: the games in shelf order. A title on two systems
/// is told apart where the cover is made (`title_key`): the first edition with box art counts.
pub fn ranked(names: &[&str], key_games: &[&str]) -> Vec<usize> {
    let keys: Vec<String> = names.iter().map(|n| key(Kind::Series, n)).collect();
    let mut out: Vec<usize> = Vec::with_capacity(names.len());
    let mut taken = vec![false; names.len()];
    for k in key_games {
        let k = key(Kind::Series, k);
        for (i, g) in keys.iter().enumerate() {
            if !taken[i] && *g == k {
                taken[i] = true;
                out.push(i);
            }
        }
    }
    out.extend((0..names.len()).filter(|&i| !taken[i]));
    out
}

/// A game's title as a cover's cases tell them apart: one title on two systems is one case.
pub fn title_key(name: &str) -> String {
    key(Kind::Series, name)
}

/// The games a series' cover shows: the first [`COLLAGE_MAX`] of `ranked` that have box art (`has_cover`, asked in
/// that order and no further than needed), one per title (`title`: a title's second edition with box art is not a second
/// case; its first edition without box art leaves room for it).
pub fn cover_games(ranked: &[usize], title: impl Fn(usize) -> String, mut has_cover: impl FnMut(usize) -> bool) -> Vec<usize> {
    let mut out = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    for &i in ranked {
        if out.len() == COLLAGE_MAX {
            break;
        }
        let t = title(i);
        if titles.contains(&t) || !has_cover(i) {
            continue;
        }
        titles.push(t);
        out.push(i);
    }
    out
}

/// How each case of a cover of `n` lies: its middle across the cover (a share of the width), how much higher than the
/// lowest it stands (a share of the height) and its angle in degrees. The first is in front, on the left.
fn poses(n: usize) -> &'static [(f32, f32, f32)] {
    match n {
        0 | 1 => &[(0.5, 0.0, 0.0)],
        2 => &[(0.36, 0.0, -3.5), (0.66, 0.05, 4.0)],
        3 => &[(0.31, 0.0, -4.0), (0.52, 0.06, 1.0), (0.71, 0.02, 5.0)],
        _ => &[(0.28, 0.0, -4.5), (0.43, 0.07, -1.0), (0.59, 0.03, 2.5), (0.74, 0.08, 5.5)],
    }
}

/// A series' cover `w` x `h`: the cases (`fronts`, each a game's front with its cover, in [`ranked`] order) stacked as
/// they would lie on a table, leaning a little and overlapping, the first in front, each with a soft shadow; see-through
/// round them. One case stands straight in the middle, as large as fits. Made once per series and size (the App keeps it).
pub fn collage(fronts: &[&Pic], w: i32, h: i32) -> Pic {
    let mut out = Pic::new(w.max(1), h.max(1), 0);
    let n = fronts.len().min(COLLAGE_MAX);
    if n == 0 {
        return out;
    }
    let poses = poses(n);
    // Each case as large as lets the stack keep inside the cover: its height a share of the cover's, its width at most
    // the room the fan leaves.
    let (tall, wide) = if n == 1 { (1.0, 1.0) } else { (0.80, CASE_SHARE) };
    let mut placed = Vec::with_capacity(n);
    for (k, front) in fronts.iter().take(n).enumerate() {
        let (cx, up, deg) = poses[k];
        let s = (h as f32 * tall / front.h.max(1) as f32).min(w as f32 * wide / front.w.max(1) as f32);
        let (cw, ch) = (front.w as f32 * s, front.h as f32 * s);
        // Its foot on the cover's bottom, a little higher for the ones behind; room for the turn's corners.
        let margin = if n == 1 { 0.0 } else { h as f32 * 0.04 };
        let cy = h as f32 - margin - ch / 2.0 - up * h as f32;
        let (lo, hi) = (cw / 2.0 + margin, w as f32 - cw / 2.0 - margin);
        let cx = if lo <= hi { (cx * w as f32).clamp(lo, hi) } else { w as f32 / 2.0 };
        placed.push((front, cx, cy, s, deg.to_radians()));
    }
    // The last behind, the first in front.
    for &(front, cx, cy, s, a) in placed.iter().rev() {
        // Its shadow (one case too: the series' front casts no case's shadow of its own, `App::series_stacked`).
        let s_shadow = if n == 1 { s * 0.97 } else { s };
        draw_turned(&mut out, front, (cx + h as f32 * 0.012, cy + h as f32 * 0.018 * if n == 1 { 0.5 } else { 1.0 }), s_shadow, a, Some(0x60));
        draw_turned(&mut out, front, (cx, cy), s, a, None);
    }
    out
}

/// `p` scaled by `s` and turned by `a` (radians, clockwise) round (cx, cy), laid over `out` (straight alpha, sampled
/// between its pixels). `shadow`: only its outline in black at that strength, for the case's shadow.
fn draw_turned(out: &mut Pic, p: &Pic, (cx, cy): (f32, f32), s: f32, a: f32, shadow: Option<u32>) {
    if p.w <= 0 || p.h <= 0 || s <= 0.0 {
        return;
    }
    let (sin, cos) = a.sin_cos();
    let (hw, hh) = (p.w as f32 * s / 2.0, p.h as f32 * s / 2.0);
    let ext_x = hw * cos.abs() + hh * sin.abs();
    let ext_y = hw * sin.abs() + hh * cos.abs();
    let (x0, x1) = (((cx - ext_x).floor() as i32).max(0), ((cx + ext_x).ceil() as i32).min(out.w));
    let (y0, y1) = (((cy - ext_y).floor() as i32).max(0), ((cy + ext_y).ceil() as i32).min(out.h));
    out.changed();
    for y in y0..y1 {
        for x in x0..x1 {
            // Back into the picture's pixels: turned the other way, then unscaled.
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let u = (dx * cos + dy * sin) / s + p.w as f32 / 2.0 - 0.5;
            let v = (-dx * sin + dy * cos) / s + p.h as f32 / 2.0 - 0.5;
            if u < -1.0 || v < -1.0 || u > p.w as f32 || v > p.h as f32 {
                continue;
            }
            let src = sample(p, u, v);
            let src = match shadow {
                Some(k) => ((src >> 24) * k / 255) << 24,
                None => src,
            };
            let i = (y * out.w + x) as usize;
            out.px[i] = over(out.px[i], src);
        }
    }
}

/// `p` at (u, v), between its pixels (bilinear, straight alpha weighted by coverage); see-through outside it.
fn sample(p: &Pic, u: f32, v: f32) -> u32 {
    let (x0, y0) = (u.floor() as i32, v.floor() as i32);
    let (fx, fy) = (u - x0 as f32, v - y0 as f32);
    let px = |x: i32, y: i32| if x < 0 || y < 0 || x >= p.w || y >= p.h { 0 } else { p.px[(y * p.w + x) as usize] };
    let mut acc = [0f32; 4];
    for (x, y, wt) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x0 + 1, y0, fx * (1.0 - fy)), (x0, y0 + 1, (1.0 - fx) * fy), (x0 + 1, y0 + 1, fx * fy)] {
        let c = px(x, y);
        let a = (c >> 24) as f32 * wt;
        acc[0] += a;
        acc[1] += (c >> 16 & 0xff) as f32 * a;
        acc[2] += (c >> 8 & 0xff) as f32 * a;
        acc[3] += (c & 0xff) as f32 * a;
    }
    if acc[0] < 0.5 {
        return 0;
    }
    let ch = |v: f32| ((v / acc[0]).round() as u32).min(255);
    (acc[0].round() as u32).min(255) << 24 | ch(acc[1]) << 16 | ch(acc[2]) << 8 | ch(acc[3])
}

/// `src` over `dst`, both straight alpha.
fn over(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let da = dst >> 24;
    let oa = sa + da * (255 - sa) / 255;
    if oa == 0 {
        return 0;
    }
    let ch = |s: u32| {
        let (sc, dc) = (src >> s & 0xff, dst >> s & 0xff);
        ((sc * sa + dc * da * (255 - sa) / 255) / oa).min(255)
    };
    oa << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(w: i32, h: i32, c: u32) -> Pic {
        Pic::new(w, h, 0xff00_0000 | c)
    }

    #[test]
    fn key_games_come_first_then_the_shelf_order_and_one_title_on_two_systems_once() {
        let names = ["The Legend of Zelda", "Zelda II - The Adventure of Link", "The Legend of Zelda - A Link to the Past", "The Legend of Zelda - Ocarina of Time", "The Legend of Zelda - A Link to the Past"];
        let key_games = ["The Legend of Zelda: Ocarina of Time", "The Legend of Zelda: A Link to the Past", "The Legend of Zelda: Breath of the Wild"];
        assert_eq!(ranked(&names, &key_games), [3, 2, 4, 0, 1], "Ocarina, A Link to the Past (both editions), then by year");
        assert_eq!(ranked(&names, &[]), [0, 1, 2, 3, 4], "no facts: shelf order (release year)");
        assert_eq!(title_key(names[2]), title_key(names[4]), "one title on two systems: one case");
        assert_eq!(ranked(&[], &key_games), Vec::<usize>::new());
    }

    #[test]
    fn the_cover_takes_at_most_four_games_with_box_art_in_rank_order() {
        let r = [5, 0, 1, 2, 3, 4, 6];
        let own = |i: usize| i.to_string();
        assert_eq!(cover_games(&r, own, |i| i != 0), [5, 1, 2, 3]);
        assert_eq!(cover_games(&r, own, |i| i == 4), [4], "one: that one");
        assert!(cover_games(&r, own, |_| false).is_empty(), "none: the plain front");
        // 5 and 1 are one title: 1 is no second case; 0 (the same title as 5, no box art) leaves room.
        let same = |i: usize| if i == 1 || i == 0 { "5".to_string() } else { i.to_string() };
        assert_eq!(cover_games(&r, same, |i| i != 5), [0, 2, 3, 4], "the title's first edition with box art");
        // Asked no further than needed.
        let mut asked = Vec::new();
        cover_games(&r, own, |i| { asked.push(i); true });
        assert_eq!(asked, [5, 0, 1, 2]);
    }

    /// 0, 1 and 4+ covers: nothing but see-through; one case straight and whole in the middle; four stacked, the first
    /// on top, every one of them showing and nothing past the cover's edge.
    #[test]
    fn a_collage_of_none_one_and_many_cases() {
        let (w, h) = (300, 400);
        let empty = collage(&[], w, h);
        assert!(empty.px.iter().all(|&p| p >> 24 == 0), "no case: nothing drawn (the App keeps the plain front)");

        let one = case(150, 210, 0xcc2222);
        let single = collage(&[&one], w, h);
        let solid = |p: &Pic, c: u32| p.px.iter().filter(|&&px| px >> 24 == 255 && px & 0xffffff == c).count();
        // As large as fits: 400 high, 286 wide, straight (so every pixel of its rectangle is the case's own colour).
        let n = solid(&single, 0xcc2222);
        assert!(n >= 284 * 398 && n <= 288 * 400, "{n}");

        let colours = [0xcc2222, 0x22cc22, 0x2222cc, 0xcccc22, 0x22cccc];
        let cases: Vec<Pic> = colours.iter().map(|&c| case(150, 210, c)).collect();
        let refs: Vec<&Pic> = cases.iter().collect();
        let stack = collage(&refs, w, h);
        let counts: Vec<usize> = colours.iter().map(|&c| solid(&stack, c)).collect();
        assert_eq!(counts[4], 0, "the fifth is left out: {counts:?}");
        assert!(counts[..4].iter().all(|&n| n > 300), "every one of four shows: {counts:?}");
        assert!(counts[0] > counts[1] && counts[0] > counts[2] && counts[0] > counts[3], "the first is in front, whole: {counts:?}");
        // The first's middle is its own, not one behind it.
        let first_mid = stack.px[((h / 2) * w + (w as f32 * 0.30) as i32) as usize] & 0xffffff;
        assert_eq!(first_mid, 0xcc2222);
        // Leaning: a case's top-left corner is not where a straight one's would be (its rows shift).
        assert!(stack.px.iter().any(|&p| p >> 24 > 0 && p >> 24 < 255), "soft edges and shadows, not hard steps");
        // Never squeezed: the drawn part of the first keeps the case's shape (no case is stretched to the cover).
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        for y in 0..h {
            for x in 0..w {
                if stack.px[(y * w + x) as usize] & 0xffffff == 0xcc2222 && stack.px[(y * w + x) as usize] >> 24 == 255 {
                    (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                }
            }
        }
        let ratio = (x1 - x0) as f32 / (y1 - y0) as f32;
        assert!((ratio - 150.0 / 210.0).abs() < 0.12, "{ratio}");
    }
}
