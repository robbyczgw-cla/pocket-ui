//! The crate of Shelf space (`shelf_space`), as a scene: the games not on the shelf stand in cardboard boxes on the floor
//! under it, one box (or more) per system, by name, their spines up out of the box. Where everything is, in screen
//! pixels, worked out here without painting (`app_crate` paints it), so the physics check (`scene_check`,
//! tests/scene_rests.rs) and the tests read the same numbers the picture is made of.
//!
//! A swap (`Swap`): the game from the crate rises out of its box, goes up over the shelf and down into the place of the one
//! going into the crate, which comes out of the row and goes down into its system's box the same way; the cases beside
//! each place slide apart or together while the two are in the air. Nothing floats: a case is on the box's floor, on the
//! shelf's board, or in the hand on its way.

use std::time::Duration;

/// The box picture (`assets/media/props/crate.png`): its rows over the front's top edge are its back and inside (painted
/// behind the cases), the rest its front (painted over them).
pub const ART_W: i32 = 90;
pub const ART_H: i32 = 60;
pub const ART_RIM: i32 = 14;
/// Its columns that stay as they are at each side when a box is made wider (the flaps and the corners).
pub const ART_SIDE: i32 = 22;
/// The packing tape down the middle of the front.
pub const ART_TAPE: (i32, i32) = (40, 50);
/// The front's columns.
pub const ART_FRONT: (i32, i32) = (7, 83);

/// How many cases a box holds at most: a system with more fills more boxes.
pub const PER_BOX: usize = 14;

/// A case as it stands: its width and height on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Case {
    pub w: i32,
    pub h: i32,
}

/// A box on the floor: where its front is (x, w; row pixels) and how high its front wall is, the scale of its picture,
/// and which cases are in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Crate {
    pub x: i32,
    pub w: i32,
    pub wall: i32,
    pub k: f32,
    pub cases: std::ops::Range<usize>,
    /// Which group (system) it holds.
    pub group: usize,
}

/// The boxes and the cases in them, along the row (x from the row's start).
#[derive(Clone, Debug, PartialEq)]
pub struct Laid {
    pub crates: Vec<Crate>,
    /// Each case's left edge.
    pub x: Vec<i32>,
    /// Each case's box.
    pub in_crate: Vec<usize>,
    pub len: i32,
}

impl Laid {
    /// How far case `i`'s foot is over the box's bottom: the box's floor.
    pub fn floor_lift(&self, i: usize) -> i32 {
        self.crates.get(self.in_crate[i]).map_or(0, |c| inner_floor(c.k))
    }
}

/// The box's floor over its bottom edge (its cardboard).
pub fn inner_floor(k: f32) -> i32 {
    (2.0 * k).round() as i32
}

/// The space between a box's side and its first case.
fn pad(f: f32) -> i32 {
    (6.0 * f).round() as i32
}

/// The space between two boxes.
pub fn gap(f: f32) -> i32 {
    (14.0 * f).round() as i32
}

/// Lays out `cases` in boxes: `groups` are the number of cases of each system, in order; a group with more than
/// [`PER_BOX`] fills several boxes. Each box's front wall hides about the lower half of its tallest case; it is as wide
/// as its cases and `room` more (the free space a real box has, so a case can go in and out).
pub fn lay(groups: &[usize], cases: &[Case], f: f32, room: i32) -> Laid {
    let (mut crates, mut x, mut in_crate) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = 0;
    let mut i = 0;
    for (g, &n) in groups.iter().enumerate() {
        let mut left = n;
        while left > 0 {
            let take = left.min(PER_BOX);
            let range = i..i + take;
            let tallest = cases[range.clone()].iter().map(|c| c.h).max().unwrap_or(0);
            let wall = (tallest as f32 * 0.5).round().max(8.0) as i32;
            let k = wall as f32 / (ART_H - ART_RIM) as f32;
            let side = (ART_FRONT.0 as f32 * k).round() as i32;
            let mut cx = at + side + pad(f);
            for c in &cases[range.clone()] {
                x.push(cx);
                in_crate.push(crates.len());
                cx += c.w;
            }
            let front_w = cx - at - side + pad(f) + room;
            let w = front_w + 2 * side;
            crates.push(Crate { x: at, w, wall, k, cases: range, group: g });
            at += w + gap(f);
            i += take;
            left -= take;
        }
    }
    Laid { crates, x, in_crate, len: (at - gap(f)).max(0) }
}

