//! Night Express. The window, curtains, sill and lamp share one grid, independent
//! of the font. Only the little station clock needs a new picture each minute.
use super::{Lower, Pic, WallSpec};
use crate::cozy_extras::{self, Extra};
use crate::system_art::decode;
use std::rc::Rc;

pub const BLOCK: i32 = 4;
pub const SHADOW: i32 = 9 * BLOCK;
const O: u32 = 0xff00_0000;

pub(super) const NIGHT: WallSpec = WallSpec {
    top: [0x062e31; 2],
    rail: [0xd99843, 0x10403a, 0x08191b],
    rail_h: 6,
    lower: Lower::Window {
        day: false,
        band: 0x361718,
    },
    floor: 0x062e31,
    ..super::EIGHTIES_DARK
};
pub(super) const DAY: WallSpec = WallSpec {
    top: [0xfff2d6; 2],
    rail: [0xe79945, 0x175347, 0x0d2421],
    lower: Lower::Window { day: true, band: 0xb97040 },
    floor: 0xfff2d6,
    ..NIGHT
};

fn picture(bytes: &[u8]) -> Pic {
    let s = decode(bytes).expect("embedded Night Express sprite");
    Pic::of(s.w as i32, s.h as i32, s.px)
}

/// Coordinates in art pixels. Keep the train at its painted size. On a wider
/// screen there is room for extra carriages to the left of the tender.
#[derive(Clone, Copy)]
struct Window {
    views: [&'static [u8]; 2],
    frame: i32,
    rail: i32,
    nose: i32,
    origin: i32,
    lamp: i32,
    lamp_h: i32,
    bag: i32,
}

fn layout(w: i32, h: i32) -> Window {
    // The width and engine nose refer to the uncut view. Keep the nose
    // between the box and the TV, even when extending the valley for HDMI.
    let (views, width, frame, rail, head, lamp, lamp_h, bag) = if w <= h * 11 / 10 && h >= 1100 {
        (
            [
                include_bytes!("../../assets/media/room/express/night-720.png").as_slice(),
                include_bytes!("../../assets/media/room/express/day-720.png").as_slice(),
            ],
            360,
            52,
            30,
            194,
            177,
            39,
            134,
        )
    } else if h < 900 && w * 2 > h * 3 {
        (
            [
                include_bytes!("../../assets/media/room/express/night-1280.png").as_slice(),
                include_bytes!("../../assets/media/room/express/day-1280.png").as_slice(),
            ],
            320,
            43,
            17,
            246,
            177,
            26,
            121,
        )
    } else if h < 900 {
        (
            [
                include_bytes!("../../assets/media/room/express/night-1024.png").as_slice(),
                include_bytes!("../../assets/media/room/express/day-1024.png").as_slice(),
            ],
            256,
            45,
            17,
            171,
            124,
            33,
            106,
        )
    } else if h < 1000 {
        (
            [
                include_bytes!("../../assets/media/room/express/night-640.png").as_slice(),
                include_bytes!("../../assets/media/room/express/day-640.png").as_slice(),
            ],
            320,
            48,
            23,
            221,
            162,
            33,
            134,
        )
    } else {
        (
            [
                include_bytes!("../../assets/media/room/express/night-1240.png").as_slice(),
                include_bytes!("../../assets/media/room/express/day-1240.png").as_slice(),
            ],
            310,
            54,
            22,
            214,
            137,
            33,
            134,
        )
    };
    let cells = (w + BLOCK - 1) / BLOCK;
    let nose = head * cells / width;
    Window {
        views,
        frame,
        rail,
        nose,
        origin: head - nose,
        lamp: lamp * cells / width,
        lamp_h,
        bag: bag * cells / width,
    }
}

fn stamp(p: &mut Pic, sprite: &Pic, left: i32, top: i32) {
    for y in 0..sprite.h {
        for x in 0..sprite.w {
            let c = sprite.get(x, y);
            if c != 0 {
                p.fill(left + x, top + y, 1, 1, c);
            }
        }
    }
}

/// Expand whole pixels, clipping the last cell at the edge instead of stretching it.
fn expand(art: &Pic, w: i32, h: i32) -> Pic {
    let mut p = Pic::new(w, h, 0);
    for (y, rows) in p.px.chunks_mut((w * BLOCK) as usize).enumerate() {
        let (row, rest) = rows.split_at_mut(w as usize);
        for (x, cell) in row.chunks_mut(BLOCK as usize).enumerate() {
            cell.fill(art.get(x as i32, y as i32));
        }
        for r in rest.chunks_mut(w as usize) {
            r.copy_from_slice(row);
        }
    }
    p
}

fn curtains(p: &mut Pic, top: i32, bottom: i32, day: bool) {
    let velvet = picture(include_bytes!("../../assets/media/room/express/curtain.png"));
    let h = bottom - top;
    for y in 0..h {
        let sy = if y < 5 {
            y
        } else if y >= h - 20 {
            velvet.h - h + y
        } else {
            5 + (y - 5) * 72 / (h - 26).max(1)
        };
        for x in 0..velvet.w {
            let c = velvet.get(x, sy);
            if c == 0 {
                continue;
            }
            let ch = |s: u32| ((((c >> s) & 255) * if day { 132 } else { 104 } + 50) / 100).min(255) << s;
            let col = O | ch(16) | ch(8) | ch(0);
            for u in [4 + x, p.w - 5 - x] {
                p.fill(u, top + y, 1, 1, col);
            }
        }
    }
    for x in [6, 12, 18, 24] {
        for u in [x, p.w - 1 - x] {
            p.fill(u, top, 1, 4, O | if day { 0xf9c570 } else { 0xffc467 });
            p.fill(u, top + 1, 1, 1, O | if day { 0xfff1b6 } else { 0xffe4a2 });
        }
    }
}

fn sill(p: &mut Pic, y: i32, board: i32, day: bool, lamp: Option<i32>) {
    let wood = if day {
        [0xb46a38, 0xc78043, 0xd28b4d, 0xdc9855, 0xdc9855, 0xd28b4d, 0xc87e3f]
    } else {
        [0x753421, 0x853d25, 0x994b2b, 0xa3532d, 0xa3532d, 0x984829, 0x873e24]
    };
    p.fill(4, y, p.w - 8, 1, O | if day { 0x6e3021 } else { 0x351719 });
    p.fill(4, y + 1, p.w - 8, 1, O | if day { 0xd28148 } else { 0x984829 });
    for j in 0..board - y - 2 {
        let row = y + 2 + j;
        p.fill(4, row, p.w - 8, 1, O | wood[j as usize]);
        let mut i = 0;
        while i < p.w - 8 {
            let x = 4 + i + (11 * j + 13 * i) % 19;
            let grain = wood[if j > 2 { j - 1 } else { j + 1 } as usize];
            p.fill(x, row, (p.w - 4 - x).min(7 + (7 * i + j) % 23), 1, O | grain);
            i += 25 + (19 * j + i) % 31;
        }
        if let Some(cx) = lamp.filter(|_| !day) {
            for dx in -26_i32..=26 {
                let alpha = match dx.abs() {
                    0..=5 => 186,
                    6..=9 => 158,
                    10..=13 => 110,
                    14..=19 => 59,
                    _ => 31,
                };
                p.blend(cx + dx, row, 0xffbc50, alpha);
            }
        }
    }
}

fn lamp(p: &mut Pic, x: i32, floor: i32, day: bool, height: i32) {
    let sprite = picture(match (day, height) {
        (true, 26) => include_bytes!("../../assets/media/room/express/lamp-day-26.png"),
        (false, 26) => include_bytes!("../../assets/media/room/express/lamp-night-26.png"),
        (true, 39) => include_bytes!("../../assets/media/room/express/lamp-day-39.png"),
        (false, 39) => include_bytes!("../../assets/media/room/express/lamp-night-39.png"),
        (true, _) => include_bytes!("../../assets/media/room/express/lamp-day-33.png"),
        (false, _) => include_bytes!("../../assets/media/room/express/lamp-night-33.png"),
    });
    p.tint(x - 7, floor - 1, 18, 2, 0x240e11, 130);
    if !day {
        for dx in -6_i32..=6 {
            p.tint(x + dx, floor + 1, 1, 2, 0xffe4a2, (7 - dx.abs()) as u32 * 24);
        }
    }
    stamp(p, &sprite, x - 13, floor + 1 - sprite.h);
}

/// Lamp, suitcase and clock, with clearance on both sides.
pub const FULL_ROW: i32 = 484;

/// Space at the end of a short row, shared with the tile painter. The clock
/// itself is drawn over the tile so a new minute never invalidates the strip.
pub fn shelf_reserve(free: i32, room: i32) -> i32 {
    if free >= FULL_ROW && room >= 132 {
        FULL_ROW
    } else if free >= 328 && room >= 100 {
        328
    } else if free >= 136 && room >= 100 {
        136
    } else {
        0
    }
}

pub fn table(w: i32, h: i32, day: bool) -> Pic {
    let tones = if day {
        [0x8d4e2f, 0xb97040, 0xc78043, 0xd28b4d, 0xdc9855]
    } else {
        [0x48201b, 0x753421, 0x853d25, 0x994b2b, 0xa3532d]
    };
    let mut p = Pic::new((w + 3) / BLOCK, (h + 3) / BLOCK, O | tones[2]);
    for y in 0..p.h {
        let shade = match y % 19 {
            0 => 0,
            1 => 3,
            2..=4 => 1,
            _ => 2,
        };
        p.fill(0, y, p.w, 1, O | tones[shade]);
        if shade == 2 {
            for x in ((y * 31 % 49)..p.w).step_by(59) {
                p.fill(x, y, 7 + (x * 7 + y) % 21, 1, O | tones[if (y + x) % 3 == 0 { 1 } else { 3 }]);
            }
        }
    }
    expand(&p, w, h)
}

// Allow for descenders below the status line, including on wide screens
// where the header keeps its full height.
fn shelf_frame(h: i32) -> i32 {
    (crate::kit::chrome(72, h) + 16 + BLOCK - 1) / BLOCK
}

/// The blind starts just below the bridge, with its hem above the moving spines.
pub fn blind_top(h: i32) -> i32 {
    (shelf_frame(h) + if h < 900 { 25 } else { 30 }) * BLOCK
}

fn blind(p: &mut Pic, top: i32, hem: i32, floor: i32, day: bool, band: u32) {
    let (cloth, thread, seam, brass) = if day {
        (0xfff0d2, 0xf8e8c9, 0xd8bc8a, 0xb8672f)
    } else {
        (0x12393a, 0x143c3c, 0x30534c, 0xd99843)
    };
    p.fill(4, top, p.w - 8, hem - top, O | cloth);
    for y in (top..hem).step_by(3) {
        p.fill(4, y, p.w - 8, 1, O | thread);
    }
    for x in [6, p.w - 7] {
        for y in (top..hem).step_by(4) {
            p.fill(x, y, 1, 2, O | seam);
        }
    }
    for y in [top, hem - 2] {
        p.fill(4, y, p.w - 8, 1, O | seam);
    }
    p.fill(4, top + 1, p.w - 8, 1, O | brass);
    p.fill(4, hem - 1, p.w - 8, 1, O | brass);
    // Each shelf tile copies the first pixel of a row across its entire width.
    p.fill(0, hem, p.w, floor - hem, O | band);
    p.fill(0, hem, p.w, 2, O | crate::gfx::mix(band, 0x170c10, 72));
}

pub(super) fn wall(w: i32, h: i32, board: i32, day: bool, shelf: Option<(i32, u32)>) -> Pic {
    window(w, h, board, day, shelf, false)
}

pub fn desk(w: i32, h: i32, board: i32, day: bool) -> Pic {
    window(w, h, board, day, None, true)
}

fn window(w: i32, h: i32, board: i32, day: bool, shelf: Option<(i32, u32)>, desk: bool) -> Pic {
    let spec = if day { DAY } else { NIGHT };
    let mut p = Pic::new((w + 3) / BLOCK, (h + 3) / BLOCK, O | spec.floor);
    let mut l = layout(w, h);
    if desk {
        l.frame = 2;
    }
    if shelf.is_some() {
        l.frame = shelf_frame(h);
    }
    let b = (board + 2) / BLOCK;
    let top = l.frame + if h < 900 { 4 } else { 5 };
    let bottom = if shelf.is_some() {
        blind_top(h) / BLOCK
    } else {
        b - if l.lamp_h == 26 { 8 } else { 9 }
    };
    let view = picture(l.views[day as usize]);
    let rail = l.rail.min((bottom - top - if shelf.is_some() { 5 } else { 2 }).max(14));
    let dark = O | if day { 0x6e3021 } else { 0x351719 };
    p.fill(4, l.frame, p.w - 8, bottom - l.frame, dark);
    p.fill(
        4,
        l.frame + 1,
        p.w - 8,
        top - l.frame - 3,
        O | if day { 0xb95e35 } else { 0x7d3525 },
    );
    p.fill(4, top - 2, p.w - 8, 1, O | spec.rail[0]);
    p.fill(4, top - 1, p.w - 8, 1, O | if day { 0x78381c } else { 0x522618 });
    for y in 0..bottom - top {
        let sy = if y <= rail || shelf.is_some() {
            y + l.rail - rail
        } else {
            l.rail + (y - rail) * (view.h - l.rail) / (bottom - top - rail)
        };
        for x in 8..p.w - 8 {
            // Repeat complete coaches (25 columns) and viaduct arches (27).
            let sx = x + l.origin;
            let sx = if sx < 0 {
                sx.rem_euclid(if sy < l.rail { 100 } else { 108 })
            } else if sx >= view.w {
                view.w - 1 - (sx - view.w) % 54
            } else {
                sx
            };
            p.fill(x, top + y, 1, 1, view.get(sx, sy));
        }
    }
    if let Some((hem, band)) = shelf {
        curtains(&mut p, l.frame + 1, bottom, day);
        blind(&mut p, bottom, hem / BLOCK, b, day, band);
        return expand(&p, w, h);
    }
    let decorated = !desk && cozy_extras::on(Extra::Decorations);
    sill(&mut p, bottom, b, day, decorated.then_some(l.lamp));
    curtains(&mut p, l.frame + 1, bottom + 2, day);
    if decorated {
        lamp(&mut p, l.lamp, b - 3, day, l.lamp_h);
    }
    expand(&p, w, h)
}

/// The case may travel along its shelf, but its final position must leave the
/// locomotive clear, including on a long shelf with the cursor at the far end.
pub fn case_limit(w: i32, h: i32, case_width: f32) -> i32 {
    let l = layout(w, h);
    let left = (l.lamp - 13) * BLOCK;
    if cozy_extras::on(Extra::Decorations) && case_width + 48.0 <= left as f32 {
        left
    } else {
        (l.nose - 28) * BLOCK
    }
}

pub fn board(w: i32, h: i32, day: bool) -> Pic {
    let colors = if day {
        [
            0xf5b468, 0xb95e35, 0xb95e35, 0x6e3021, 0x317b69, 0x175347, 0xe79945, 0x0d2421, 0x0e3c36,
        ]
    } else {
        [
            0xc16c36, 0x7d3525, 0x7d3525, 0x351719, 0x236156, 0x10403a, 0xd99843, 0x08191b, 0x0b2b29,
        ]
    };
    let mut p = Pic::new(w, h, O | colors[8]);
    for (i, c) in colors.iter().enumerate() {
        p.fill(0, i as i32 * BLOCK, w, BLOCK, O | *c);
    }
    p
}

pub fn compartment(w: i32, inner: i32, day: bool) -> Pic {
    let wood = if day {
        [0x6a3827, 0x8d4e2f, 0xa85d35, 0xb97040, 0xc9854e]
    } else {
        [0x261117, 0x361718, 0x48201b, 0x56261c, 0x68301e]
    };
    let edge = if day {
        [0x0d2421, 0x317b69, 0x175347, 0xe79945, 0x0e3c36, 0x0e3c36, 0x3c1a17]
    } else {
        [0x08191b, 0x236156, 0x10403a, 0xd99843, 0x0b2b29, 0x0b2b29, 0x1f0e14]
    };
    let h = inner + crate::cabinet::BOARD;
    let mut p = Pic::new((w + 3) / BLOCK, (h + 3) / BLOCK, O | edge[4]);
    let floor = (inner + 2) / BLOCK;
    let width = p.w - 14;
    let step = (width / ((width + 18) / 36).max(1)).max(2);
    for y in 0..floor {
        for x in 0..width {
            let u = x % step;
            let d = x.min(width - 1 - x);
            let mut shade: usize = match y {
                0..=1 => 0,
                2..=4 => 1,
                5..=8 => 2,
                _ => 3,
            };
            shade = shade.min(match d {
                0..=1 => 0,
                2..=3 => 1,
                4..=6 => 2,
                _ => 3,
            });
            let grain = (y - 10 + x / step * 11) % 37;
            if u == 0 {
                shade = shade.saturating_sub(2);
            } else if y > 8 && d > 6 && u == 1 {
                shade = 4;
            } else if y > 10 && d > 7 {
                if u == step - 1 || ((u == 4 || u == step - 4) && grain < 8) {
                    shade = 2;
                }
                if u == 5 && grain < 5 {
                    shade = 4;
                }
            }
            if y >= floor - 6 {
                shade = [1, 2, 3, 3, 4, 4][(y + 6 - floor) as usize];
            }
            p.fill(7 + x, y, 1, 1, O | wood[shade]);
        }
    }
    for (x, c) in edge.into_iter().enumerate() {
        for u in [x as i32, p.w - 1 - x as i32] {
            p.fill(u, 0, 1, floor, O | c);
        }
    }
    p.fill(5, floor, p.w - 10, 1, O | if day { 0xf5b468 } else { 0xc16c36 });
    p.fill(6, floor + 1, p.w - 12, 1, O | if day { 0xb95e35 } else { 0x7d3525 });
    p.fill(3, p.h - 4, p.w - 6, 1, O | edge[3]);
    p.fill(0, p.h - 2, p.w, 2, O | edge[0]);
    expand(&p, w, h)
}

fn clock(minute: Option<u16>) -> Pic {
    let mut p = picture(include_bytes!("../../assets/media/room/express/clock.png"));
    for y in 4..=17 {
        for x in 3..=16 {
            if (2 * x - 19) * (2 * x - 19) + (2 * y - 21) * (2 * y - 21) < 177 {
                p.fill(x, y, 1, 1, O | if y < 6 { 0xeed9a4 } else { 0xfff0cd });
            }
        }
    }
    for (x, y) in [(10, 5), (4, 10), (15, 10), (10, 16)] {
        p.fill(x, y, 1, 1, O | 0x90643c);
    }
    if let Some(m) = minute {
        for (period, length) in [(720, 38), (60, 57)] {
            let angle = std::f32::consts::TAU * (m % period) as f32 / period as f32;
            let (sin, cos) = angle.sin_cos();
            for r in 0..=length {
                let d = r as f32 / 10.0;
                p.fill(10 + (d * sin).round() as i32, 10 - (d * cos).round() as i32, 1, 1, O | 0x3b1b20);
            }
        }
    }
    p
}

/// The same minute as the status corner (including its zone and snapshot clock).
/// The dial repeats after twelve hours, so AM and PM give the same reading.
#[derive(Default)]
pub struct Luggage {
    bags: [Option<Rc<Pic>>; 2],
    dial: Option<(Option<u16>, Rc<Pic>)>,
}

impl Luggage {
    pub fn pieces(&mut self, day: bool, time: Option<&str>) -> [Rc<Pic>; 2] {
        let minute = time
            .and_then(|s| s.split_whitespace().next())
            .and_then(crate::room_light::parse_hhmm)
            .map(|t| t as u16 % 720);
        let enlarge = |p: Pic| Rc::new(expand(&p, p.w * BLOCK, p.h * BLOCK));
        // A crossfade paints both appearances in the same frame.
        let bag = self.bags[day as usize].get_or_insert_with(|| {
            enlarge(picture(if day {
                include_bytes!("../../assets/media/room/express/bag-day.png")
            } else {
                include_bytes!("../../assets/media/room/express/bag-night.png")
            }))
        });
        if self.dial.as_ref().is_none_or(|(m, _)| *m != minute) {
            self.dial = Some((minute, enlarge(clock(minute))));
        }
        [bag.clone(), self.dial.as_ref().unwrap().1.clone()]
    }

