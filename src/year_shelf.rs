//! "Your year on pocket-ui": the Year (and Month) in review as the Keepsake Shelf (docs/HISTORY.md, "Your year"). Each
//! card is a scene on one wooden board: the player's real boxes and spines (made by the App the way the Shelf look makes
//! them and handed in as a [`Stage`]), a few pixel props from the room (lamp, window, cocoa, a sleeping pet), and short
//! words. A card that comes up plays a short animation in pocket-ui's way (the lamp clicks on, a box comes off the shelf
//! and turns to its front, the TV warms up, photos get pinned), never longer than [`ANIM`]; with Motion off it is at rest
//! at once. The finale's Y saves two posters ([`poster`]): 1080x1920 for a phone and stories, 1080x1080 for feeds.
//!
//! Nothing here reads a file or the clock: the counts come from `play_history::review`, the pictures from the Stage,
//! the time since the card came up from the caller.

use std::rc::Rc;
use std::sync::OnceLock;

use crate::cabinet::Size;
use crate::cabinet_art::{self as art, Pic, Turn};
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::palette::{pal, Palette, MARGIN};
use crate::play_history::{self as ph, Card, GameTime, Moment, PlayTime, Review, Span};
use crate::system_art::Sprite;
use crate::text::{Face, Text};
use crate::ui_art::{self, Art, Sticker};

/// The longest a card's animation runs, in seconds: frames are asked for until then.
pub const ANIM: f32 = 1.6;

// ---- what the App hands in ---------------------------------------------------------------------------------------

/// One game as a card shows it: its case's front (with its cover) and its spine, as the Shelf look makes them, and its
/// case's size (`Medium::size`, for the turn).
#[derive(Clone, Default)]
pub struct Shown {
    pub front: Option<Rc<Pic>>,
    pub spine: Option<Rc<Pic>>,
    pub size: Option<Size>,
}

/// What a card needs besides its counts: the games of its [`slots`] in order, the TV with the console's game on it, the
/// console's drawing, the photos, the games standing on an empty shelf, and how many games the shelf holds.
#[derive(Clone, Default)]
pub struct Stage {
    pub companion: Option<crate::room_props::Pet>,
    pub games: Vec<Shown>,
    /// The TV of the console's era with nothing on it, and with the game's picture on its glass; the glass's box.
    pub tv: Option<(Rc<Pic>, Rc<Pic>, (i32, i32, i32, i32))>,
    pub console: Option<&'static Sprite>,
    pub photos: Vec<Option<Rc<Image>>>,
    /// Spines of the shelf's first games, for the card of a player who hasn't played yet.
    pub shelf: Vec<Rc<Pic>>,
    pub shelf_count: usize,
}

/// A game a card shows and how: `front`: the most room its case's front may take (height, width); `spine`: as a spine.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub game: GameTime,
    pub front: Option<(i32, i32)>,
    pub spine: bool,
}

/// The height a case's front is made at to fit `max_h` x `max_w` (a Super Nintendo or Nintendo 64 box is wider than
/// high).
pub fn fit_h(size: Size, max_h: i32, max_w: i32) -> i32 {
    let (fw, fh) = (size.front.max(1) as f32, size.front_h.max(1) as f32);
    (max_h as f32).min(max_w as f32 * fh / fw).round().max(8.0) as i32
}

/// Design units: the layouts are made for 960 lines and follow the canvas's height.
fn u(c_h: i32, v: f32) -> i32 {
    (v * c_h as f32 / 960.0).round() as i32
}

/// The games a card shows, in the order the Stage hands them in, and how large (on a `w` x `h` canvas).
pub fn slots(review: &Review, card: &Card, w: i32, h: i32) -> Vec<Slot> {
    let front = |g: &GameTime, mh: f32, mw: f32| Slot { game: g.clone(), front: Some((u(h, mh), u(h, mw).min(w / 3))), spine: true };
    let spine = |g: &GameTime| Slot { game: g.clone(), front: None, spine: true };
    match card {
        Card::Overview { .. } => review.summary.games.iter().take(8).map(spine).collect(),
        Card::First { moment, new, .. } => std::iter::once(front(&moment.game, 330.0, 380.0)).chain(new.iter().map(spine)).collect(),
        Card::TopGame { game, next, .. } => std::iter::once(front(game, 420.0, 430.0)).chain(next.iter().map(spine)).collect(),
        Card::Stack { games, .. } => games.iter().map(spine).collect(),
        Card::Sittings { longest, back } => {
            let mut v = Vec::new();
            if let Some(m) = longest {
                v.push(front(&m.game, 230.0, 330.0));
            }
            if let Some(b) = back {
                v.push(front(&b.game, 230.0, 330.0));
            }
            v
        }
        Card::Trophies { games, .. } => games.iter().take(4).map(|(g, _)| front(g, 250.0, 300.0)).collect(),
        Card::Finale { .. } => {
            let mut v: Vec<Slot> = review.poster_games().iter().take(1).map(|g| front(g, 280.0, 320.0)).collect();
            v.extend(review.poster_games().iter().skip(1).take(4).map(spine));
            v
        }
        _ => Vec::new(),
    }
}

// ---- the room's pieces -------------------------------------------------------------------------------------------

/// Pixel art of the room used by the cards (assets/media/props, how each was made in its `pixellab-assets.json`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Piece {
    DeskLamp,
    Plinth,
    Cubby,
    Corkboard,
    Camera,
    Blanket,
    Tape,
    Cocoa,
    Sprig,
    Bookend,
    Trophy,
    Polaroid,
    WindowNight,
    WindowSnowNight,
    WindowSnowDay,
    WindowMorning,
}

const PIECES: [(Piece, &[u8]); 16] = [
    (Piece::DeskLamp, include_bytes!("../assets/media/props/year_desk_lamp.png")),
    (Piece::Plinth, include_bytes!("../assets/media/props/year_plinth.png")),
    (Piece::Cubby, include_bytes!("../assets/media/props/year_cubby.png")),
    (Piece::Corkboard, include_bytes!("../assets/media/props/year_corkboard.png")),
    (Piece::Camera, include_bytes!("../assets/media/props/year_camera.png")),
    (Piece::Blanket, include_bytes!("../assets/media/props/year_blanket.png")),
    (Piece::Tape, include_bytes!("../assets/media/props/year_tape.png")),
    (Piece::Cocoa, include_bytes!("../assets/media/props/cocoa.png")),
    (Piece::Sprig, include_bytes!("../assets/media/props/fir_sprig.png")),
    (Piece::Bookend, include_bytes!("../assets/media/props/bookend.png")),
    (Piece::Trophy, include_bytes!("../assets/media/props/trophy.png")),
    (Piece::Polaroid, include_bytes!("../assets/media/album/polaroid.png")),
    (Piece::WindowNight, include_bytes!("../assets/media/props/window_night.png")),
    (Piece::WindowSnowNight, include_bytes!("../assets/media/props/window_snow_night.png")),
    (Piece::WindowSnowDay, include_bytes!("../assets/media/props/window_snow_day.png")),
    (Piece::WindowMorning, include_bytes!("../assets/media/props/window_morning.png")),
];

/// A piece's picture, decoded on first use (cropped to what it shows).
pub fn piece(p: Piece) -> &'static Sprite {
    static DECODED: [OnceLock<Sprite>; PIECES.len()] = [const { OnceLock::new() }; PIECES.len()];
    let i = PIECES.iter().position(|(q, _)| *q == p).unwrap_or(0);
    DECODED[i].get_or_init(|| crate::system_art::decode(PIECES[i].1).map(trim).unwrap_or(Sprite { w: 1, h: 1, px: vec![0] }))
}

/// A sprite without its clear rows and columns around.
fn trim(s: Sprite) -> Sprite {
    let (w, h) = (s.w as usize, s.h as usize);
    let on = |x: usize, y: usize| s.px[y * w + x] >> 24 != 0;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if on(x, y) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 >= x1 {
        return s;
    }
    let px = (y0..y1).flat_map(|y| s.px[y * w + x0..y * w + x1].to_vec()).collect();
    Sprite { w: (x1 - x0) as u32, h: (y1 - y0) as u32, px }
}

/// The room's pixel size on a canvas `h` lines high: whole design pixels per pixel of art, so it stays crisp (2 screen
/// pixels on a 640x480 panel, 3 on the Brick's 768 lines, 4 on 1080).
pub fn pixel(h: i32) -> i32 {
    ((h as f32 / 256.0).round() as i32).max(2)
}

/// A sprite at (x, y), each of its pixels `k` x `k`, `flip`ped left to right; dimmed towards black by `dim` (0-255).
pub fn paint_sprite(c: &mut Canvas, s: &Sprite, x: i32, y: i32, k: i32, flip: bool, dim: u8) {
    let (w, h) = (s.w as i32, s.h as i32);
    for sy in 0..h {
        let y0 = y + sy * k;
        if y0 + k <= 0 || y0 >= c.h {
            continue;
        }
        let mut sx = 0;
        while sx < w {
            let at = |i: i32| s.px[(sy * w + if flip { w - 1 - i } else { i }) as usize];
            let p = at(sx);
            if p >> 24 < 128 {
                sx += 1;
                continue;
            }
            let mut end = sx + 1;
            while end < w && at(end) == p {
                end += 1;
            }
            let col = if dim > 0 { mix(p & 0xffffff, 0x000000, dim as u32) } else { p & 0xffffff };
            c.rect(x + sx * k, y0, (end - sx) * k, k, col);
            sx = end;
        }
    }
}

/// A piece standing on the board at `x` (its left edge), its bottom on `floor`; returns its width.
fn stand(c: &mut Canvas, p: Piece, x: i32, floor: i32, k: i32, flip: bool) -> i32 {
    stand_sprite(c, piece(p), x, floor, k, flip)
}

fn stand_sprite(c: &mut Canvas, s: &Sprite, x: i32, floor: i32, k: i32, flip: bool) -> i32 {
    let (w, h) = (s.w as i32 * k, s.h as i32 * k);
    if pal().void & 0xff < 0x80 {
        art::soft_shadow(c, x + k, floor - k, w - 2 * k, 2 * k, 3 * k, 0.35, (0, c.h));
    }
    paint_sprite(c, s, x, floor - h, k, flip, 0);
    seen_thing("piece", x, floor - h, w, h);
    w
}

fn sprite_pic(s: &Sprite, k: i32) -> Pic {
    let (w, h) = (s.w as i32 * k, s.h as i32 * k);
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            px[(y * w + x) as usize] = s.px[((y / k) * s.w as i32 + x / k) as usize];
        }
    }
    Pic::of(w, h, px)
}

/// A sticker (`ui_art`) stamped on at `(cx, cy)`, `k` times its size, turned `deg`: from a little larger to its place
/// over a quarter second from `t0` (at rest when `t` is past it).
fn stamp(c: &mut Canvas, s: Sticker, cx: i32, cy: i32, k: f32, deg: f32, t: f32, t0: f32) {
    let Some(sp) = ui_art::get(Art::Sticker(s)) else { return };
    let x = ((t - t0) / 0.25).clamp(0.0, 1.0);
    if x <= 0.0 {
        return;
    }
    let grow = 1.0 + 0.35 * (1.0 - ease(x));
    let pic = sprite_pic(sp, 1);
    art::blit_pose(c, &pic, cx as f32, cy as f32, k * grow, deg.to_radians(), (255.0 * x.min(1.0) * 2.0).min(255.0) as u32, None, (0, c.h));
    let (bx, by, bw, bh) = sticker_box(s, cx, cy, k);
    seen_thing("sticker", bx, by, bw, bh);
}

/// The box a sticker stamped at `(cx, cy)`, `k` times its size, covers at rest.
fn sticker_box(s: Sticker, cx: i32, cy: i32, k: f32) -> (i32, i32, i32, i32) {
    ui_art::get(Art::Sticker(s)).map_or((cx, cy, 0, 0), |sp| {
        let (w, h) = ((sp.w as f32 * k) as i32, (sp.h as f32 * k) as i32);
        (cx - w / 2, cy - h / 2, w, h)
    })
}

fn ease(t: f32) -> f32 {
    crate::motion::ease_out(t)
}

/// 0-1 through `t0`..`t0 + d`.
fn span(t: f32, t0: f32, d: f32) -> f32 {
    ((t - t0) / d).clamp(0.0, 1.0)
}

// ---- what a card painted where (the layout tests) ----------------------------------------------------------------

/// What a card painted where: every text with the rows it was painted in, and every object in the room, as boxes
/// (x, y, w, h). Kept only while a test asks (`seen`); painting outside tests records nothing.
#[cfg(test)]
#[derive(Default, Debug)]
struct Seen {
    said: Vec<Said>,
    things: Vec<(&'static str, (i32, i32, i32, i32))>,
}

/// A text as it was to be said (translated) and the rows it was painted in, with their ink boxes.
#[cfg(test)]
#[derive(Debug)]
struct Said {
    whole: String,
    rows: Vec<String>,
    boxes: Vec<(i32, i32, i32, i32)>,
}

#[cfg(test)]
thread_local! {
    static SEEN: std::cell::RefCell<Option<Seen>> = const { std::cell::RefCell::new(None) };
}

/// Records an object standing at `(x, y)`, `w` x `h` (tests only).
#[inline]
fn seen_thing(what: &'static str, x: i32, y: i32, w: i32, h: i32) {
    #[cfg(test)]
    SEEN.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.things.push((what, (x, y, w, h)));
        }
    });
    #[cfg(not(test))]
    let _ = (what, x, y, w, h);
}

#[cfg(test)]
fn seen_said(whole: String, rows: Vec<String>, boxes: Vec<(i32, i32, i32, i32)>) {
    SEEN.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.said.push(Said { whole, rows, boxes });
        }
    });
}

/// The box a row of text inks: from about its cap height over the baseline to its descenders under it.
#[cfg(test)]
fn ink_box(text: &mut Text, face: Face, px: u32, x: i32, baseline: i32, s: &str) -> (i32, i32, i32, i32) {
    let size = crate::type_scale::px(px) as i32;
    (x, baseline - size * 3 / 4, text.width(face, px, s), size)
}

/// A text painted by hand (not through `Words`), drawn and recorded the same way.
#[allow(clippy::too_many_arguments)]
fn say(c: &mut Canvas, text: &mut Text, face: Face, px: u32, x: i32, baseline: i32, color: u32, english: &str, shown: &str) {
    text.draw(c, face, px, x, baseline, color, shown);
    #[cfg(test)]
    {
        let b = ink_box(text, face, px, x, baseline, shown);
        seen_said(crate::i18n::tr(english), vec![crate::i18n::tr(shown)], vec![b]);
    }
    #[cfg(not(test))]
    let _ = english;
}