/// The free space a box has beside its cases at scale `f` (`lay`'s `room`).
pub fn room(f: f32) -> i32 {
    (28.0 * f) as i32
}

/// How far in from the shelf's left end the row of boxes starts, and how far its end stays from the right one.
pub const INSET: i32 = 8;

/// The least the crate's cases are made, in 24ths of the shelf's scale (five sixths), so that every box of the row
/// fits the screen at once. Their spines' labels get shorter with them, so a long title may be cut sooner
/// (`media::spine_fit`); the selected game's name and front stand whole beside the row.
pub const LEAST_24THS: i32 = 20;

/// The least they are made so that a single box fits the screen (two thirds), on a screen too narrow for a full box at
/// [`LEAST_24THS`]; a box wider than the view even then scrolls case by case at this scale.
pub const BOX_LEAST_24THS: i32 = 16;

/// The scale of the crate's cases (screen pixels a template pixel) on a row `view` wide, in steps of a 24th of the
/// shelf's `f`: `f` when every box fits; else the largest step down to [`LEAST_24THS`] at which they all fit; else (too
/// many boxes for one screen, `page_to` turns the row box by box) `f` when each box fits alone, or the largest step down
/// to [`BOX_LEAST_24THS`] at which the widest one does; else that least (`boxes_fit`: the row scrolls case by case).
/// `sizes(g)`: the cases at `g` as they are painted.
pub fn row_scale(groups: &[usize], sizes: &dyn Fn(f32) -> Vec<Case>, f: f32, view: i32) -> f32 {
    let at = |g: f32| lay(groups, &sizes(g), g, room(g));
    let all_fit = |l: &Laid| l.len + 2 * INSET <= view;
    let steps = |least: i32| (0..=24 - least).map(move |j| f * (24 - j) as f32 / 24.0);
    let whole = at(f);
    if all_fit(&whole) {
        return f;
    }
    let least = f * LEAST_24THS as f32 / 24.0;
    if all_fit(&at(least)) {
        return steps(LEAST_24THS).find(|&g| all_fit(&at(g))).unwrap_or(least);
    }
    if boxes_fit(&whole, view) {
        return f;
    }
    let smallest = f * BOX_LEAST_24THS as f32 / 24.0;
    steps(BOX_LEAST_24THS).find(|&g| boxes_fit(&at(g), view)).unwrap_or(smallest)
}

/// Every box of the row can stand whole in a view `view` wide (`page_to`); else the row scrolls case by case, as the
/// Shelf look's does (`rest_scroll`).
pub fn boxes_fit(laid: &Laid, view: i32) -> bool {
    laid.crates.iter().all(|c| c.w + 2 * INSET <= view)
}

/// The scroll at rest with case `i` (`w` wide) selected, from `now`: by whole boxes (`page_to`) when they fit the view,
/// else case by case with `ctx` beside it (`scroll_to`).
pub fn rest_scroll(laid: &Laid, i: usize, w: i32, now: f32, view: i32, ctx: i32) -> f32 {
    if boxes_fit(laid, view) {
        page_to(laid, laid.in_crate[i], now, view)
    } else {
        scroll_to(now, laid.x[i], laid.x[i] + w, laid.len + 2 * INSET, view, ctx)
    }
}

