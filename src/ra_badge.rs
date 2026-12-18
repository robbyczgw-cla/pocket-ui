//! The small RetroAchievements badge on the selected game's case while browsing: a cup and "12/40", or the same in gold
//! once every achievement is unlocked. It sits in the front's lower right corner, over the cover like a sticker, so the
//! name and the meta line beside the case keep their room at every size and in every language (the badge has digits
//! only, nothing to translate).
//!
//! The numbers are the game's kept tally (`achievements::snapshot::Summary`), the one the case line reads
//! (`achievements::case_line`): read from memory, never asked for here. A game without a set, unknown to
//! RetroAchievements or with nothing unlocked yet shows no badge, as the case line never says "0 of 60". Shared by
//! Linux and Android's handheld view.

use crate::achievements::snapshot::Summary;
use crate::gfx::Canvas;
use crate::palette::pal;
use crate::text::{Face, Text};

/// What a badge says: unlocked of total, and whether that is every one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    pub unlocked: u32,
    pub total: u32,
}

impl Badge {
    /// The badge of a kept tally: none without a set, for a game RetroAchievements doesn't know, or with no unlock.
    pub fn of(s: &Summary) -> Option<Badge> {
        if s.game_id == 0 || s.total == 0 || s.unlocked == 0 {
            return None;
        }
        Some(Badge { unlocked: s.unlocked.min(s.total), total: s.total })
    }

    /// Every achievement unlocked.
    pub fn mastered(self) -> bool {
        self.total > 0 && self.unlocked >= self.total
    }

    /// "12/40", the same in every language.
    pub fn words(self) -> String {
        format!("{}/{}", self.unlocked, self.total)
    }
}

/// The badge's type, design pixels (`type_scale::px` sizes it for the screen and Large); a front too small for it takes
/// the next size, down to the last.
pub const SIZES: [u32; 3] = [22, 18, 15];

/// The most of the front's width and height the badge may cover (percent): a sticker in its corner, never its middle.
const MOST: (i32, i32) = (62, 24);

/// The cup, 7 x 7 units: a rim with handles, the bowl, the stem and the foot.
const CUP: [&str; 7] = ["#######", "#.###.#", ".#####.", "..###..", "...#...", "...#...", ".#####."];

/// The badge's size and parts for `text` at design size `px`: (width, height, unit of the cup, padding).
fn measure(text: &mut Text, px: u32, words: &str) -> (i32, i32, i32, i32) {
    let shown = crate::type_scale::px(px) as i32;
    // The cup as tall as the digits (their cap height, about 0.7 of the type), in whole pixels so its edges stay sharp.
    let unit = ((shown * 7 / 10) / 7).max(1);
    let pad = (shown / 4).max(2);
    let tw = text.literal(|t| t.width(Face::Body, px, words));
    let h = 7 * unit + 2 * pad;
    let w = pad + 7 * unit + pad * 2 / 3 + tw + pad;
    (w, h, unit, pad)
}

/// The badge's design size and its width and height on a front `w` x `h`: the largest of [`SIZES`] that stays in its
/// corner. Every badge of a front is measured as "888/888", so a game's badge has the size of its neighbours' and
/// 40/40 never goes where 12/40 shows. None where even the smallest would cover too much.
pub fn fit(text: &mut Text, badge: Badge, (w, h): (i32, i32)) -> Option<(u32, i32, i32)> {
    let widest = "8".repeat(badge.unlocked.to_string().len().max(badge.total.to_string().len()));
    let widest = format!("{widest}/{widest}");
    let px = SIZES.into_iter().find(|&px| {
        let (bw, bh, _, _) = measure(text, px, &widest);
        bw * 100 <= w * MOST.0 && bh * 100 <= h * MOST.1
    })?;
    let (bw, bh, _, _) = measure(text, px, &badge.words());
    Some((px, bw, bh))
}

/// Paints `badge` in the lower right corner of the front `(x, y, w, h)`, inset a little, at the size it [`fit`]s;
/// nothing where it doesn't. Returns where it was painted.
pub fn paint_on_front(c: &mut Canvas, text: &mut Text, badge: Badge, (x, y, w, h): (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (px, bw, bh) = fit(text, badge, (w, h))?;
    let inset = (bh / 4).max(2);
    let (bx, by) = (x + w - bw - inset, y + h - bh - inset);
    paint(c, text, badge, px, bx, by);
    Some((bx, by, bw, bh))
}

/// The width `badge` takes painted at design size `px` ([`paint`]).
pub fn paint_width(text: &mut Text, badge: Badge, px: u32) -> i32 {
    measure(text, px, &badge.words()).0
}

/// The height a badge takes painted at design size `px` ([`paint`]).
pub fn paint_height(px: u32) -> i32 {
    let shown = crate::type_scale::px(px) as i32;
    let unit = ((shown * 7 / 10) / 7).max(1);
    7 * unit + 2 * (shown / 4).max(2)
}

/// Paints `badge` at design size `px` with its top left corner at (x, y): a pill in the page's pill colour, the cup and
/// the numbers in chalk; mastered, both in gold with a gold edge. Returns its width.
pub fn paint(c: &mut Canvas, text: &mut Text, badge: Badge, px: u32, x: i32, y: i32) -> i32 {
    let words = badge.words();
    let (w, h, unit, pad) = measure(text, px, &words);
    let p = pal();
    let ink = if badge.mastered() { p.star } else { p.chalk };
    if badge.mastered() {
        // A gold edge one unit wide around the pill.
        crate::retro::pill(c, x - unit, y - unit, w + 2 * unit, h + 2 * unit, h / 2 + unit, p.star);
    }
    crate::retro::pill(c, x, y, w, h, h / 2, p.pill);
    let (cx, cy) = (x + pad, y + pad);
    for (row, line) in CUP.iter().enumerate() {
        for (col, b) in line.bytes().enumerate() {
            if b == b'#' {
                c.rect(cx + col as i32 * unit, cy + row as i32 * unit, unit, unit, ink);
            }
        }
    }
    // The digits' baseline on the cup's foot.
    let tx = cx + 7 * unit + pad * 2 / 3;
    text.literal(|t| t.draw(c, Face::Body, px, tx, cy + 7 * unit, ink, &words));
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(game_id: u32, unlocked: u32, total: u32) -> Summary {
        Summary { game_id, total, unlocked, ..Default::default() }
    }

    #[test]
    fn a_badge_needs_a_set_and_an_unlock() {
        assert_eq!(Badge::of(&tally(7, 12, 40)), Some(Badge { unlocked: 12, total: 40 }));
        assert_eq!(Badge::of(&tally(7, 0, 40)), None, "never 0/40");
        assert_eq!(Badge::of(&tally(7, 0, 0)), None, "no set");
        assert_eq!(Badge::of(&tally(0, 3, 40)), None, "unknown to RetroAchievements");
        assert_eq!(Badge::of(&Summary::default()), None);
    }

    #[test]
    fn mastered_is_every_achievement() {
        assert!(!Badge::of(&tally(7, 12, 40)).unwrap().mastered());
        assert!(!Badge::of(&tally(7, 39, 40)).unwrap().mastered());
        assert!(Badge::of(&tally(7, 40, 40)).unwrap().mastered());
        // A set made smaller since: never more than it has.
        let b = Badge::of(&tally(7, 45, 40)).unwrap();
        assert!(b.mastered());
        assert_eq!(b.words(), "40/40");
        assert_eq!(Badge::of(&tally(7, 12, 40)).unwrap().words(), "12/40");
    }
}