// ---- the scene ---------------------------------------------------------------------------------------------------

/// Where things stand on a card.
struct Scene {
    /// The board's top: everything stands on it.
    floor: i32,
    board_h: i32,
    /// Pixel art's size.
    k: i32,
    /// The words' top line.
    top: i32,
    /// The page's light (0-1): the lamp coming on at the start of the first card.
    lamp: f32,
}

/// A screen noticeably taller than 4:3 for its width (the 720x720 square).
fn square(w: i32, h: i32) -> bool {
    h * 4 > w * 3 + w / 10
}

fn scene(c: &Canvas) -> Scene {
    let k = pixel(c.h);
    let board_h = 6 * k;
    let floor = crate::kit::content_bottom(c.h) - u(c.h, 14.0) - board_h;
    // On a square the words come down by a third of the height over 4:3, so the picture is one block, not words at the
    // top and the shelf at the bottom with nothing between.
    let extra = if square(c.w, c.h) { (c.h - c.w * 3 / 4).max(0) / 3 } else { 0 };
    Scene { floor, board_h, k, top: crate::kit::chrome(150, c.h) + extra, lamp: 1.0 }
}

/// What the room behind a card was painted for: the same in every frame of a card's animation, so it is painted once and
/// copied after (the lamp's light over a whole 1440x1440 square is the costly part on an H700).
type RoomKey = (i32, i32, usize, Palette, Option<i32>, i32, i32);

thread_local! {
    static ROOM: std::cell::RefCell<Option<(RoomKey, Vec<u32>)>> = const { std::cell::RefCell::new(None) };
}

/// The wall, the light of the lamp at `lamp_x` (None: no lamp) and the board along the bottom.
fn room(c: &mut Canvas, sc: &Scene, lamp_x: Option<i32>) {
    if let Some(lx) = lamp_x {
        let (x, y, w, h) = lamp_box(sc, lx);
        seen_thing("lamp", x, y, w, h);
    }
    let key: RoomKey = (c.w, c.h, c.pixels().len(), pal(), lamp_x, (sc.lamp * 64.0) as i32, sc.floor);
    let hit = ROOM.with(|r| match &*r.borrow() {
        Some((k, px)) if *k == key && px.len() == c.pixels().len() => {
            c.pixels_mut().copy_from_slice(px);
            true
        }
        _ => false,
    });
    if hit {
        return;
    }
    paint_room(c, sc, lamp_x);
    let px = c.pixels().to_vec();
    ROOM.with(|r| *r.borrow_mut() = Some((key, px)));
}

fn paint_room(c: &mut Canvas, sc: &Scene, lamp_x: Option<i32>) {
    let p = pal();
    c.clear(p.void);
    let dark = p.void & 0xff < 0x80;
    if let Some(lx) = lamp_x {
        let glow = if dark { 0xf2b04a } else { 0xfff2d0 };
        art::glow(c, lx, sc.floor - u(c.h, 100.0), u(c.h, 420.0), u(c.h, 300.0), glow, 0.09 * sc.lamp);
        let lamp = piece(Piece::DeskLamp);
        let flip = lx < c.w / 2;
        let x = if flip { lx - lamp.w as i32 * sc.k / 2 } else { lx - lamp.w as i32 * sc.k / 2 };
        stand(c, Piece::DeskLamp, x, sc.floor + sc.k, sc.k, flip);
    }
    let board = art::top_board(c.w + 32, sc.board_h);
    art::blit(c, &board, -16, sc.floor, 256, (0, c.h));
    if dark {
        art::soft_shadow(c, -16, sc.floor + sc.board_h, c.w + 32, u(c.h, 10.0), u(c.h, 14.0), 0.5, (0, c.h));
    }
}

/// A window on the wall at its right, in the light of the hour (`light`: the page is light).
fn window(c: &mut Canvas, sc: &Scene, which: Piece, x_right: i32, y: i32, k: i32) {
    let s = piece(which);
    paint_sprite(c, s, x_right - s.w as i32 * k, y, k, false, if sc.lamp < 1.0 { ((1.0 - sc.lamp) * 120.0) as u8 } else { 0 });
    seen_thing("window", x_right - s.w as i32 * k, y, s.w as i32 * k, s.h as i32 * k);
}

fn window_for(night: bool) -> Piece {
    if !night {
        Piece::WindowSnowDay
    } else {
        Piece::WindowSnowNight
    }
}

/// Spines standing side by side from `x` on the board, rising into place one after the other from `t0`. Returns
/// where the row ends.
fn spines(c: &mut Canvas, sc: &Scene, pics: &[&Pic], x: i32, gap: i32, max_x: i32, t: f32, t0: f32) -> i32 {
    let mut x = x;
    for (i, p) in pics.iter().enumerate() {
        if x + p.w > max_x {
            break;
        }
        let a = ease(span(t, t0 + i as f32 * 0.07, 0.3));
        if a > 0.0 {
            let lift = ((1.0 - a) * u(c.h, 40.0) as f32) as i32;
            art::blit(c, p, x, sc.floor - p.h + lift, 256, (0, sc.floor + 1));
            seen_thing("spine", x, sc.floor - p.h, p.w, p.h);
        }
        x += p.w + gap;
    }
    x
}

/// Where `spines` puts `pics` from `x` (at rest): their boxes.
fn spine_boxes(sc: &Scene, pics: &[&Pic], x: i32, gap: i32, max_x: i32) -> Vec<(i32, i32, i32, i32)> {
    let mut x = x;
    let mut out = Vec::new();
    for p in pics {
        if x + p.w > max_x {
            break;
        }
        out.push((x, sc.floor - p.h, p.w, p.h));
        x += p.w + gap;
    }
    out
}

/// The desk lamp's box when `room` stands it at `lamp_x`.
fn lamp_box(sc: &Scene, lamp_x: i32) -> (i32, i32, i32, i32) {
    let lamp = piece(Piece::DeskLamp);
    let (w, h) = (lamp.w as i32 * sc.k, lamp.h as i32 * sc.k);
    (lamp_x - w / 2, sc.floor + sc.k - h, w, h)
}

/// `bottom` for words painted from `x` within `w`, raised above every box of `under` that stands in their column, with
/// room for the letters under the baseline: nothing on the board runs into a card's words (the new games' spines did on
/// the 720 and 768 line screens).
fn above(c_h: i32, bottom: i32, x: i32, w: i32, under: &[(i32, i32, i32, i32)]) -> i32 {
    let gap = u(c_h, 12.0) + crate::type_scale::px(28) as i32 / 3;
    under.iter().filter(|b| b.0 < x + w && b.0 + b.2 > x).fold(bottom, |m, b| m.min(b.1 - gap))
}

/// The width words from `x` may take before the box `b` standing at their column's end (the lamp at the right): a
/// lamp beside the words takes width from them, not height.
fn left_of(c_h: i32, x: i32, w: i32, b: (i32, i32, i32, i32)) -> i32 {
    if b.0 > x { w.min(b.0 - u(c_h, 16.0) - x) } else { w }
}

/// The width words from `x` may take before the window hung at `right` (`window`) with a gap: a line ran under its
/// frame in German.
fn before_window(c_h: i32, sc: &Scene, which: Piece, right: i32, x: i32, w: i32) -> i32 {
    w.min(right - piece(which).w as i32 * sc.k - u(c_h, 24.0) - x)
}

/// A case's front standing on the board centred on `cx`, its bottom at `floor` (lifted `lift`); with its spine it comes
/// off the shelf first: up, then turned to its front (from `t0`, over `d` seconds). Returns its box.
#[allow(clippy::too_many_arguments)]
fn front_out(c: &mut Canvas, g: &Shown, cx: i32, floor: i32, t: f32, t0: f32, d: f32, shadow: bool) -> Option<(i32, i32, i32, i32)> {
    let front = g.front.as_ref()?;
    let (fw, fh) = (front.w, front.h);
    let x = cx - fw / 2;
    let y = floor - fh;
    let k = span(t, t0, d);
    if shadow && pal().void & 0xff < 0x80 {
        art::soft_shadow(c, x + 4, floor - 6, fw - 8, 8, u(c.h, 16.0), 0.55 * k.max(0.3), (0, c.h));
    }
    match (&g.spine, g.size) {
        (Some(spine), Some(size)) if k < 1.0 => {
            // Up out of the shelf (the first third), then round to its front.
            let up = ease((k / 0.33).min(1.0));
            let turned = ease(((k - 0.33) / 0.67).clamp(0.0, 1.0));
            let lift = (up * (1.0 - turned)) * u(c.h, 30.0) as f32;
            let scale = fh as f32 / size.front_h.max(1) as f32;
            let turn = Turn { cx: cx as f32, cy: floor as f32 - fh as f32 / 2.0 - lift, scale, turned, shade: 256 };
            art::draw_turning(c, spine, front, size, turn, (0, c.h));
        }
        _ => art::blit(c, front, x, y, 256, (0, c.h)),
    }
    seen_thing("front", x, y, fw, fh);
    Some((x, y, fw, fh))
}

/// The words of a card: a kicker over a title (wrapped to two lines, fitted), a hero figure, then lines; painted from
/// `(x, y)` within `w` (`paint` returns the y under the last line).
struct Words {
    kicker: String,
    title: String,
    title_px: u32,
    hero_px: u32,
    hero: Option<(String, u32)>,
    lines: Vec<(String, u32)>,
    /// The size steps it tries (`STEPS`; `BIG_FIGURE_STEPS` for a figure far larger than the words).
    steps: &'static [(u32, f32)],
}

fn words(kicker: impl Into<String>, title: impl Into<String>) -> Words {
    Words { kicker: kicker.into(), title: title.into(), title_px: 67, hero_px: 96, hero: None, lines: Vec::new(), steps: &STEPS }
}

impl Words {
    fn hero(mut self, s: impl Into<String>, color: u32) -> Self {
        self.hero = Some((s.into(), color));
        self
    }
    fn line(mut self, s: impl Into<String>, color: u32) -> Self {
        let s = s.into();
        if !s.is_empty() {
            self.lines.push((s, color));
        }
        self
    }
    fn big(mut self, px: u32) -> Self {
        self.title_px = px;
        self
    }
    fn hero_px(mut self, px: u32) -> Self {
        self.hero_px = px;
        // A figure several times the lines' size gives way first: the lines are what Large text is for.
        if px >= 120 {
            self.steps = &BIG_FIGURE_STEPS;
        }
        self
    }

    /// The first of `STEPS` at which the words fit `w` with every baseline at `bottom` or above, uncut (None: only cut).
    fn step_for(&self, text: &mut Text, y: i32, w: i32, bottom: i32) -> Option<usize> {
        self.steps.iter().position(|&step| {
            let (plan, _, whole) = self.plan(text, y, w, step, false);
            whole && plan.last().is_none_or(|l| l.baseline <= bottom)
        })
    }

    /// Of two places for the words, (width, bottom) each, the one that keeps them larger (the first on a tie); the
    /// wider when neither holds them uncut, as it cuts the least.
    fn roomier(&self, text: &mut Text, y: i32, a: (i32, i32), b: (i32, i32)) -> (i32, i32) {
        match (self.step_for(text, y, a.0, a.1), self.step_for(text, y, b.0, b.1)) {
            (Some(x), Some(z)) => if z < x { b } else { a },
            (None, Some(_)) => b,
            (Some(_), None) => a,
            (None, None) => if b.0 > a.0 { b } else { a },
        }
    }

    /// The height the words take within `w` at `STEPS[step]`, none cut: the room to keep for them.
    fn height(&self, text: &mut Text, w: i32, step: usize) -> i32 {
        self.plan(text, 0, w, self.steps[step.min(self.steps.len() - 1)], false).1
    }

    /// Paints the words from `(x, y)` within `w`, every baseline at `bottom` or above: at the largest of `STEPS` they
    /// fit at, the lines first a size smaller, then the title and the figure too. Only when even the smallest does not fit
    /// is anything cut, and then never silently: each line takes at most two rows and the last row that fits ends with
    /// "…" for what follows. Returns the y under the last line.
    fn paint(&self, c: &mut Canvas, text: &mut Text, x: i32, y: i32, w: i32, bottom: i32) -> i32 {
        self.paint_from(c, text, x, y, w, bottom, 0)
    }

    /// `paint`, trying the size steps from `first` on: words beside other words take the same size (`step_for` of each).
    #[allow(clippy::too_many_arguments)]
    fn paint_from(&self, c: &mut Canvas, text: &mut Text, x: i32, y: i32, w: i32, bottom: i32, first: usize) -> i32 {
        let fitting = self.steps.iter().skip(first).find_map(|&step| {
            let (plan, end, whole) = self.plan(text, y, w, step, false);
            (whole && plan.last().is_none_or(|l| l.baseline <= bottom)).then_some((plan, end))
        });
        let (plan, end) = fitting.unwrap_or_else(|| {
            let (mut plan, end, _) = self.plan(text, y, w, self.steps[self.steps.len() - 1], true);
            let end = cut(text, &mut plan, bottom, w).unwrap_or(end);
            (plan, end)
        });
        for l in &plan {
            text.draw(c, l.face, l.px, x, l.baseline, l.color, &l.text);
        }
        #[cfg(test)]
        self.note(text, &plan, x);
        end
    }