/// The scroll (row pixels at the view's left edge, the row starting `INSET` in) that shows box `b` whole on a view
/// `view` wide, from `now`: unchanged while it is (the first box whole in view moved to the row's start, where a
/// scroll from another layout left room before it); a box left of the view becomes the first one; a box right of it
/// the last whole one, the row starting at the box from which it still fits. The row moves by whole boxes, so the
/// boxes in view stand whole from the view's left end on (`shown`), unless it ends there.
pub fn page_to(laid: &Laid, b: usize, now: f32, view: i32) -> f32 {
    let most = (laid.len + 2 * INSET - view).max(0) as f32;
    let now = now.clamp(0.0, most).round();
    let Some(c) = laid.crates.get(b) else { return now };
    let want = if (c.x + c.w + INSET - view) as f32 <= now && now <= (c.x + INSET) as f32 {
        let first = laid.crates.iter().find(|p| (p.x + INSET) as f32 >= now).map_or(now, |p| p.x as f32);
        now.max(first)
    } else if now > (c.x + INSET) as f32 {
        c.x as f32
    } else {
        let first = (0..=b).find(|&p| c.x + c.w - laid.crates[p].x + 2 * INSET <= view).unwrap_or(b);
        laid.crates[first].x as f32
    };
    want.clamp(0.0, most)
}

/// Which boxes of a row whose start is at `ox` are painted between `left` and `right`. `whole` (the row at rest, its
/// boxes fitting the view): the ones whole between them, and the box that peeks in from the right end (`peeking`); a
/// box the edge would cut on the left is left out with its cases, as a box half out of the picture reads as a broken
/// one. Else (the row moving, or a box wider than the view) every box with a part between them, cut at the edge.
pub fn shown(laid: &Laid, ox: i32, left: i32, right: i32, whole: bool) -> Vec<bool> {
    let peek = if whole { peeking(laid, ox, left, right) } else { None };
    laid.crates
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let x = ox + c.x;
            if whole {
                (x >= left && x + c.w <= right) || peek == Some(k)
            } else {
                x < right && x + c.w > left
            }
        })
        .collect()
}

/// How much of the view's floor at rest the whole boxes must cover, in fifths, before the next box stops peeking in.
pub const COVER_FIFTHS: i32 = 3;

/// At rest, the box that peeks in from the view's right end, cut by it: the first one after the last box whole in
/// view, where the whole ones cover less than [`COVER_FIFTHS`] of the view, so the floor reads as going on that way
/// rather than ending in a bare stretch. None where they cover enough, or no box follows inside the view.
pub fn peeking(laid: &Laid, ox: i32, left: i32, right: i32) -> Option<usize> {
    let whole = |c: &Crate| ox + c.x >= left && ox + c.x + c.w <= right;
    let last = laid.crates.iter().rposition(whole)?;
    let covered: i32 = laid.crates.iter().filter(|&c| whole(c)).map(|c| c.w).sum();
    let next = laid.crates.get(last + 1)?;
    (covered * 5 < (right - left) * COVER_FIFTHS && ox + next.x < right).then_some(last + 1)
}

/// The scroll of a row `len` long in a view `view` wide that keeps `x0..x1` in view with `ctx` beside it, starting from
/// `now`: as the Shelf look's row glides.
pub fn scroll_to(now: f32, x0: i32, x1: i32, len: i32, view: i32, ctx: i32) -> f32 {
    let mut want = now;
    if (x0 as f32) - want < ctx as f32 {
        want = (x0 - ctx) as f32;
    }
    if (x1 as f32) - want > (view - ctx) as f32 {
        want = (x1 - view + ctx) as f32;
    }
    want.clamp(0.0, (len - view).max(0) as f32).round()
}

/// How long a swap takes with Motion on.
pub const SWAP: Duration = Duration::from_millis(2000);
/// A case going straight up into the shelf's free place (no swap).
pub const PUT: Duration = Duration::from_millis(1100);

/// Where a swap is at `t` (0..1): the parts of the way, so the painter and the check agree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// 0..1: out of the box / out of the row.
    pub up: f32,
    /// 0..1: across, from over where it was to over where it goes.
    pub across: f32,
    /// 0..1: down into its place.
    pub down: f32,
    /// 0..1: the cases beside each place sliding apart or together, and the rows gliding.
    pub slide: f32,
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub fn moment(t: f32) -> Moment {
    Moment { up: smooth(t / 0.25), across: smooth((t - 0.25) / 0.45), down: smooth((t - 0.7) / 0.3), slide: smooth((t - 0.2) / 0.5) }
}

/// 0..1 between `a` and `b` of `t`, eased.
pub fn phase(t: f32, a: f32, b: f32) -> f32 {
    smooth((t - a) / (b - a))
}