    pub fn start(w: i32, h: i32) -> i32 {
        layout(w, h).bag * BLOCK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_dial_changes_at_the_next_minute() {
        let mut props = Luggage::default();
        let [bag, dial] = props.pieces(false, Some("21:05"));
        let [_, same] = props.pieces(false, Some("9:05 PM"));
        let [kept, next] = props.pieces(false, Some("21:06"));
        assert!(Rc::ptr_eq(&dial, &same));
        assert!(Rc::ptr_eq(&bag, &kept));
        assert!(dial.px != next.px);
        let [day, morning] = props.pieces(true, Some("09:05"));
        assert!(day.px != bag.px);
        assert!(morning.px == dial.px);
        assert!(Rc::ptr_eq(&bag, &props.pieces(false, Some("09:05"))[0]));
        assert!(Rc::ptr_eq(&day, &props.pieces(true, Some("09:05"))[0]));
    }

    #[test]
    fn short_screens_keep_the_shelf_header_clear_of_the_frame() {
        for (w, h) in [(1280, 720), (1024, 768)] {
            let p = wall(w, h, 640, false, Some((415, 0x361718)));
            let header_bottom = crate::kit::chrome(72, h) + 12;
            assert!(p.px[..(header_bottom * w) as usize].iter().all(|&c| c == O | NIGHT.floor));
        }
    }

    #[test]
    fn blind_leaves_solid_rows_for_the_scrolling_tiles_and_uses_one_grid() {
        for day in [false, true] {
            let p = wall(1024, 768, 660, day, Some((415, 0x4e301a)));
            for y in 0..p.h {
                let row = &p.px[(y * p.w) as usize..((y + 1) * p.w) as usize];
                assert!(row.chunks(BLOCK as usize).all(|cell| cell.iter().all(|&c| c == cell[0])));
                if y % BLOCK != 0 {
                    assert!(row == &p.px[((y - 1) * p.w) as usize..(y * p.w) as usize]);
                }
                if y >= 415 {
                    assert!(row.iter().all(|&c| c == row[0]), "row {y} would leave seams");
                }
            }
        }
    }
}