    /// Every row of the words from `y` within `w` at a size `step` (`STEPS`), with its baseline, the y under the last,
    /// and whether the title and the figure took two rows at most each, uncut; `cap`: each text in at most two rows,
    /// the second ending with "…" when it runs on (the title and the figure always so).
    fn plan(&self, text: &mut Text, y: i32, w: i32, (body, k): (u32, f32), cap: bool) -> (Vec<Row>, i32, bool) {
        let mut whole = true;
        let p = pal();
        let mut rows = Vec::new();
        let mut y = y;
        let scaled = |px: u32| ((px as f32 * k).round() as u32).max(21);
        if !self.kicker.is_empty() {
            // A size smaller before it is cut ("Ta console principale" in French Large on the Brick), and in two rows where
            // even the smallest is too wide (a narrow column on the square in Large).
            let kicks: Vec<(u32, String)> = if text.width(Face::Body, 22, &self.kicker) <= w {
                vec![text.fit_sizes(Face::Body, &[28, 25, 22], &self.kicker, w)]
            } else {
                let parts = if cap { text.wrap_at_most(Face::Body, 22, &self.kicker, w, 2) } else { text.wrap(Face::Body, 22, &self.kicker, w) };
                whole &= parts.len() <= 2;
                parts.into_iter().map(|part| (22, part)).collect()
            };
            for (j, (px, kick)) in kicks.into_iter().enumerate() {
                y += if j == 0 { 28 } else { crate::type_scale::line(px, 4) };
                rows.push(Row { of: 0, face: Face::Body, px, color: p.dust, text: kick, baseline: y });
            }
            y += 22;
        }
        if !self.title.is_empty() {
            let px = text.title_px(Face::Title, scaled(self.title_px), &self.title, w, scaled(37));
            // At most two rows: a size that needs a third is no fit; at the last one a name that runs on ends with "…".
            let all = text.wrap(Face::Title, px, &self.title, w);
            whole &= all.len() <= 2;
            let shown = if cap || all.len() > 2 { text.title_lines(Face::Title, px, &self.title, w) } else { all };
            for l in shown {
                y += px as i32;
                rows.push(Row { of: 1, face: Face::Title, px, color: p.chalk, text: l, baseline: y });
                y += px as i32 / 5;
            }
        }
        if let Some((hero, color)) = &self.hero {
            // As large as fits; a figure in words ("After 12 months away") wraps to two rows before it gets small.
            let px = text.title_px(Face::Title, scaled(self.hero_px), hero, w, scaled(50));
            let parts = if text.width(Face::Title, px, hero) <= w {
                vec![hero.clone()]
            } else {
                let all = text.wrap(Face::Title, px, hero, w);
                whole &= all.len() <= 2;
                if cap || all.len() > 2 { text.wrap_at_most(Face::Title, px, hero, w, 2) } else { all }
            };
            for l in parts {
                y += px as i32 + 6;
                rows.push(Row { of: 2, face: Face::Title, px, color: *color, text: l, baseline: y });
            }
            y += 12;
        }
        y += 8;
        let step = crate::type_scale::line(body, 12 * body as i32 / 28);
        for (j, (l, color)) in self.lines.iter().enumerate() {
            let parts = if cap { text.wrap_at_most(Face::Body, body, l, w, 2) } else { text.wrap(Face::Body, body, l, w) };
            for part in parts {
                y += step;
                rows.push(Row { of: 3 + j, face: Face::Body, px: body, color: *color, text: part, baseline: y });
            }
            y += 6;
        }
        (rows, y, whole)
    }

    /// The whole texts the words are to say, in the order `Row::of` counts them (kicker, title, figure, lines).
    #[cfg(test)]
    fn wholes(&self) -> Vec<String> {
        let mut v = vec![self.kicker.clone(), self.title.clone(), self.hero.as_ref().map(|h| h.0.clone()).unwrap_or_default()];
        v.extend(self.lines.iter().map(|l| l.0.clone()));
        v
    }

    /// For the layout tests: each text as it was to be said and the rows it was painted in, with their boxes.
    #[cfg(test)]
    fn note(&self, text: &mut Text, plan: &[Row], x: i32) {
        for (of, whole) in self.wholes().into_iter().enumerate().filter(|(_, w)| !w.is_empty()) {
            let rows: Vec<&Row> = plan.iter().filter(|r| r.of == of).collect();
            let boxes = rows.iter().map(|r| ink_box(text, r.face, r.px, x, r.baseline, &r.text)).collect();
            // As painted: `draw` translates what is still English (a figure that fit whole, such as "392 h").
            seen_said(crate::i18n::tr(&whole), rows.iter().map(|r| crate::i18n::tr(&r.text)).collect(), boxes);
        }
    }
}

/// The sizes the words try, largest first: the lines' size, and the share of theirs the title and the figure keep.
const STEPS: [(u32, f32); 7] = [(28, 1.0), (25, 1.0), (25, 0.85), (22, 0.85), (22, 0.72), (21, 0.6), (21, 0.5)];

/// `STEPS` for words under a figure far larger than they are (the overview's hours): the figure a step smaller first.
const BIG_FIGURE_STEPS: [(u32, f32); 7] = [(28, 1.0), (28, 0.85), (28, 0.72), (25, 0.72), (25, 0.6), (22, 0.6), (21, 0.5)];

/// One row of a card's words as planned: which text it belongs to (`Words::wholes`), how and where it is painted.
struct Row {
    #[cfg_attr(not(test), allow(dead_code))]
    of: usize,
    face: Face,
    px: u32,
    color: u32,
    text: String,
    baseline: i32,
}

/// The rows past `bottom` go; the last row that stays takes what they said and ends with "…" where it no longer fits
/// `w` (nothing disappears without a sign). Returns the y under the last row, when any went.
fn cut(text: &mut Text, plan: &mut Vec<Row>, bottom: i32, w: i32) -> Option<i32> {
    // The first row always stays: a card never goes without words.
    let keep = plan.iter().take_while(|r| r.baseline <= bottom).count().max(1);
    if keep == plan.len() {
        return None;
    }
    let rest: Vec<String> = plan.drain(keep..).map(|r| r.text).collect();
    let last = plan.last_mut()?;
    let all = format!("{} {}", last.text, rest.join(" "));
    last.text = text.fit(last.face, last.px, &all, w);
    Some(last.baseline + 6)
}

/// The selection's colour: the hero numbers.
fn accent() -> u32 {
    pal().select
}

/// The warm second colour: lines that count.
fn amber() -> u32 {
    pal().amber
}

/// A line centred on `cx` at the baseline `y`.
#[allow(clippy::too_many_arguments)]
fn centred(c: &mut Canvas, text: &mut Text, face: Face, px: u32, cx: i32, y: i32, color: u32, s: &str) {
    let w = text.width(face, px, s);
    text.draw(c, face, px, cx - w / 2, y, color, s);
}

// ---- the words of each card --------------------------------------------------------------------------------------

/// "2026" for a year, "October" for a month (the table translates it).
fn period_word(r: &Review) -> String {
    match r.period.span {
        Span::Year => r.period.year().to_string(),
        _ => ph::MONTHS[ph::civil(r.period.first).1 as usize - 1].to_string(),
    }
}

/// The log began inside this period: the player's first season, said with its day.
fn first_season(r: &Review) -> Option<i64> {
    r.summary.counting_since.filter(|_| r.period.span == Span::Year)
}

fn clock(m: &Moment) -> String {
    let local = m.start as i64 + m.tz as i64;
    format!("{}, {:02}:{:02}", ph::date(m.day), local.rem_euclid(ph::DAY) / 3600, local.rem_euclid(3600) / 60)
}

pub fn kicker_of(r: &Review) -> String {
    match (first_season(r), r.period.span) {
        (Some(d), _) => format!("Your first season, since {}", ph::date(d)),
        (None, Span::Year) => "This year on the shelf".to_string(),
        _ => "This month on the shelf".to_string(),
    }
}

/// The overview's words: the big figure, the line under it, and a quiet note on sessions without time (pocket-ui or the
/// Pocket stopped while the game ran: their time is unknown, never "under a minute").
pub fn overview_words(secs: u64, sessions: u32, untimed: u32, days: u32, games: u32) -> (String, String, String) {
    let (big, first) = if secs == 0 && untimed > 0 {
        (ph::count(sessions as usize, "session", "sessions"), "time not recorded".to_string())
    } else {
        (ph::duration(secs), ph::sessions_text(sessions, untimed, secs))
    };
    let detail = [first, ph::count(days as usize, "day", "days"), ph::count(games as usize, "game", "games")].join(" · ");
    let quiet = if untimed > 0 { "Without time: pocket-ui or the Pocket stopped while the game ran.".to_string() } else { String::new() };
    (big, detail, quiet)
}

/// The page's place in the top line: "Your 2026 on pocket-ui · 3 / 10".
pub fn place(r: &Review, card: usize) -> String {
    let head = match r.period.span {
        Span::Year => format!("Your {} on pocket-ui", r.period.year()),
        _ => format!("Month in review · {}", r.title),
    };
    if r.cards.len() > 1 {
        format!("{head} · {} / {}", card + 1, r.cards.len())
    } else {
        head
    }
}

// ---- painting a card ---------------------------------------------------------------------------------------------