/// Where everything of a swap is at `t` (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    /// The game going into the crate: up out of the row, over to its box, down into it.
    pub out: Moment,
    /// The game coming out: from half out of its box (where it waited while the player picked) up out of it, over to
    /// the shelf and onto the free place.
    pub inn: Moment,
    /// The crate's cases making room where the one going in goes (done before it comes down).
    pub crate_open: f32,
    /// The crate's cases closing the gap where the one coming out stood (after it is out).
    pub crate_close: f32,
    /// The shelf's cases sliding for the new one's width: after the old one is out, before the new one comes down.
    pub shelf_slide: f32,
    /// The crate row gliding to the box the one going in goes to, and back to the one coming out.
    pub scroll_go: f32,
    pub scroll_back: f32,
}

/// A swap at `t`: one out, then one in, one case moving at a time, so nothing passes through anything; onto a free place
/// (`swap` false) only the one coming out moves.
pub fn steps(t: f32, swap: bool) -> Steps {
    if !swap {
        let inn = Moment { up: phase(t, 0.0, 0.25), across: phase(t, 0.25, 0.7), down: phase(t, 0.7, 1.0), slide: 0.0 };
        return Steps { out: moment(1.0), inn, crate_open: 1.0, crate_close: phase(t, 0.3, 0.6), shelf_slide: phase(t, 0.2, 0.6), scroll_go: 0.0, scroll_back: 0.0 };
    }
    Steps {
        out: Moment { up: phase(t, 0.0, 0.12), across: phase(t, 0.12, 0.38), down: phase(t, 0.38, 0.5), slide: 0.0 },
        inn: Moment { up: 0.55 + 0.45 * phase(t, 0.6, 0.68), across: phase(t, 0.68, 0.88), down: phase(t, 0.88, 1.0), slide: 0.0 },
        crate_open: phase(t, 0.1, 0.36),
        crate_close: phase(t, 0.7, 0.9),
        shelf_slide: phase(t, 0.45, 0.85),
        scroll_go: phase(t, 0.08, 0.35),
        scroll_back: phase(t, 0.5, 0.62),
    }
}

/// The foot of a case on its way at `t`: from foot `from` (where it stood) up by `clear_from` (out of its box or row),
/// across to over `to` (clear by `clear_to`) in a small arc, and down onto `to`.
pub fn way(m: Moment, from: (f32, f32), clear_from: f32, to: (f32, f32), clear_to: f32, arc: f32) -> (f32, f32) {
    let (a, b) = ((from.0, from.1 - clear_from), (to.0, to.1 - clear_to));
    if m.down > 0.0 {
        return (to.0, b.1 + (to.1 - b.1) * m.down);
    }
    if m.across > 0.0 || m.up >= 1.0 {
        let u = m.across;
        let lift = arc * (std::f32::consts::PI * u).sin();
        return (a.0 + (b.0 - a.0) * u, a.1 + (b.1 - a.1) * u - lift);
    }
    (from.0, from.1 - clear_from * m.up)
}