/// Paints card `i` of `r` at `t` seconds after it came up (`ANIM` and more: at rest). `names`: a system's names.
#[allow(clippy::too_many_arguments)]
pub fn paint_card(c: &mut Canvas, text: &mut Text, r: &Review, i: usize, stage: &Stage, names: crate::history_page::Names, t: f32, header: &mut dyn FnMut(&mut Canvas, &mut Text, &str)) {
    let Some(card) = r.cards.get(i) else { return };
    let mut sc = scene(c);
    let p = pal();
    let dark = p.void & 0xff < 0x80;
    let right = c.w - MARGIN;
    let bottom = sc.floor - u(c.h, 24.0);
    let mut paint_header = |c: &mut Canvas, text: &mut Text| header(c, text, &place(r, i));
    match card {
        Card::Overview { secs, sessions, untimed, days, games, short, .. } if !r.summary.is_empty() => {
            // The lamp clicks on, the spines come up onto the board, the hours count up.
            if i == 0 {
                sc.lamp = 0.15 + 0.85 * ease(span(t, 0.15, 0.25));
            }
            room(c, &sc, Some(MARGIN + u(c.h, 20.0)));
            window(c, &sc, window_for(dark), right, sc.top + u(c.h, 130.0), sc.k);
            let pics: Vec<&Pic> = stage.games.iter().filter_map(|g| g.spine.as_deref()).collect();
            let start = MARGIN + piece(Piece::DeskLamp).w as i32 * sc.k + u(c.h, 30.0);
            let end = spines(c, &sc, &pics, start, u(c.h, 4.0), right - u(c.h, 260.0), t, 0.35);
            if !pics.is_empty() {
                stand(c, Piece::Bookend, end, sc.floor, sc.k, false);
            }
            stand(c, Piece::Cocoa, right - u(c.h, 200.0), sc.floor, sc.k, false);
            stand(c, Piece::Sprig, right - u(c.h, 120.0), sc.floor, (sc.k - 1).max(2), false);
            paint_header(c, text);
            let (hero, detail, quiet) = overview_words(*secs, *sessions, *untimed, *days, *games);
            // The hours count up as the spines come in.
            let hero = if *secs > 0 && t < 1.3 && crate::motion::allowed(crate::motion::Kind::Fade) { ph::duration((*secs as f32 * ease(span(t, 0.6, 0.7))) as u64) } else { hero };
            let w = words(kicker_of(r), "").hero(hero, p.chalk).hero_px(160).line(detail, amber()).line(quiet, p.dust);
            let w = if *short { w.line("Your shelf remembers every game from here on.", p.dust) } else { w };
            // Down to the tops of the spines (the tallest a case stands).
            let tallest = stage.games.iter().filter_map(|g| g.spine.as_ref().map(|s| s.h)).max().unwrap_or(0);
            let ww = before_window(c.h, &sc, window_for(dark), right, MARGIN, right - MARGIN - u(c.h, 200.0));
            let low = above(c.h, sc.floor - tallest - u(c.h, 12.0), MARGIN, ww, &[lamp_box(&sc, MARGIN + u(c.h, 20.0))]);
            w.paint(c, text, MARGIN, sc.top, ww, low);
        }
        Card::Overview { .. } => paint_empty(c, text, r, &sc, stage, &mut paint_header),
        Card::First { moment, new_games, new } => {
            room(c, &sc, Some(right - u(c.h, 40.0)));
            let g = stage.games.first().cloned().unwrap_or_default();
            let cx = MARGIN + u(c.h, 190.0);
            let boxed = front_out(c, &g, cx, sc.floor, t, 0.25, 0.6, true);
            let bw = boxed.map_or(0, |b| b.2);
            if let Some((bx, by, _, _)) = boxed {
                stamp(c, Sticker::First, bx + u(c.h, 10.0), by - u(c.h, 6.0), 1.0, -8.0, t, 0.85);
            }
            let tx = (cx + bw / 2 + u(c.h, 56.0)).max(c.w * 2 / 5);
            let news: Vec<&Pic> = stage.games.iter().skip(1).filter_map(|g| g.spine.as_deref()).collect();
            let end = spines(c, &sc, &news, tx, u(c.h, 4.0), right - u(c.h, 140.0), t, 0.9);
            if !news.is_empty() {
                stand(c, Piece::Bookend, end, sc.floor, sc.k, false);
            }
            paint_header(c, text);
            let new_line = match (*new_games, moment.game.new) {
                (0, _) => String::new(),
                (1, true) => "Brand new to you.".into(),
                (1, false) => "1 game was new to you.".into(),
                (n, _) => format!("{n} games were new to you."),
            };
            let _ = new;
            // Above the new games' spines, which stand in the words' column, and above the lamp.
            let lamp = lamp_box(&sc, right - u(c.h, 40.0));
            let low = above(c.h, bottom - u(c.h, 160.0), tx, right - tx, &spine_boxes(&sc, &news, tx, u(c.h, 4.0), right - u(c.h, 140.0)));
            let said = words("First off the shelf", &moment.game.name).line(clock(moment), p.chalk).line(names(&moment.game.system).0, p.dust).line(new_line, amber());
            let (ww, low) = said.roomier(text, sc.top, (left_of(c.h, tx, right - tx, lamp), low), (right - tx, above(c.h, low, tx, right - tx, &[lamp])));
            said.paint(c, text, tx, sc.top, ww, low);
        }
        Card::TopGame { game, percent, .. } => {
            room(c, &sc, Some(right - u(c.h, 40.0)));
            let g = stage.games.first().cloned().unwrap_or_default();
            // #2 and #3 stand dimmer at the far left.
            let mut x = MARGIN;
            for s in stage.games.iter().skip(1).filter_map(|g| g.spine.as_deref()) {
                art::blit(c, s, x, sc.floor - s.h, 190, (0, c.h));
                seen_thing("spine", x, sc.floor - s.h, s.w, s.h);
                x += s.w + u(c.h, 4.0);
            }
            let fw = g.front.as_ref().map_or(0, |f| f.w);
            let cx = (x + u(c.h, 30.0) + fw / 2).max(MARGIN + u(c.h, 260.0));
            let plinth = piece(Piece::Plinth);
            let pk = sc.k + 1;
            let ph_ = plinth.h as i32 * pk;
            // A warm light behind it as it settles.
            let halo = ease(span(t, 0.6, 0.6));
            if let Some(f) = &g.front {
                art::glow(c, cx, sc.floor - ph_ - f.h / 2, f.w, f.h * 3 / 4, if dark { 0xffc464 } else { 0xfff0c8 }, 0.22 * halo);
            }
            paint_sprite(c, plinth, cx - plinth.w as i32 * pk / 2, sc.floor - ph_, pk, false, 0);
            seen_thing("plinth", cx - plinth.w as i32 * pk / 2, sc.floor - ph_, plinth.w as i32 * pk, ph_);
            let boxed = front_out(c, &g, cx, sc.floor - ph_ + pk * 2, t, 0.25, 0.75, true);
            if let Some((bx, by, _, _)) = boxed {
                stamp(c, Sticker::TopGame, bx + u(c.h, 14.0), by - u(c.h, 4.0), 1.2, -14.0, t, 1.05);
            }
            let tx = cx + fw / 2 + u(c.h, 56.0);
            paint_header(c, text);
            let kick = match r.period.span {
                Span::Year => format!("Your top pick of {}", r.period.year()),
                _ => format!("Your top pick of {}", period_word(r)),
            };
            let said = words(kick, &game.name)
                .hero(ph::duration(game.secs), accent())
                .line(ph::sessions_text(game.sessions, game.untimed, game.secs), p.chalk)
                .line(format!("{percent}% of your time · {}", names(&game.system).0), p.dust);
            // The lamp at the column's end: the words narrowed beside it, or the whole width above it, whichever keeps
            // them larger (a long name needs the width).
            let lamp = lamp_box(&sc, right - u(c.h, 40.0));
            let (ww, low) = said.roomier(text, sc.top, (left_of(c.h, tx, right - tx, lamp), bottom), (right - tx, above(c.h, bottom, tx, right - tx, &[lamp])));
            said.paint(c, text, tx, sc.top, ww, low);
        }
        Card::Stack { games, line } => {
            room(c, &sc, line.is_empty().then_some(right - u(c.h, 40.0)));
            paint_header(c, text);
            let y = words("Your top stack", format!("The {} games you played most", games.len())).big(50).paint(c, text, MARGIN, sc.top, right - MARGIN, sc.floor);
            // The boxes lie on each other, the most played on top; each one's place and hours beside it.
            // Each game keeps its rank: one no longer on the card lies there as a plain box with its name.
            let lying: Vec<Pic> = games
                .iter()
                .enumerate()
                .map(|(j, g)| match stage.games.get(j).and_then(|s| s.spine.as_deref()) {
                    Some(sp) => lie(sp),
                    None => {
                        let (lw, lh) = (u(c.h, 380.0), u(c.h, 50.0));
                        let mut pic = Pic::new(lw, lh, 0xff00_0000 | mix(p.spine, p.dust, 60));
                        let name = text.fit(Face::Body, 21, &g.name, lw - 20);
                        let mut cv = Canvas::new(&mut pic.px, lw as u32, lh as u32);
                        text.draw(&mut cv, Face::Body, 21, 10, lh / 2 + 8, p.chalk, &name);
                        pic.changed();
                        pic
                    }
                })
                .collect();
            let room_h = sc.floor - y - u(c.h, 10.0);
            let total: i32 = lying.iter().map(|l| l.h).sum();
            // As large as the room takes, up to twice a spine's size, never wider than half the screen.
            let widest = lying.iter().map(|l| l.w).max().unwrap_or(1).max(1);
            let squeeze = if total > 0 { (room_h as f32 / total as f32).min(2.0).min(c.w as f32 * 0.5 / widest as f32) } else { 1.0 };
            let x0 = MARGIN + u(c.h, 60.0);
            let mut yb = sc.floor;
            // From the bottom (#n) up to the top (#1), each one dropping onto the one below.
            for (step, j) in (0..lying.len()).rev().enumerate() {
                let l = &lying[j];
                let (lw, lh) = ((l.w as f32 * squeeze) as i32, (l.h as f32 * squeeze) as i32);
                let a = ease(span(t, step as f32 * 0.15, 0.25));
                let drop = ((1.0 - a) * u(c.h, 90.0) as f32) as i32;
                let x = x0 + (step as i32 % 2) * u(c.h, 6.0);
                let top = yb - lh;
                if a > 0.0 {
                    art::blit_scaled(c, l, x, top - drop, lw, lh, 256, (0, sc.floor + 1));
                    seen_thing("box", x, top, lw, lh);
                    if a >= 1.0 {
                        let col = if j == 0 { accent() } else { amber() };
                        let mid = top + lh / 2 + 12;
                        text.draw_right(c, Face::Title, 37, x0 - u(c.h, 18.0), mid, col, &format!("{}", j + 1));
                        text.draw(c, Face::Title, 37, x + lw + u(c.h, 22.0), mid, col, &ph::duration(games[j].secs));
                    }
                }
                yb = top;
            }
            if !line.is_empty() {
                let gx = c.w * 3 / 5;
                stamp(c, Sticker::Genres, gx + u(c.h, 40.0), sc.floor - u(c.h, 190.0), 1.0, -6.0, t, 0.9);
                words("What you leaned into", "").line(crate::curator::features::capitalise(line), p.chalk).paint(c, text, gx, sc.floor - u(c.h, 140.0), right - gx, sc.floor);
            }
        }
        Card::TopSystem { system, secs, untimed, games, percent, only, systems, .. } => {
            room(c, &sc, None);
            let x0 = MARGIN;
            let mut right_of = x0;
            if let Some((dark_tv, lit_tv, glass)) = &stage.tv {
                let y = sc.floor - dark_tv.h + sc.k;
                art::blit(c, dark_tv, x0, y, 256, (0, c.h));
                seen_thing("tv", x0, y, dark_tv.w, dark_tv.h);
                // The TV warms up: a line in the middle of the glass, opening into the picture.
                let k = span(t, 0.25, 0.9);
                let (gx, gy, gw, gh) = (x0 + glass.0, y + glass.1, glass.2, glass.3);
                if k > 0.0 {
                    if k < 0.25 {
                        let lw = (gw as f32 * (0.2 + 0.8 * ease(k / 0.25))) as i32;
                        c.rect(gx + (gw - lw) / 2, gy + gh / 2 - 2, lw, 4, 0xdcebff);
                    } else {
                        let open = ease((k - 0.25) / 0.75);
                        let half = ((gh as f32 / 2.0) * open).max(2.0) as i32;
                        art::blit(c, lit_tv, x0, y, 256, (gy + gh / 2 - half, gy + gh / 2 + half));
                    }
                }
                right_of = x0 + dark_tv.w;
            }
            if let Some(con) = stage.console {
                // The console in front of the TV, on the board; it settles as the TV comes on.
                let ck = (u(c.h, 230.0) as f32 / con.w as f32).min(sc.k as f32);
                let (cw, ch) = ((con.w as f32 * ck) as i32, (con.h as f32 * ck) as i32);
                let drop = ((1.0 - ease(span(t, 0.2, 0.45))) * u(c.h, 50.0) as f32) as i32;
                let pic = sprite_pic(con, 1);
                art::blit_scaled(c, &pic, right_of - cw / 2, sc.floor - ch + sc.k * 2 - drop, cw, ch, 256, (0, c.h));
                seen_thing("console", right_of - cw / 2, sc.floor - ch + sc.k * 2, cw, ch);
                right_of += cw / 2;
            }
            paint_header(c, text);
            let tx = (right_of + u(c.h, 40.0)).max(c.w / 2);
            let share = if *only { "All of your time, on this one.".to_string() } else { format!("{percent}% of your time") };
            // Under the words, the bar and a row per console: the words keep room for them at their smallest, and the rows
            // take the largest size the room left after the words allows (the third row was left out on the Smart Pro).
            let rows = if systems.len() > 1 { systems.len() as i32 } else { 0 };
            let ch = c.h;
            let legend = |px: u32| if rows == 0 { 0 } else { u(ch, 16.0) + u(ch, 22.0) + 8 + rows * crate::type_scale::line(px, 10 * px as i32 / 28) };
            let y = words("Your main console", names(system).0)
                .hero(ph::time_text(*secs, *untimed, false), accent())
                .line(format!("{} · {share}", ph::count(*games as usize, "game", "games")), p.chalk)
                .paint(c, text, tx, sc.top, right - tx, bottom.min(sc.floor - 8 - legend(22) - 6));
            let lpx = [28u32, 25, 22].into_iter().find(|&px| y + legend(px) <= sc.floor - 8).unwrap_or(22);
            // The three consoles played most, as a bar that fills.
            if systems.len() > 1 {
                let total: u64 = systems.iter().map(|s| s.secs).sum::<u64>().max(1);
                let (bx0, bw) = (tx, right - tx);
                let by = y + u(c.h, 16.0);
                let fill = ease(span(t, 0.75, 0.45));
                let cols = [accent(), amber(), p.dust];
                let mut x = bx0;
                for (j, s) in systems.iter().enumerate() {
                    let w = (bw as f32 * s.secs as f32 / total as f32 * fill) as i32;
                    if w > 2 {
                        c.rect(x, by, w - 2, u(c.h, 22.0), cols[j % 3]);
                    }
                    x += w;
                }
                let mut ly = by + u(c.h, 22.0) + 8;
                for (j, s) in systems.iter().enumerate() {
                    let step = crate::type_scale::line(lpx, 10 * lpx as i32 / 28);
                    if ly + step > sc.floor - 8 {
                        // No room for the rest under the bar: they are left out (the bar shows them), noted for the tests.
                        #[cfg(test)]
                        for left in &systems[j..] {
                            seen_said(names(&left.system).1, Vec::new(), Vec::new());
                        }
                        break;
                    }
                    ly += step;
                    c.rect(bx0, ly - 19, 14, 14, cols[j % 3]);
                    // The name gets what the time beside it leaves, with a gap (a fixed 160 px less ran "GameCube" into
                    // "6 giờ 36 phút", and cut "Master System" beside a short time).
                    let time = ph::duration(s.secs);
                    let time_w = text.width(Face::Body, lpx, &time);
                    let full = names(&s.system).1;
                    let sizes: Vec<u32> = [28u32, 25, 22].into_iter().filter(|&px| px <= lpx).collect();
                    let (npx, name) = text.fit_sizes(Face::Body, &sizes, &full, bw - 26 - u(c.h, 24.0) - time_w);
                    say(c, text, Face::Body, npx, bx0 + 26, ly, p.chalk, &full, &name);
                    let tw = text.width(Face::Body, lpx, &time);
                    say(c, text, Face::Body, lpx, right - tw, ly, p.dust, &time, &time);
                }
            }
        }
        Card::Rhythm { rhythm, streak } => {
            room(c, &sc, Some(MARGIN + u(c.h, 20.0)));
            let win = match rhythm.kind {
                PlayTime::NightOwl => Piece::WindowNight,
                PlayTime::EarlyBird => Piece::WindowMorning,
                _ => window_for(dark),
            };
            let wk = sc.k + 1;
            let ws = piece(win);
            let wx = MARGIN + u(c.h, 60.0);
            let wy = sc.top + u(c.h, 20.0);
            let fade = 1.0 - ease(span(t, 0.0, 0.4));
            paint_sprite(c, ws, wx, wy, wk, false, (fade * 160.0) as u8);
            seen_thing("window", wx, wy, ws.w as i32 * wk, ws.h as i32 * wk);
            let sticker = match rhythm.kind {
                PlayTime::NightOwl => Some(Sticker::NightOwl),
                PlayTime::EarlyBird => Some(Sticker::EarlyBird),
                PlayTime::Weekends => Some(Sticker::Weekend),
                PlayTime::Evenings => None,
            };
            if let Some(st) = sticker {
                stamp(c, st, wx + ws.w as i32 * wk, wy + ws.h as i32 * wk - u(c.h, 20.0), 1.0, 8.0, t, 0.5);
            }
            let lamp_w = piece(Piece::DeskLamp).w as i32 * sc.k;
            let pet_w = stage.companion.map_or(0, |pet| {
                stand_sprite(c, pet.resting(), MARGIN + lamp_w / 2 + u(c.h, 20.0), sc.floor + sc.k, sc.k, false)
            });
            stand(c, Piece::Blanket, MARGIN + lamp_w / 2 + pet_w + u(c.h, 50.0), sc.floor + sc.k, sc.k, false);
            paint_header(c, text);
            let tx = c.w / 2 + u(c.h, 20.0);
            let (title, line1, line2) = match rhythm.kind {
                PlayTime::NightOwl => ("Night owl", format!("{}% of your sessions began after 21:00", rhythm.night), format!("Most often around {:02}:00", rhythm.peak)),
                PlayTime::EarlyBird => ("Early bird", format!("{}% of your sessions began before 10:00", rhythm.early), format!("Most often around {:02}:00", rhythm.peak)),
                PlayTime::Weekends => ("Weekend player", format!("{}% of your time was on weekends", rhythm.weekend), format!("Most often around {:02}:00", rhythm.peak)),
                PlayTime::Evenings => ("Your favourite hour", format!("Most often around {:02}:00", rhythm.peak), String::new()),
            };
            let y = words("How you play", title).line(line1, p.chalk).line(line2, p.dust).paint(c, text, tx, sc.top, right - tx, bottom);
            // Up to two tiles: the streak, the games that went on after sleep.
            let mut tiles: Vec<(Sticker, String)> = Vec::new();
            if let Some(st) = streak {
                tiles.push((Sticker::Streak, format!("{} days in a row", st.days)));
            }
            if rhythm.woke >= 3 {
                tiles.push((Sticker::Sleep, format!("Back in after sleep {} times", rhythm.woke)));
            }
            let th = u(c.h, 96.0).max(crate::type_scale::line(28, 12) * 2 + 20);
            let mut ty = y + u(c.h, 20.0);
            for (j, (st, line)) in tiles.iter().enumerate() {
                if ty + th > sc.floor - u(c.h, 10.0) {
                    break;
                }
                let a = ease(span(t, 0.8 + 0.12 * j as f32, 0.35));
                if a <= 0.0 {
                    continue;
                }
                let x = tx + ((1.0 - a) * u(c.h, 80.0) as f32) as i32;
                let w = right - x;
                c.rect(x, ty, w, th, p.spine);
                c.frame(x, ty, w, th, sc.k.max(2), mix(p.spine, p.dust, 90));
                if let Some(sp) = ui_art::get(Art::Sticker(*st)) {
                    let k = (th - 24) as f32 / sp.h.max(1) as f32;
                    art::blit_pose(c, &sprite_pic(sp, 1), (x + 14) as f32 + sp.w as f32 * k / 2.0, (ty + th / 2) as f32, k, 0.0, 255, None, (0, c.h));
                }
                let lx = x + th + 6;
                let lines = text.wrap(Face::Body, 28, line, right - lx - 12);
                let step = crate::type_scale::line(28, 8);
                let mut ly = ty + (th - step * lines.len().min(2) as i32) / 2;
                for l in lines.iter().take(2) {
                    ly += step;
                    text.draw(c, Face::Body, 28, lx, ly - 6, p.chalk, l);
                }
                ty += th + u(c.h, 14.0);
            }
        }
        Card::Sittings { longest, back } => {
            room(c, &sc, None);
            paint_header(c, text);
            let both = longest.is_some() && back.is_some();
            let half = (c.w - 2 * MARGIN) / if both { 2 } else { 1 };
            // The columns: (the game as shown, kicker, name, figure, line, sticker).
            let mut games = stage.games.iter();
            let mut cols: Vec<(Shown, &str, String, String, String, Sticker)> = Vec::new();
            if let Some(m) = longest {
                let g = games.next().cloned().unwrap_or_default();
                cols.push((g, "Longest session", m.game.name.clone(), ph::duration(m.secs), format!("{} · {}", ph::date(m.day), names(&m.game.system).0), Sticker::Marathon));
            }
            if let Some(b) = back {
                let g = games.next().cloned().unwrap_or_default();
                cols.push((g, "Welcome back", b.game.name.clone(), ph::gap(b.gap_days), format!("away, back on {} · {}", ph::date(b.day), names(&b.game.system).0), Sticker::CameBack));
            }
            let w = half - u(c.h, 24.0);
            let ty = sc.top - u(c.h, 30.0);
            let cub = piece(Piece::Cubby);
            let said: Vec<Words> = cols.iter().map(|(_, kick, name, hero, sub, _)| words(*kick, name.as_str()).big(44).hero(hero.clone(), accent()).hero_px(67).line(sub.clone(), p.dust)).collect();
            // Each frame stands under its words: no taller than the room they leave at a size a step or two smaller (on
            // the 720 line screens its top ran through the figure and the date went missing), the sticker on its corner
            // reaching over its top. Both frames take the smaller of the two sizes, so the pair stands even.
            let ck = cols
                .iter()
                .zip(&said)
                .map(|(col, said)| {
                    let over = ui_art::get(Art::Sticker(col.5)).map_or(0, |sp| ((sp.h as f32 * 0.9) as i32 / 2 - u(c.h, 30.0)).max(0));
                    let room_h = sc.floor + sc.k - (ty + said.height(text, w, 2) + u(c.h, 16.0) + over);
                    ((half - u(c.h, 30.0)) as f32 / cub.w as f32).min(sc.k as f32 * 1.6).min(room_h as f32 / cub.h as f32).max(1.0)
                })
                .fold(f32::MAX, f32::min);
            let (cw, ch) = ((cub.w as f32 * ck) as i32, (cub.h as f32 * ck) as i32);
            let cy = sc.floor - ch + sc.k;
            let c_h = c.h;
            // The words' bottom in column `col`: above its frame and the sticker on the frame's corner.
            let bound = |col: usize, sticker: Sticker| {
                let cx = MARGIN + half * col as i32 + half / 2;
                let tag = sticker_box(sticker, cx + cw / 2 - u(c_h, 34.0), cy + u(c_h, 30.0), 0.9);
                above(c_h, cy, cx - w / 2, w, &[(cx - cw / 2, cy, cw, ch), tag])
            };
            // Both columns' words at one size: the step the column that needs the smaller one fits at.
            let step = cols.iter().zip(&said).enumerate().map(|(j, (col, said))| said.step_for(text, ty, w, bound(j, col.5)).unwrap_or(said.steps.len() - 1)).max().unwrap_or(0);
            for (col, ((g, _, _, _, _, sticker), said)) in cols.into_iter().zip(&said).enumerate() {
                let cx = MARGIN + half * col as i32 + half / 2;
                let x = cx - w / 2;
                art::blit_scaled(c, &sprite_pic(cub, 1), cx - cw / 2, cy, cw, ch, 256, (0, c.h));
                seen_thing("frame", cx - cw / 2, cy, cw, ch);
                // The box stands inside, on the cubby's floor (104 of its 136 rows), the frame around it.
                let inner_floor = cy + ch * 104 / 136;
                let a = ease(span(t, 0.1 + 0.45 * col as f32, 0.4));
                if let Some(f) = &g.front {
                    let maxh = ch * 70 / 136;
                    let (fw, fh) = if f.h > maxh { (f.w * maxh / f.h, maxh) } else { (f.w, f.h) };
                    let fx = cx - fw / 2 + ((1.0 - a) * u(c.h, 50.0) as f32 * if col == 0 { -1.0 } else { 1.0 }) as i32;
                    if a > 0.0 {
                        art::soft_shadow(c, fx + 2, inner_floor - 4, fw - 4, 6, 6, 0.5 * a, (0, c.h));
                        art::blit_scaled(c, f, fx, inner_floor - fh, fw, fh, (256.0 * a.max(0.4)) as u32, (0, c.h));
                    }
                }
                stamp(c, sticker, cx + cw / 2 - u(c.h, 34.0), cy + u(c.h, 30.0), 0.9, 6.0, t, 0.5 + 0.45 * col as f32);
                said.paint_from(c, text, x, ty, w, bound(col, sticker), step);
            }
        }
        Card::Photos { photos, total } => {
            room(c, &sc, Some(MARGIN + u(c.h, 20.0)));
            let board = piece(Piece::Corkboard);
            let bw = (c.w - 2 * MARGIN).min(u(c.h, 760.0));
            let bk = bw as f32 / board.w as f32;
            let bh = (board.h as f32 * bk) as i32;
            let (bx, by) = ((c.w - bw) / 2, sc.top);
            art::blit_scaled(c, &sprite_pic(board, 1), bx, by, bw, bh, 256, (0, c.h));
            seen_thing("board", bx, by, bw, bh);
            let pol = piece(Piece::Polaroid);
            for (j, ph_) in photos.iter().enumerate().take(3) {
                let a = span(t, 0.15 + 0.3 * j as f32, 0.25);
                if a <= 0.0 {
                    continue;
                }
                let pw = (bw as f32 * if j == 1 { 0.27 } else { 0.25 }) as i32;
                let pk = pw as f32 / pol.w as f32;
                let phh = (pol.h as f32 * pk) as i32;
                let mut frame = sprite_pic(pol, 1).scaled(pw, phh);
                let (ix, iy) = ((5.0 * pk) as i32, (5.0 * pk) as i32);
                let (iw, ih) = (pw - 2 * ix, (70.0 * pk) as i32);
                if let Some(Some(img)) = stage.photos.get(j) {
                    let fit = art::cover_fill(img, iw, ih);
                    for yy in 0..ih.min(fit.h as i32) {
                        for xx in 0..iw.min(fit.w as i32) {
                            frame.px[((iy + yy) * pw + ix + xx) as usize] = 0xff00_0000 | fit.px[(yy * fit.w as i32 + xx) as usize];
                        }
                    }
                }
                let deg = [-6.0f32, 2.0, 7.0][j];
                let grow = 1.0 + 0.25 * (1.0 - ease(a));
                let pcx = bx + (bw as f32 * [0.2, 0.5, 0.8][j]) as i32;
                let pcy = by + bh / 2 + [8, -10, 12][j] * c.h / 960;
                art::blit_pose(c, &frame, pcx as f32, pcy as f32, grow, deg.to_radians(), 255, None, (0, c.h));
                let tape = piece(Piece::Tape);
                paint_sprite(c, tape, pcx - tape.w as i32 * sc.k / 2, pcy - phh / 2 - tape.h as i32 * sc.k / 2, sc.k, false, 0);
                // The moment's note under the photo, on the paper.
                let note = crate::album::Photo { file: Default::default(), at: ph_.at, note: ph_.note.clone(), size: (0, 0) }.note_line();
                if a >= 1.0 && !note.is_empty() {
                    let short = text.fit(Face::Body, 21, &note, pw - 12);
                    let nw = text.width(Face::Body, 21, &short);
                    text.draw(c, Face::Body, 21, pcx - nw / 2, pcy + phh / 2 - (8.0 * pk) as i32, 0x3c2a1e, &short);
                }
            }
            stand(c, Piece::Camera, right - u(c.h, 160.0), sc.floor + sc.k, sc.k, false);
            paint_header(c, text);
            let big = if *total == 1 { "1 big moment saved".to_string() } else { format!("{total} big moments saved") };
            let y0 = by + bh + u(c.h, 18.0);
            // Beside the lamp, not over it (the words began at the margin, where the lamp stands).
            let lamp = lamp_box(&sc, MARGIN + u(c.h, 20.0));
            let wx = MARGIN.max(lamp.0 + lamp.2 + u(c.h, 16.0));
            let ww = right - wx - u(c.h, 200.0);
            words("Pinned from your album", big).big(50).paint(c, text, wx, y0, ww, above(c.h, sc.floor, wx, ww, &[lamp]));
        }
        Card::Trophies { games, achievements } => {
            room(c, &sc, None);
            art::glow(c, c.w / 2, sc.floor - u(c.h, 150.0), u(c.h, 460.0), u(c.h, 260.0), if dark { 0xffbe50 } else { 0xfff0c8 }, 0.10 * ease(span(t, 0.0, 0.3)));
            let mut x = MARGIN;
            for (j, g) in stage.games.iter().enumerate() {
                let Some(f) = &g.front else { continue };
                if x + f.w > right - u(c.h, 160.0) {
                    break;
                }
                let a = ease(span(t, 0.3 + 0.18 * j as f32, 0.3));
                if a > 0.0 {
                    let lift = ((1.0 - a) * u(c.h, 30.0) as f32) as i32;
                    art::soft_shadow(c, x + 4, sc.floor - 6, f.w - 8, 8, u(c.h, 14.0), 0.5 * a, (0, c.h));
                    art::blit(c, f, x, sc.floor - f.h + lift, (120.0 + 136.0 * a) as u32, (0, c.h));
                    seen_thing("front", x, sc.floor - f.h, f.w, f.h);
                }
                x += f.w + u(c.h, 18.0);
            }
            let tk = sc.k + 1;
            let plinth = piece(Piece::Plinth);
            let tx = (x + u(c.h, 20.0)).min(right - plinth.w as i32 * sc.k);
            let pw = stand(c, Piece::Plinth, tx, sc.floor + sc.k, sc.k, false);
            if t >= 0.95 {
                let tro = piece(Piece::Trophy);
                stand(c, Piece::Trophy, tx + pw / 2 - tro.w as i32 * tk / 2, sc.floor + sc.k - plinth.h as i32 * sc.k + sc.k, tk, false);
            }
            paint_header(c, text);
            let title = match games.len() {
                0 => String::new(),
                1 => format!("You finished {}", games[0].0.name),
                n => format!("You finished {n} games"),
            };
            let mut w = words("Trophy shelf", title).big(60);
            if let Some((n, with)) = achievements {
                w = w.line(format!("{n} achievements in {with} of your games"), amber());
            } else if games.len() > 1 {
                w = w.line(games.iter().take(3).map(|(g, _)| g.name.as_str()).collect::<Vec<_>>().join(" · "), p.dust);
            }
            let w = if games.is_empty() { w.big(60).hero(format!("{} achievements", achievements.map_or(0, |a| a.0)), accent()) } else { w };
            let y = w.paint(c, text, MARGIN, sc.top, right - MARGIN, sc.floor - u(c.h, 260.0));
            if achievements.is_some() {
                stamp(c, Sticker::Rosette, right - u(c.h, 60.0), y - u(c.h, 30.0), 0.9, 0.0, t, 0.2);
            }
        }
        Card::Finale { short } => {
            room(c, &sc, Some(MARGIN + u(c.h, 20.0)));
            let lamp_w = piece(Piece::DeskLamp).w as i32 * sc.k;
            let mut x = MARGIN + lamp_w / 2 + u(c.h, 30.0);
            // What stands on the board under the words: they keep above it.
            let mut under = vec![lamp_box(&sc, MARGIN + u(c.h, 20.0))];
            if let Some(g) = stage.games.first() {
                if let Some(f) = &g.front {
                    art::soft_shadow(c, x + 4, sc.floor - 6, f.w - 8, 8, u(c.h, 14.0), 0.5, (0, c.h));
                    art::blit(c, f, x, sc.floor - f.h, 256, (0, c.h));
                    seen_thing("front", x, sc.floor - f.h, f.w, f.h);
                    stamp(c, Sticker::TopGame, x + u(c.h, 12.0), sc.floor - f.h - u(c.h, 4.0), 1.0, -14.0, t, 0.6);
                    under.push((x, sc.floor - f.h, f.w, f.h));
                    under.push(sticker_box(Sticker::TopGame, x + u(c.h, 12.0), sc.floor - f.h - u(c.h, 4.0), 1.0));
                    x += f.w + u(c.h, 24.0);
                }
            }
            // The console stands before the cocoa; the spines and their bookend stop short of it.
            let con_place = stage.console.map(|con| {
                let ck = (u(c.h, 170.0) as f32 / con.w as f32).min(sc.k as f32);
                let (cw, ch) = ((con.w as f32 * ck) as i32, (con.h as f32 * ck) as i32);
                (con, right - u(c.h, 120.0) - cw, cw, ch)
            });
            let limit = con_place.map_or(right - u(c.h, 220.0), |(_, cx, ..)| cx - u(c.h, 16.0)) - piece(Piece::Bookend).w as i32 * sc.k;
            let pics: Vec<&Pic> = stage.games.iter().skip(1).filter_map(|g| g.spine.as_deref()).collect();
            let end = spines(c, &sc, &pics, x, u(c.h, 4.0), limit, t, 0.2);
            under.extend(spine_boxes(&sc, &pics, x, u(c.h, 4.0), limit));
            if !pics.is_empty() {
                stand(c, Piece::Bookend, end, sc.floor, sc.k, false);
            }
            if let Some((_, cx, cw, ch)) = con_place {
                under.push((cx, sc.floor - ch + sc.k * 2, cw, ch));
            }
            if let Some((con, cx, cw, ch)) = con_place {
                art::blit_scaled(c, &sprite_pic(con, 1), cx, sc.floor - ch + sc.k * 2, cw, ch, 256, (0, c.h));
                seen_thing("console", cx, sc.floor - ch + sc.k * 2, cw, ch);
            }
            stand(c, Piece::Cocoa, right - u(c.h, 90.0), sc.floor, sc.k, false);
            paint_header(c, text);
            let s = &r.summary;
            let head = if *short {
                "Just getting started".to_string()
            } else if first_season(r).is_some() {
                "Your first season on the shelf".to_string()
            } else {
                format!("That was your {}", period_word(r))
            };
            let mut y = sc.top + 28;
            let hx = MARGIN;
            let h1 = text.fit(Face::Body, 28, &head, right - MARGIN);
            say(c, text, Face::Body, 28, hx, y, p.dust, &head, &h1);
            y += 22;
            // Three numbers in a row, each with its word under it.
            let nums = [(ph::duration(s.secs), "played"), (s.games.len().to_string(), if s.games.len() == 1 { "game" } else { "games" }), (s.days_played.to_string(), if s.days_played == 1 { "day" } else { "days" })];
            let room_w = right - MARGIN - u(c.h, 330.0);
            let gap = u(c.h, 48.0);
            // The figures as large as their row's width and the board's height leave; on a 720 line screen the words
            // under them come closer too, so the last line stays clear of the box and the spines.
            let low = above(c.h, sc.floor, MARGIN, right - MARGIN, &under);
            let spacing = |tight: bool| if tight { (crate::type_scale::line(28, 10), crate::type_scale::line(28, 8)) } else { (crate::type_scale::line(28, 22), crate::type_scale::line(28, 18)) };
            let mut pick = (42u32, true);
            'pick: for tight in [false, true] {
                let (a, b) = spacing(tight);
                for px in (42..=96).rev().step_by(6) {
                    let wide = nums.iter().map(|(n, _)| text.width(Face::Title, px, n)).sum::<i32>() + 2 * gap;
                    if wide <= room_w && y + px as i32 + 6 + a + b <= low {
                        pick = (px, tight);
                        break 'pick;
                    }
                }
            }
            let (px, tight) = pick;
            let (to_words, to_line) = spacing(tight);
            let mut nx = hx;
            y += px as i32 + 6;
            for (j, (n, label)) in nums.iter().enumerate() {
                let nw = text.width(Face::Title, px, n);
                say(c, text, Face::Title, px, nx, y, if j == 0 { accent() } else { p.chalk }, n, n);
                let lw = text.width(Face::Body, 28, label);
                // Under the figure with room for marks over the letters (Vietnamese "đã chơi").
                let shown = crate::i18n::tr(label);
                say(c, text, Face::Body, 28, nx + (nw - lw).max(0) / 2, y + to_words, p.dust, label, &shown);
                nx += nw.max(lw) + gap;
            }
            // The stickers earned this year, stuck on the wall to the right.
            let earned = earned(r);
            for (j, st) in earned.iter().take(3).enumerate() {
                stamp(c, *st, right - u(c.h, 60.0) - (2 - j as i32) * u(c.h, 100.0), sc.top + u(c.h, 90.0), 1.0, [-8.0, 5.0, -3.0][j], t, 0.9 + 0.12 * j as f32);
            }
            let sub = if *short {
                format!("{} games are waiting on your shelf.", stage.shelf_count)
            } else if let Some(d) = first_season(r) {
                format!("Since {}. Plenty of shelf space ahead.", ph::date(d))
            } else {
                format!("See you on the shelf in {}.", r.period.year() + 1)
            };
            let shown = text.fit(Face::Body, 28, &sub, right - MARGIN);
            say(c, text, Face::Body, 28, MARGIN, y + to_words + to_line, p.dust, &sub, &shown);
        }
    }
}

/// The stickers a period earned, most telling first: how the player plays, a streak, games finished, a game come back
/// to, 100 hours (the finale and the posters show up to three).
fn earned(r: &Review) -> Vec<Sticker> {
    let mut earned: Vec<Sticker> = Vec::new();
    for card in &r.cards {
        match card {
            Card::Rhythm { rhythm, .. } if rhythm.kind == PlayTime::NightOwl => earned.push(Sticker::NightOwl),
            Card::Rhythm { rhythm, .. } if rhythm.kind == PlayTime::EarlyBird => earned.push(Sticker::EarlyBird),
            Card::Rhythm { rhythm, .. } if rhythm.kind == PlayTime::Weekends => earned.push(Sticker::Weekend),
            _ => {}
        }
        match card {
            Card::Rhythm { streak: Some(_), .. } => earned.push(Sticker::Streak),
            Card::Trophies { games, .. } if !games.is_empty() => earned.push(Sticker::Completed),
            Card::Sittings { back: Some(_), .. } => earned.push(Sticker::CameBack),
            _ => {}
        }
    }
    if r.summary.secs >= 100 * 3600 {
        earned.push(Sticker::HundredHours);
    }
    earned
}

/// A spine laid down on its side, the title read along it (the most played on top of the stack).
fn lie(p: &Pic) -> Pic {
    let (w, h) = (p.h, p.w);
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            // Turned a quarter to the right: the title, read top to bottom on the spine, runs left to right.
            px[(y * w + x) as usize] = p.px[(x * p.w + (p.w - 1 - y)) as usize];
        }
    }
    Pic::of(w, h, px)
}