/// The left edges of a row's cases between two layouts `before` and `after` (the same cases, the ones going
/// away and coming left out): each slides from its place before to its place after. One pass over each list, as a crate
/// can hold a whole card's games and slides on every frame of a swap.
pub fn slide(before: &[(u64, i32)], after: &[(u64, i32)], s: f32) -> Vec<(u64, i32)> {
    // Backwards, so an id that is there twice keeps its first place.
    let to: std::collections::HashMap<u64, i32> = after.iter().rev().copied().collect();
    before.iter().filter_map(|&(id, x0)| to.get(&id).map(|&x1| (id, (x0 as f32 + (x1 - x0) as f32 * s).round() as i32))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases(n: usize) -> Vec<Case> {
        (0..n).map(|i| Case { w: 20 + (i as i32 % 3) * 4, h: 100 + (i as i32 % 4) * 10 }).collect()
    }

    #[test]
    fn every_case_stands_inside_its_box_and_no_two_boxes_touch() {
        let cs = cases(40);
        let l = lay(&[3, 30, 7], &cs, 1.0, 30);
        assert_eq!(l.crates.len(), 1 + 3 + 1, "30 cases fill three boxes");
        for (i, c) in cs.iter().enumerate() {
            let b = &l.crates[l.in_crate[i]];
            assert!(l.x[i] > b.x && l.x[i] + c.w < b.x + b.w, "case {i} sticks out of its box");
            assert!(b.wall * 2 >= c.h - 1, "its box's wall hides about half its tallest case");
        }
        for w in l.crates.windows(2) {
            assert!(w[0].x + w[0].w < w[1].x, "boxes stand apart");
        }
        for i in 1..cs.len() {
            assert!(l.x[i - 1] + cs[i - 1].w <= l.x[i], "cases {} and {i} side by side, not in each other", i - 1);
        }
    }

    #[test]
    fn a_row_too_long_for_the_view_turns_box_by_box_and_cuts_only_the_one_peeking_in() {
        let cs = cases(60);
        let groups = [9, 12, 7, 14, 6, 12];
        let l = lay(&groups, &cs, 1.0, room(1.0));
        let (left, view) = (100, 700);
        assert!(l.len + 2 * INSET > view, "the row is longer than the view");
        let (mut scroll, mut left_out) = (0.0, false);
        for sel in (0..cs.len()).chain((0..cs.len()).rev()) {
            let b = l.in_crate[sel];
            scroll = page_to(&l, b, scroll, view);
            let ox = left + INSET - scroll as i32;
            let on = shown(&l, ox, left, left + view, true);
            assert!(on[b], "game {sel} selected: its box is not in the picture");
            let last = on.iter().rposition(|s| *s);
            for (k, c) in l.crates.iter().enumerate() {
                let x = ox + c.x;
                let whole = x >= left && x + c.w <= left + view;
                let peek = Some(k) == last && k != b && x >= left && x < left + view;
                assert!(!on[k] || whole || peek, "game {sel} selected: box {k} at {x}..{} is cut", x + c.w);
            }
            left_out |= on.iter().any(|s| !s);
        }
        assert!(left_out, "some boxes wait off the screen");
    }

    #[test]
    fn a_small_box_alone_in_view_has_the_next_one_peeking_in_from_the_right() {
        let cs: Vec<Case> = (0..15).map(|_| Case { w: 24, h: 116 }).collect();
        let l = lay(&[1, 14], &cs, 1.0, room(1.0));
        let (left, view) = (0, 300);
        assert!(l.crates[0].w + 2 * INSET <= view && l.crates[1].w + 2 * INSET > view - l.crates[0].w);
        let ox = left + INSET - page_to(&l, 0, 0.0, view) as i32;
        assert_eq!(peeking(&l, ox, left, left + view), Some(1));
        let on = shown(&l, ox, left, left + view, true);
        assert_eq!(on, vec![true, true], "the first box whole, the second peeking in");
        let next = ox + l.crates[1].x;
        assert!(next > ox + l.crates[0].x + l.crates[0].w && next < left + view, "the second box starts after the first, inside the view");
        // A view the whole boxes fill: nothing peeks in.
        assert_eq!(peeking(&l, ox, left, left + l.crates[0].w + INSET + 20), None);
    }

    #[test]
    fn the_cases_get_smaller_only_as_far_as_the_boxes_need_five_sixths_for_a_row_two_thirds_for_a_box() {
        let sized = |n: usize| move |g: f32| (0..n).map(|_| Case { w: (24.0 * g).round() as i32, h: (116.0 * g).round() as i32 }).collect::<Vec<_>>();
        // One box of four fits at the shelf's own size.
        assert_eq!(row_scale(&[4], &sized(4), 2.0, 1000), 2.0);
        // Four boxes of six don't at 1.5 on 1136 pixels: smaller, every box in view.
        let g = row_scale(&[6; 4], &sized(24), 1.5, 1136);
        assert!(g < 1.5 && g >= 1.25, "{g}");
        let l = lay(&[6; 4], &sized(24)(g), g, room(g));
        assert!(l.len + 2 * INSET <= 1136, "{} long", l.len);
        // Far too many for one view: the largest scale at which every box fits alone.
        let g = row_scale(&[12; 20], &sized(240), 4.0, 1296);
        assert!(g < 4.0 && g >= 4.0 * 5.0 / 6.0 - 0.001, "{g}");
        assert!(boxes_fit(&lay(&[12; 20], &sized(240)(g), g, room(g)), 1296));
        // A full box too wide for the view at five sixths, whole at a smaller scale down to two thirds.
        let g = row_scale(&[14], &sized(14), 4.0, 1296);
        assert!(g < 4.0 * 5.0 / 6.0 && g >= 4.0 * 2.0 / 3.0 - 0.001, "{g}");
        assert!(boxes_fit(&lay(&[14], &sized(14)(g), g, room(g)), 1296));
        // A box wider than the view even at two thirds: that scale, and the row scrolls case by case.
        let g = row_scale(&[14], &sized(14), 4.0, 576);
        assert_eq!(g, 4.0 * 16.0 / 24.0);
        let l = lay(&[14], &sized(14)(g), g, room(g));
        assert!(!boxes_fit(&l, 576));
        let w = (24.0 * g).round() as i32;
        let mut scroll = 0.0;
        for i in 0..14 {
            scroll = rest_scroll(&l, i, w, scroll, 576, 576 / 5);
            let x = INSET - scroll as i32 + l.x[i];
            assert!(x >= 0 && x + w <= 576, "case {i} at {x}..{} out of the view", x + w);
        }
    }

    #[test]
    fn an_empty_crate_has_no_boxes() {
        let l = lay(&[], &[], 1.0, 30);
        assert!(l.crates.is_empty() && l.len == 0);
    }

    #[test]
    fn a_case_on_its_way_starts_where_it_stood_and_ends_where_it_goes() {
        let (from, to) = ((10.0, 300.0), (200.0, 150.0));
        assert_eq!(way(moment(0.0), from, 60.0, to, 20.0, 30.0), from);
        assert_eq!(way(moment(1.0), from, 60.0, to, 20.0, 30.0), to);
        // Out of its box first, straight up; down into its place last, straight down.
        let up = way(moment(0.2), from, 60.0, to, 20.0, 30.0);
        assert!(up.0 == from.0 && up.1 < from.1);
        let down = way(moment(0.9), from, 60.0, to, 20.0, 30.0);
        assert!(down.0 == to.0 && down.1 < to.1);
    }

    #[test]
    fn the_cases_beside_a_place_slide_without_passing_each_other() {
        let before = [(1, 0), (2, 30), (3, 60)];
        let after = [(1, 0), (3, 30)];
        for s in [0.0, 0.3, 1.0] {
            let at = slide(&before, &after, s);
            assert_eq!(at.len(), 2);
            assert!(at[0].1 + 30 <= at[1].1 || s > 0.0);
        }
        assert_eq!(slide(&before, &after, 1.0), vec![(1, 0), (3, 30)]);
        // In `before`'s order, whatever the ids' order; a case that is only in `after` is left out.
        assert_eq!(slide(&[(9, 0), (4, 20), (7, 40)], &[(7, 0), (5, 30), (9, 60)], 0.5), vec![(9, 30), (7, 20)]);
    }

    /// A crate of a big card's games slides on every frame of a swap. A search through one list for each case of the
    /// other was 13 billion comparisons for 160,000 games, seconds a frame. Thread CPU, so a loaded host doesn't fail it.
    #[test]
    fn a_crate_of_a_big_card_slides_in_one_pass() {
        let cpu = || {
            let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) }, 0);
            std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
        };
        let before: Vec<(u64, i32)> = (0..160_000).map(|i| (i, i as i32 * 30)).collect();
        let after: Vec<(u64, i32)> = before.iter().filter(|(i, _)| *i != 80_000).map(|&(i, x)| (i, if i > 80_000 { x - 30 } else { x })).collect();
        let t = cpu();
        let at = slide(&before, &after, 0.5);
        let took = cpu() - t;
        assert_eq!(at.len(), 159_999);
        assert_eq!((at[0], at[79_999], at[80_000], at[159_998]), ((0, 0), (79_999, 2_399_970), (80_001, 2_400_015), (159_999, 4_799_955)));
        assert!(took < std::time::Duration::from_millis(500), "160,000 cases took {took:?} of CPU");
    }
}