/// The words of a period with nothing played (title, line): a period from before the log says so; else the shelf is
/// ready, with how many games wait on it.
pub fn empty_words(r: &Review, shelf: usize) -> (String, String) {
    let s = &r.summary;
    match s.first_day {
        Some(d) if s.before_log() => ("Not recorded".to_string(), format!("History counts from {}.", ph::date_year(d))),
        _ if shelf == 1 => ("The shelf is warm and ready".to_string(), "1 game is waiting for its first turn.".to_string()),
        _ if shelf > 0 => ("The shelf is warm and ready".to_string(), format!("{shelf} games are waiting for their first turn.")),
        _ => ("The shelf is warm and ready".to_string(), "Games you play show up here.".to_string()),
    }
}

/// The card of a period with nothing played: never empty. A warm shelf with the player's own games standing on it,
/// waiting, or the period that was not recorded yet.
fn paint_empty(c: &mut Canvas, text: &mut Text, r: &Review, sc: &Scene, stage: &Stage, header: &mut dyn FnMut(&mut Canvas, &mut Text)) {
    let p = pal();
    let right = c.w - MARGIN;
    room(c, sc, Some(MARGIN + u(c.h, 20.0)));
    window(c, sc, window_for(p.void & 0xff < 0x80), right, sc.top + u(c.h, 170.0), sc.k);
    let lamp_w = piece(Piece::DeskLamp).w as i32 * sc.k;
    let pics: Vec<&Pic> = stage.shelf.iter().map(|p| p.as_ref()).collect();
    let end = spines(c, sc, &pics, MARGIN + lamp_w / 2 + u(c.h, 40.0), u(c.h, 4.0), c.w / 2, 9.0, 0.0);
    if !pics.is_empty() {
        stand(c, Piece::Bookend, end, sc.floor, sc.k, false);
    }
    let k = crate::ui_art::empty_scale(c.h);
    let (aw, ah) = ui_art::size(Art::NothingPlayed, k);
    ui_art::paint(c, Art::NothingPlayed, (c.w / 2 + u(c.h, 80.0)).min(right - aw), sc.floor - ah + sc.k, k);
    seen_thing("picture", (c.w / 2 + u(c.h, 80.0)).min(right - aw), sc.floor - ah + sc.k, aw, ah);
    header(c, text);
    let (title, line) = empty_words(r, stage.shelf_count);
    // Clear of the window (a German line ran under its frame), the lamp, the spines and the picture.
    let ww = before_window(c.h, sc, window_for(p.void & 0xff < 0x80), right, MARGIN, right - MARGIN);
    let mut under = spine_boxes(sc, &pics, MARGIN + lamp_w / 2 + u(c.h, 40.0), u(c.h, 4.0), c.w / 2);
    under.push(lamp_box(sc, MARGIN + u(c.h, 20.0)));
    under.push(((c.w / 2 + u(c.h, 80.0)).min(right - aw), sc.floor - ah + sc.k, aw, ah));
    let low = above(c.h, sc.floor - u(c.h, 220.0), MARGIN, ww, &under);
    words(kicker_of(r), title).big(60).line(line, amber()).paint(c, text, MARGIN, sc.top, ww, low);
}

// ---- the posters -------------------------------------------------------------------------------------------------

/// The posters' "Main console: …" line in the first of `sizes` it fits `room` at, with the console's short name when the
/// full one doesn't fit any: (the line, its size, the line as painted).
fn console_line(text: &mut Text, full: &str, short: &str, sizes: &[u32], room: i32) -> (String, u32, String) {
    let line = format!("Main console: {full}");
    let (px, shown) = text.fit_sizes(Face::Body, sizes, &line, room);
    if !shown.ends_with('…') || short.is_empty() {
        return (line, px, shown);
    }
    let line = format!("Main console: {short}");
    let (px, shown) = text.fit_sizes(Face::Body, sizes, &line, room);
    (line, px, shown)
}

/// The two pictures the finale saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poster {
    /// 1080 x 1920: a phone's screen, stories.
    Story,
    /// 1080 x 1080: Reddit, Discord, a feed.
    Square,
}

impl Poster {
    pub const ALL: [Poster; 2] = [Poster::Story, Poster::Square];

    pub fn size(self) -> (i32, i32) {
        match self {
            Poster::Story => (1080, 1920),
            Poster::Square => (1080, 1080),
        }
    }

    /// The file name's last word ("pocket-ui year 2026 story.png").
    pub fn word(self) -> &'static str {
        match self {
            Poster::Story => "story",
            Poster::Square => "square",
        }
    }
}

/// The crown on the most played game's case on a poster: its largest size, its tilt, and how far it stands into the
/// case's rim (on it, not over the band under it).
const CROWN_SCALE: f32 = 1.8;
const CROWN_TILT: f32 = -14.0;
const CROWN_SINK: f32 = 3.0;

/// How far the tilted crown reaches from its middle at scale 1 (left, right, top, bottom), from its drawn pixels as
/// `blit_pose` turns them: the tilted picture's box has empty corners, and standing that box on the case left the crown
/// floating over it.
fn crown_extent(w: u32, h: u32, px: &[u32]) -> (f32, f32, f32, f32) {
    let (sin, cos) = CROWN_TILT.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut e = (0f32, 0f32, 0f32, 0f32);
    for y in 0..h {
        for x in 0..w {
            if px[(y * w + x) as usize] >> 24 == 0 {
                continue;
            }
            for (ox, oy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let (sx, sy) = (x as f32 + ox - cx, y as f32 + oy - cy);
                let (dx, dy) = (sx * cos - sy * sin, sx * sin + sy * cos);
                e = (e.0.min(dx), e.1.max(dx), e.2.min(dy), e.3.max(dy));
            }
        }
    }
    e
}

/// Where the poster's crown goes (its middle, as `blit_pose` takes it) and at what scale: standing on the top edge of
/// the case (`case`: left, right, top) at its left corner. Lower, it covered the console's mark in the case's top
/// band. Where that puts it beside the line of games and days (`sub`: where it ends, its baseline), it moves right
/// along the edge, clear of the words; where the words reach over the whole case (the square poster's smaller case), it
/// is made smaller to stand between them and the case. `extent`: `crown_extent`.
fn crown_spot(case: (i32, i32, i32), extent: (f32, f32, f32, f32), sub: (i32, i32)) -> (f32, f32, f32) {
    let (left, right, top) = case;
    let (l, r, t, b) = extent;
    // The words' descenders reach about a third of their size under the baseline.
    let words_end = (sub.1 + 14) as f32;
    let corner = left as f32 + 20.0;
    let standing = |scale: f32| top as f32 + CROWN_SINK - b * scale;
    let s = CROWN_SCALE;
    let y = standing(s);
    if y + t * s >= words_end || corner + l * s >= (sub.0 + 16) as f32 {
        return (corner, y, s);
    }
    let x = (sub.0 + 16) as f32 - l * s;
    if x <= right as f32 - r * s / 2.0 {
        return (x, y, s);
    }
    let scale = ((top as f32 + CROWN_SINK - words_end) / (b - t)).clamp(0.6, CROWN_SCALE);
    (corner, standing(scale), scale)
}

/// What a poster shows besides the counts: the most played games (the first as its case's front, the rest as spines),
/// the console's drawing, and pocket-ui's colours as the dark page.
pub struct PosterStage {
    pub top: Option<Pic>,
    pub spines: Vec<Pic>,
    pub console: Option<&'static Sprite>,
}

/// A poster of `r`, painted with `text` in the dark palette `p` (always dark: it is shared on phones' feeds).
pub fn poster(text: &mut Text, r: &Review, stage: &PosterStage, kind: Poster, names: crate::history_page::Names) -> crate::share_shelf::Shot {
    let (w, h) = kind.size();
    let mut px = vec![0u32; (w * h) as usize];
    {
        let mut c = Canvas::new(&mut px, w as u32, h as u32);
        paint_poster(&mut c, text, r, stage, kind, names);
    }
    crate::share_shelf::Shot { w, h, px }
}

fn paint_poster(c: &mut Canvas, text: &mut Text, r: &Review, stage: &PosterStage, kind: Poster, names: crate::history_page::Names) {
    let p: Palette = pal();
    c.clear(p.void);
    let k = 4;
    let s = &r.summary;
    let (w, h) = (c.w, c.h);
    let m = 72;
    // A warm light from the top right, then the board(s).
    art::glow(c, w * 3 / 4, h / 4, w * 3 / 4, h / 3, 0xf2b04a, 0.10);
    let kicker = match first_season(r) {
        Some(_) => "My first season on pocket-ui".to_string(),
        None => format!("My {} on pocket-ui", period_word(r)),
    };
    let top_game = r.poster_games().into_iter().next();
    let console = s.systems.first().map(|x| names(&x.system).0).unwrap_or_default();
    // The console's short name ("NES") when its full one doesn't fit the line even a few sizes smaller.
    let short_console = s.systems.first().map(|x| names(&x.system).1).unwrap_or_default();
    let hero_px = if kind == Poster::Story { 220 } else { 160 };
    let mut y = m + 40;
    let kicker = text.fit(Face::Body, 36, &kicker, w - 2 * m);
    text.draw(c, Face::Body, 36, m, y, p.dust, &kicker);
    y += 24 + hero_px as i32;
    let hours = ph::duration(s.secs);
    let hero_px = text.title_px(Face::Title, hero_px, &hours, w - 2 * m - 260, 96);
    text.draw(c, Face::Title, hero_px, m, y, p.chalk, &hours);
    // The year's badge beside the hours.
    let year = period_word(r);
    let yw = text.width(Face::Title, 56, &year) + 36;
    let yx = w - m - yw;
    let yy = y - hero_px as i32 / 2 - 40;
    c.rect(yx, yy, yw, 80, accent());
    text.draw(c, Face::Title, 56, yx + 18, yy + 60, 0x22160f, &year);
    y += 64;
    let sub = [ph::count(s.games.len(), "game", "games"), ph::count(s.days_played as usize, "day", "days")].join(" · ");
    let sub_line = (m + text.draw(c, Face::Title, 44, m, y, p.amber, &sub), y);
    // Up to three stickers the year earned, stuck on the wall at the right under the year.
    for (j, st) in earned(r).iter().take(3).enumerate() {
        if let Some(sp) = ui_art::get(Art::Sticker(*st)) {
            let (cx, cy) = (w - m - 50 - (2 - j as i32) * 110, yy + 170);
            art::blit_pose(c, &sprite_pic(sp, 1), cx as f32, cy as f32, 1.1, [-8f32, 5.0, -3.0][j].to_radians(), 255, None, (0, h));
        }
    }
    let board_h = 6 * k;
    let shelf1 = if kind == Poster::Story { 1020 } else { 860 };
    // The most played game, its case on a plinth in a warm light; its name and hours.
    let plinth = piece(Piece::Plinth);
    let pk = k + 1;
    let ph_ = plinth.h as i32 * pk;
    // The square's case is smaller (its words stand beside it, the hours above); its text column starts right of it.
    let square_top = stage.top.as_ref().filter(|_| kind == Poster::Square).map(|t| t.scaled_smooth(t.w * 300 / t.h.max(1), 300));
    let top_pic = square_top.as_ref().or(stage.top.as_ref());
    let top_w = top_pic.map_or(220, |t| t.w);
    if let Some(top) = top_pic {
        let (fw, fh) = (top.w, top.h);
        let cx = if kind == Poster::Story { w / 2 } else { m + 30 + fw / 2 };
        art::glow(c, cx, shelf1 - ph_ - fh / 2, fw, fh * 3 / 4, 0xffc464, 0.22);
        paint_sprite(c, plinth, cx - plinth.w as i32 * pk / 2, shelf1 - ph_, pk, false, 0);
        art::soft_shadow(c, cx - fw / 2 + 4, shelf1 - ph_ - 4, fw - 8, 8, 18, 0.55, (0, h));
        art::blit(c, top, cx - fw / 2, shelf1 - ph_ + pk * 2 - fh, 256, (0, h));
        if let Some(sp) = ui_art::get(Art::Sticker(Sticker::TopGame)) {
            let top = shelf1 - ph_ + pk * 2 - fh;
            let (x, y, scale) = crown_spot((cx - fw / 2, cx + fw / 2, top), crown_extent(sp.w as u32, sp.h as u32, &sp.px), sub_line);
            art::blit_pose(c, &sprite_pic(sp, 1), x, y, scale, CROWN_TILT.to_radians(), 255, None, (0, h));
        }
    }
    if kind == Poster::Square {
        // The words over the spines, each in its own band: the spines take what is left above the board.
        let tx = m + 30 + top_w + 50;
        let mut ty = 460;
        text.draw(c, Face::Body, 32, tx, ty, p.dust, "Most played");
        if let Some(g) = &top_game {
            let px = text.title_px(Face::Title, 64, &g.name, w - tx - m, 40);
            for l in text.wrap(Face::Title, px, &g.name, w - tx - m).iter().take(2) {
                ty += px as i32 + 8;
                text.draw(c, Face::Title, px, tx, ty, p.chalk, l);
            }
            ty += 76;
            text.draw(c, Face::Title, 66, tx, ty, accent(), &ph::duration(g.secs));
        }
        let room = shelf1 - (ty + 30);
        if room >= 90 {
            let mut sx = tx;
            for sp in &stage.spines {
                let sh = sp.h.min(room);
                let sw = sp.w * sh / sp.h.max(1);
                if sx + sw > w - m - 200 {
                    break;
                }
                art::blit_scaled(c, sp, sx, shelf1 - sh, sw, sh, 256, (0, h));
                sx += sw + 6;
            }
        }
    }
    if kind == Poster::Story {
        let lamp = piece(Piece::DeskLamp);
        paint_sprite(c, lamp, m, shelf1 - lamp.h as i32 * k + k, k, true, 0);
    }
    let board = art::top_board(w + 32, board_h);
    art::blit(c, &board, -16, shelf1, 256, (0, h));
    art::soft_shadow(c, -16, shelf1 + board_h, w + 32, 10, 14, 0.5, (0, h));
    if let Some(con) = stage.console {
        let ck = 220.0 / con.w as f32;
        let (cw, ch) = ((con.w as f32 * ck) as i32, (con.h as f32 * ck) as i32);
        let (cx, floor) = if kind == Poster::Story { (w - m - cw, 1560) } else { (w - m - cw, shelf1) };
        art::blit_scaled(c, &sprite_pic(con, 1), cx, floor - ch + 8, cw, ch, 256, (0, h));
    }
    let cocoa = piece(Piece::Cocoa);
    if kind == Poster::Story {
        paint_sprite(c, cocoa, w - m - cocoa.w as i32 * k, shelf1 - cocoa.h as i32 * k + k, k, false, 0);
        let mut ty = shelf1 + 120;
        centred(c, text, Face::Body, 40, w / 2, ty, p.dust, "Most played");
        if let Some(g) = &top_game {
            let px = text.title_px(Face::Title, 88, &g.name, w - 2 * m, 50);
            let name = text.fit(Face::Title, px, &g.name, w - 2 * m);
            ty += px as i32 + 20;
            centred(c, text, Face::Title, px, w / 2, ty, p.chalk, &name);
            let line = format!("{} · {}", ph::duration(g.secs), names(&g.system).0);
            ty += 76;
            centred(c, text, Face::Title, 48, w / 2, ty, accent(), &line);
        }
        // The next games on a second board, under the words (scaled into the room left, left out under 90 px).
        let shelf2 = 1560;
        let room = shelf2 - (ty + 40);
        let mut sx = m + 40;
        for sp in stage.spines.iter().filter(|_| room >= 90) {
            let sh = sp.h.min(room);
            let sw = sp.w * sh / sp.h.max(1);
            if sx + sw > w - m - 280 {
                break;
            }
            art::blit_scaled(c, sp, sx, shelf2 - sh, sw, sh, 256, (0, h));
            sx += sw + 6;
        }
        art::blit(c, &board, -16, shelf2, 256, (0, h));
        art::soft_shadow(c, -16, shelf2 + board_h, w + 32, 10, 14, 0.5, (0, h));
        let (line, px, shown) = console_line(text, &console, &short_console, &[40, 36, 32], w - 2 * m);
        let lw = text.width(Face::Body, px, &shown);
        say(c, text, Face::Body, px, w / 2 - lw / 2, shelf2 + 110, p.chalk, &line, &shown);
        crate::share_shelf::mark_at(c, text, w / 2, shelf2 + 190);
    } else {
        // As far as the mark beside it leaves, a size smaller before it is cut ("Console principale : Super Nintendo").
        let room = w - m - 120 - crate::share_shelf::mark_width(text) / 2 - 24 - m;
        let (line, px, shown) = console_line(text, &console, &short_console, &[36, 32, 28], room);
        say(c, text, Face::Body, px, m, shelf1 + 96, p.chalk, &line, &shown);
        crate::share_shelf::mark_at(c, text, w - m - 120, shelf1 + 64);
    }
    // A thin brass line round the picture.
    c.frame(18, 18, w - 36, h - 36, 2, 0xc99a4e);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play_history::{day_of, review, Plain, Period, DAY};
    use crate::play_log::{build, Game, Log, Session};
    use crate::type_scale::TextSize;

    /// The screens of the handhelds, in design pixels: the H700's 640x480 (painted at 1280x960), the Brick, the Smart
    /// Pro, the CubeXX square (1440x1440), the Mini V2, the Pocket 5.
    const SCREENS: [(u32, u32); 6] = [(1280, 960), (1024, 768), (1280, 720), (1440, 1440), (1240, 1080), (1920, 1080)];

    fn rich(today: i64) -> Review {
        let log = crate::play_history::demo(&crate::play_history::demo_games(), today, 3600);
        let mut r = review(&log, Period::of(Span::Year, today), today, &Plain);
        r.add_photos(vec![ph::PhotoNote { file: "a.jpg".into(), at: (today * DAY) as i64, note: vec!["Badge 5".into(), "14 h 02 min".into()], game: "x".into(), system: "gba".into() }]);
        r.add_achievements(186, 7);
        r
    }

    fn short(today: i64) -> Review {
        let games = vec![Game { path: "/storage/roms/megadrive/Sonic 2.md".into(), name: "Sonic the Hedgehog 2".into(), system: "megadrive".into() }];
        let s = |d: i64, secs: u64| Session { game: 0, start: ((today - d) * DAY + 20 * 3600) as u64, tz: 0, secs, ended: true, emulator: String::new(), ..Default::default() };
        let log = build(games, vec![s(2, 1800), s(1, 1320)], Vec::new(), Vec::new());
        review(&log, Period::of(Span::Year, today), today, &Plain)
    }

    fn names(id: &str) -> (String, String) {
        (format!("{id} console"), id.to_uppercase())
    }

    /// Paints card `i` and returns the canvas's pixels.
    fn paint(r: &Review, i: usize, (w, h): (u32, u32), t: f32, stage: &Stage) -> Vec<u32> {
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h);
        let mut text = Text::new();
        let mut header = |c: &mut Canvas, text: &mut Text, place: &str| {
            text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, place);
        };
        paint_card(&mut c, &mut text, r, i, stage, &names, t, &mut header);
        px
    }

    /// Every card of a full year, a new player's three and the empty one, on every screen, in Normal and Large text, at
    /// rest and in the middle of its animation: the board everything stands on ends over the hint bar, and the words are
    /// there (some light pixels in the upper half). Words running into the bar: tests/text_size.rs.
    #[test]
    fn every_card_paints_something_on_every_screen_and_keeps_off_the_hint_bar() {
        let today = day_of(2026, 12, 20);
        let empty = review(&Log::default(), Period::of(Span::Year, today), today, &Plain);
        let stage = Stage { shelf_count: 34, ..Default::default() };
        for (w, h) in SCREENS {
            let mut px = vec![0u32; (w * h) as usize];
            let sc = scene(&Canvas::new(&mut px, w, h));
            assert!(sc.floor + sc.board_h < crate::kit::hint_bar_top(h as i32), "{w}x{h}: the board reaches the hint bar");
        }
        for size in [TextSize::Normal, TextSize::Large] {
            crate::type_scale::set(size);
            for r in [rich(today), short(today), empty.clone()] {
                for i in 0..r.cards.len() {
                    for (w, h) in SCREENS {
                        for t in [0.0, 0.6, 9.0] {
                            let px = paint(&r, i, (w, h), t, &stage);
                            let upper = &px[..(h as usize / 2) * w as usize];
                            let light = upper.iter().filter(|&&p| crate::cabinet::luma(p & 0xffffff) > 150).count();
                            assert!(light > 200, "{:?} card {i} at {w}x{h} {size:?} t={t}: no words ({light} light pixels)", r.cards[i]);
                        }
                    }
                }
            }
        }
        crate::type_scale::set(TextSize::Normal);
    }

    /// The handhelds the cards are painted for: the canvas and the density their type is painted at (as
    /// `type_scale::set_screen` sets it for the device; Android's player keeps the design's sizes).
    fn handhelds() -> Vec<(&'static str, (u32, u32), Option<f32>)> {
        use crate::type_scale::density_for;
        vec![
            ("RG35XX Plus", (1280, 960), density_for(Some(3.5), (640, 480), (1280, 960), (640, 480))),
            ("RG CubeXX", (1440, 1440), density_for(Some(3.95), (720, 720), (1440, 1440), (1440, 1440))),
            ("TrimUI Brick", (1024, 768), density_for(Some(3.2), (1024, 768), (1024, 768), (1024, 768))),
            ("TrimUI Smart Pro", (1280, 720), density_for(Some(4.96), (1280, 720), (1280, 720), (1280, 720))),
            ("Retroid Mini V2", (1240, 1080), density_for(Some(3.92), (1240, 1080), (1240, 1080), (1240, 1080))),
            ("Retroid Pocket 5", (1920, 1080), density_for(Some(5.5), (1920, 1080), (1920, 1080), (1920, 1080))),
            ("Android", (1240, 1080), None),
        ]
    }

    /// The stage the App hands a card (`app_year::year_stage`): real spines at the shelf's size for this screen, fronts as
    /// large as the card's slots let them be, the console's TV and drawing, the shelf of a player who hasn't played.
    fn stage_for(r: &Review, i: usize, (w, h): (u32, u32), text: &mut Text) -> Stage {
        let card = &r.cards[i];
        let k = crate::media::shelf_scale_for(h as i32) / crate::media::shelf_scale();
        let spine = |text: &mut Text, system: &str, name: &str| {
            let m = crate::media::Medium::of(system);
            Rc::new(crate::media::spine_with(text, m, k, crate::media::case_look(system, 0x80_4020, m, None), name, 37.0))
        };
        let mut stage = Stage { shelf_count: 40, ..Default::default() };
        for slot in slots(r, card, w as i32, h as i32) {
            let size = crate::media::Medium::of(&slot.game.system).size();
            let front = slot.front.map(|(mh, mw)| {
                let fh = fit_h(size, mh, mw);
                Rc::new(Pic::new((fh * size.front / size.front_h.max(1)).max(8), fh, 0xff80_6040))
            });
            stage.games.push(Shown { front, spine: Some(spine(text, &slot.game.system, &slot.game.name)), size: Some(size) });
        }
        match card {
            Card::TopSystem { system, .. } => {
                stage.console = crate::system_art::get(system);
                let f = pixel(h as i32) + if h >= 700 { 2 } else { 1 };
                let body = crate::cabinet_tv::body_for(crate::cabinet_tv::TvModel::of(system), f as f32);
                let pic = Rc::new(body.pic.clone());
                stage.tv = Some((pic.clone(), pic, body.glass));
            }
            Card::Overview { .. } if r.summary.is_empty() => {
                stage.shelf = crate::play_history::demo_games().iter().take(5).map(|g| spine(text, &g.system, &g.name)).collect();
            }
            Card::Finale { .. } => stage.console = r.summary.systems.first().and_then(|s| crate::system_art::get(&s.system)),
            _ => {}
        }
        stage
    }

    /// What card `i` painted where, at rest, in the letters of `style` (Retro's Departure Mono is much wider than Barlow).
    fn seen(r: &Review, i: usize, (w, h): (u32, u32), stage: &Stage, style: crate::font_style::FontStyle) -> Seen {
        SEEN.with(|s| *s.borrow_mut() = Some(Seen::default()));
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h);
        let mut text = Text::new().pinned_to(style);
        let mut header = |c: &mut Canvas, text: &mut Text, place: &str| {
            text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, place);
        };
        paint_card(&mut c, &mut text, r, i, stage, &names, 9.0, &mut header);
        SEEN.with(|s| s.borrow_mut().take()).unwrap_or_default()
    }

    /// A year begun on 1 January with six games, all new to the player: the first card has the new games' spines
    /// standing under its words.
    fn fresh(today: i64) -> Review {
        let titles = ["Super Castlevania IV", "Super Metroid", "Donkey Kong Country 2 - Diddy's Kong Quest", "Chrono Trigger", "F-Zero", "EarthBound"];
        let games: Vec<Game> = titles.iter().map(|t| Game { path: format!("/storage/roms/snes/{t}.sfc"), name: (*t).into(), system: "snes".into() }).collect();
        let first = day_of(2026, 1, 1);
        let sessions = (0..36i64)
            .map(|k| Session { game: (k % 6) as usize, start: ((first + k * 9) * DAY + 19 * 3600) as u64, tz: 0, secs: 1800 + (k as u64 % 5) * 900, ended: true, emulator: String::new(), ..Default::default() })
            .collect();
        review(&build(games, sessions, Vec::new(), Vec::new()), Period::of(Span::Year, today), today, &Plain)
    }

    /// Every card of a full year, a new player's three and the empty one, in every language, in Normal and Large text, on
    /// each handheld at its own type size, with the stage the App gives them: every text says all its words (none cut
    /// with "…", no line left out), and no row of words runs into a spine, a box, a frame, the lamp, the window or a
    /// sticker, or past the screen's edge. The new games' spines ran into "2 games were new to you" on the Brick and the
    /// Smart Pro, German and French lost the second line of a sentence, and the Smart Pro's frames hid a date.
    #[test]
    fn every_card_says_all_its_words_and_nothing_runs_into_them() {
        let today = day_of(2026, 12, 20);
        let empty = review(&Log::default(), Period::of(Span::Year, today), today, &Plain);
        let reviews = [("year", rich(today)), ("fresh", fresh(today)), ("short", short(today)), ("empty", empty)];
        // (what went wrong on which card, where and how): reported grouped, one example each.
        let mut faults: Vec<(String, String)> = Vec::new();
        let mut text = Text::new();
        for (device, (w, h), density) in handhelds() {
            for (kind, r) in &reviews {
                for i in 0..r.cards.len() {
                    let stage = stage_for(r, i, (w, h), &mut text);
                    crate::type_scale::set_density(density);
                    for lang in crate::i18n::Lang::ALL {
                        let _l = crate::i18n::for_this_thread(lang);
                        for (size, style) in [TextSize::Normal, TextSize::Large].into_iter().flat_map(|z| [crate::font_style::FontStyle::Barlow, crate::font_style::FontStyle::Retro].map(|s| (z, s))) {
                            crate::type_scale::set(size);
                            let at = format!("{device} {kind} card {i} {lang:?} {size:?} {style:?}");
                            let seen = seen(r, i, (w, h), &stage, style);
                            // Frames side by side stand even: one size, one bottom line.
                            let frames: Vec<(i32, i32, i32)> = seen.things.iter().filter(|(what, _)| *what == "frame").map(|(_, f)| (f.2, f.3, f.1 + f.3)).collect();
                            if frames.windows(2).any(|p| p[0] != p[1]) {
                                faults.push((format!("{kind} card {i}: frames uneven"), format!("{at}: {frames:?}")));
                            }
                            for said in &seen.said {
                                let plain = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
                                if said.rows.iter().any(|row| row.ends_with('…')) || plain(&said.rows.concat()) != plain(&said.whole) {
                                    faults.push((format!("{kind} card {i}: words lost"), format!("{at}: {:?} painted as {:?}", said.whole, said.rows)));
                                }
                                for (row, b) in said.rows.iter().zip(&said.boxes) {
                                    if b.0 + b.2 > w as i32 {
                                        faults.push((format!("{kind} card {i}: past the edge"), format!("{at}: {row:?} ends at {} of {w}", b.0 + b.2)));
                                    }
                                    for (what, t) in &seen.things {
                                        let (ox, oy) = ((b.0 + b.2).min(t.0 + t.2) - b.0.max(t.0), (b.1 + b.3).min(t.1 + t.3) - b.1.max(t.1));
                                        if ox > 2 && oy > 2 {
                                            faults.push((format!("{kind} card {i}: runs into the {what}"), format!("{at}: {row:?} {b:?} runs into the {what} {t:?}")));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        crate::type_scale::set(TextSize::Normal);
        crate::type_scale::set_density(None);
        let mut groups: std::collections::BTreeMap<&str, (usize, &str)> = std::collections::BTreeMap::new();
        for (key, example) in &faults {
            groups.entry(key.as_str()).or_insert((0, example.as_str())).0 += 1;
        }
        let report: Vec<String> = groups.iter().map(|(key, (n, example))| format!("{key} ({n} times), e.g. {example}")).collect();
        assert!(faults.is_empty(), "{} faults in {} groups:\n{}", faults.len(), groups.len(), report.join("\n"));
    }

    /// A new player is never left with a lone number; nothing played is a warm card, never "0 h".
    #[test]
    fn a_new_player_gets_three_cards_and_nobody_an_empty_one() {
        let today = day_of(2026, 12, 20);
        let r = short(today);
        assert_eq!(r.cards.len(), 3, "{:?}", r.cards);
        assert!(matches!(r.cards[1], Card::First { .. }) && matches!(r.cards[2], Card::Finale { short: true }));
        let empty = review(&Log::default(), Period::of(Span::Year, today), today, &Plain);
        assert_eq!(empty.cards.len(), 1);
        let (title, line) = empty_words(&empty, 34);
        assert_eq!((title.as_str(), line.as_str()), ("The shelf is warm and ready", "34 games are waiting for their first turn."));
        assert_eq!(empty_words(&empty, 0).1, "Games you play show up here.");
        assert_eq!(empty_words(&empty, 1).1, "1 game is waiting for its first turn.");
    }

    /// The posters: a phone's 1080x1920 and a feed's 1080x1080, full pictures (many colours, words in them), encoded.
    #[test]
    fn the_posters_have_their_sizes_and_are_full_pictures() {
        let today = day_of(2026, 12, 20);
        let stage = PosterStage { top: Some(Pic::new(300, 420, 0xff3a7a3a)), spines: vec![Pic::new(56, 250, 0xff7a3a3a); 3], console: None };
        let mut text = Text::new();
        for r in [rich(today), short(today)] {
            for kind in Poster::ALL {
                let shot = poster(&mut text, &r, &stage, kind, &names);
                assert_eq!((shot.w, shot.h), kind.size());
                let colours: std::collections::HashSet<u32> = shot.px.iter().copied().collect();
                assert!(colours.len() > 200, "{kind:?}: {} colours", colours.len());
                let light = shot.px.iter().filter(|&&p| crate::cabinet::luma(p & 0xffffff) > 180).count();
                assert!(light > 4000, "{kind:?}: the words ({light} light pixels)");
                assert!(shot.png().is_some_and(|p| p.len() > 10_000));
            }
        }
    }

    /// The posters' "Main console" line says the whole name in every language (French's "Console principale : Super
    /// Nintendo" was cut at half the square poster's width).
    #[test]
    fn the_posters_name_the_main_console_in_full() {
        let today = day_of(2026, 12, 20);
        let stage = PosterStage { top: Some(Pic::new(300, 420, 0xff3a7a3a)), spines: vec![Pic::new(56, 250, 0xff7a3a3a); 3], console: None };
        let mut text = Text::new();
        let r = rich(today);
        // A poster takes the type of the handheld it is made on: the RG35XX Plus's is among the largest.
        let dense = crate::type_scale::density_for(Some(3.5), (640, 480), (1280, 960), (640, 480));
        for (full, short) in [("Super Nintendo", "SNES"), ("Nintendo Entertainment System", "NES")] {
            let names = |_: &str| (full.to_string(), short.to_string());
            for density in [None, dense] {
                crate::type_scale::set_density(density);
                for lang in crate::i18n::Lang::ALL {
                    let _l = crate::i18n::for_this_thread(lang);
                    for kind in Poster::ALL {
                        SEEN.with(|s| *s.borrow_mut() = Some(Seen::default()));
                        let _ = poster(&mut text, &r, &stage, kind, &names);
                        let seen = SEEN.with(|s| s.borrow_mut().take()).unwrap_or_default();
                        let at = format!("{full} {density:?} {lang:?} {kind:?}");
                        let line = seen.said.iter().find(|s| s.whole.contains(full) || s.whole.ends_with(short)).unwrap_or_else(|| panic!("{at}: no console line"));
                        assert!(line.rows.iter().all(|r| !r.ends_with('…')) && line.rows.concat() == line.whole, "{at}: {:?} painted as {:?}", line.whole, line.rows);
                        assert!(line.boxes.iter().all(|b| b.0 + b.2 <= kind.size().0), "{at}: past the edge {:?}", line.boxes);
                    }
                }
            }
        }
        crate::type_scale::set_density(None);
    }

    /// The crown on the most played game's case leaves the case's top band whole: the console's mark and name there
    /// (the crown stood on the Amiga's mark), on both posters. And it stays clear of the line of games and days above,
    /// short or long, over a wide case or a narrow one.
    #[test]
    fn the_posters_crown_leaves_the_case_top_band_and_the_words_free() {
        let today = day_of(2026, 12, 20);
        // A case whose top band (under its rim) has a colour nothing else on the poster has. Compared without alpha: the
        // poster's pixels have none.
        const BAND: u32 = 0x12ab34;
        let (fw, fh, rim, band) = (300, 420, 4, 64);
        let mut top = Pic::new(fw, fh, 0xff3a7a3a);
        for y in rim..band {
            for x in 0..fw {
                top.px[(y * fw + x) as usize] = 0xff00_0000 | BAND;
            }
        }
        // The square poster shows the case smaller, as `paint_poster` makes it.
        let square = top.scaled_smooth(fw * 300 / fh, 300);
        let band_px = |px: &[u32]| px.iter().filter(|&&p| p & 0xffffff == BAND).count();
        let stage = PosterStage { top: Some(top.clone()), spines: vec![Pic::new(56, 250, 0xff7a3a3a); 3], console: None };
        let mut text = Text::new();
        for r in [rich(today), short(today)] {
            for kind in Poster::ALL {
                let shot = poster(&mut text, &r, &stage, kind, &names);
                let whole = band_px(if kind == Poster::Square { &square.px } else { &top.px });
                assert!(whole > 1000, "{kind:?}: the case has its band");
                assert_eq!(band_px(&shot.px), whole, "{kind:?}: something covers the case's top band");
            }
        }
        // The words: from the poster's margin to where they end, from their capitals to their descenders.
        let sp = ui_art::get(Art::Sticker(Sticker::TopGame)).expect("the crown");
        let (l, r, t, b) = crown_extent(sp.w as u32, sp.h as u32, &sp.px);
        assert!(b - t > 40.0 && r - l > 60.0, "the crown's drawn size: {:?}", (l, r, t, b));
        for (left, width, top, baseline) in [(398, 288, 517, 420), (420, 230, 517, 420), (102, 214, 475, 360), (102, 170, 475, 360)] {
            for sub_end in [180, 300, 398, 480, 560, 700] {
                let (x, y, scale) = crown_spot((left, left + width, top), (l, r, t, b), (sub_end, baseline));
                let at = format!("case {left}+{width} at {top}, words to {sub_end} on {baseline}");
                let bottom = y + b * scale;
                assert!(bottom <= top as f32 + CROWN_SINK + 0.5, "{at}: the crown stands on the case's rim, above its band");
                assert!(bottom >= top as f32, "{at}: and on it, not floating ({bottom:.0} over {top})");
                assert!(x >= left as f32 && x <= (left + width) as f32, "{at}: on the case's top edge");
                let over_words = x + l * scale < (sub_end + 8) as f32 && y + t * scale < (baseline + 12) as f32;
                assert!(!over_words, "{at}: the crown ({:.0}..{:.0}, {:.0}..{bottom:.0}) on the words", x + l * scale, x + r * scale, y + t * scale);
                assert!(scale >= 0.9, "{at}: a crown still ({scale})");
            }
        }
    }

    /// A Super Nintendo box is wider than high: its front is made low enough to fit its room's width.
    #[test]
    fn a_wide_case_is_made_to_fit_its_room() {
        let wide = Size { spine: 20, front: 116, h: 84, front_h: 84 };
        let tall = Size { spine: 14, front: 74, h: 120, front_h: 120 };
        assert_eq!(fit_h(wide, 400, 300), (300.0 * 84.0 / 116.0f32).round() as i32);
        assert_eq!(fit_h(tall, 400, 300), 400);
    }

    /// Each card names the games it shows, in the order the App hands their cases in.
    #[test]
    fn each_card_names_its_games() {
        let today = day_of(2026, 12, 20);
        let r = rich(today);
        for card in &r.cards {
            let s = slots(&r, card, 1024, 768);
            match card {
                Card::TopGame { game, next, .. } => {
                    assert_eq!(s[0].game.path, game.path);
                    assert!(s[0].front.is_some() && s.len() == 1 + next.len());
                }
                Card::Stack { games, .. } => assert!(s.len() == games.len() && s.iter().all(|x| x.front.is_none() && x.spine)),
                Card::Overview { .. } => assert!(!s.is_empty() && s.len() <= 8),
                Card::Finale { .. } => assert!(s[0].front.is_some()),
                Card::Rhythm { .. } | Card::Photos { .. } | Card::TopSystem { .. } => assert!(s.is_empty()),
                _ => {}
            }
        }
    }
}
