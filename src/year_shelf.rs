//! "Your year on pocket-ui": the Year (and Month) in review as the Keepsake Shelf (docs/HISTORY.md, "Your year"). Each
//! card is a scene on one wooden board: the player's real boxes and spines (made by the App the way the Shelf look makes
//! them and handed in as a [`Stage`]), a few pixel props from the room (lamp, window, cocoa, a sleeping cat), and short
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
    Cat,
    Polaroid,
    WindowNight,
    WindowSnowNight,
    WindowSnowDay,
    WindowMorning,
}

const PIECES: [(Piece, &[u8]); 17] = [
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
    (Piece::Cat, include_bytes!("../assets/media/props/cat_sleep_tabby_0.png")),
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
    let s = piece(p);
    let (w, h) = (s.w as i32 * k, s.h as i32 * k);
    if pal().void & 0xff < 0x80 {
        art::soft_shadow(c, x + k, floor - k, w - 2 * k, 2 * k, 3 * k, 0.35, (0, c.h));
    }
    paint_sprite(c, s, x, floor - h, k, flip, 0);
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
}

fn ease(t: f32) -> f32 {
    crate::motion::ease_out(t)
}

/// 0-1 through `t0`..`t0 + d`.
fn span(t: f32, t0: f32, d: f32) -> f32 {
    ((t - t0) / d).clamp(0.0, 1.0)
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
        }
        x += p.w + gap;
    }
    x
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
}

fn words(kicker: impl Into<String>, title: impl Into<String>) -> Words {
    Words { kicker: kicker.into(), title: title.into(), title_px: 67, hero_px: 96, hero: None, lines: Vec::new() }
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
        self
    }

    fn paint(&self, c: &mut Canvas, text: &mut Text, x: i32, y: i32, w: i32, bottom: i32) -> i32 {
        let p = pal();
        let mut y = y;
        let body = crate::type_scale::line(28, 12);
        if !self.kicker.is_empty() {
            let k = text.fit(Face::Body, 28, &self.kicker, w);
            y += 28;
            text.draw(c, Face::Body, 28, x, y, p.dust, &k);
            y += 22;
        }
        if !self.title.is_empty() {
            let px = text.title_px(Face::Title, self.title_px, &self.title, w, 37);
            let lines = text.wrap(Face::Title, px, &self.title, w);
            for l in lines.iter().take(2) {
                let l = text.fit(Face::Title, px, l, w);
                y += px as i32;
                text.draw(c, Face::Title, px, x, y, p.chalk, &l);
                y += px as i32 / 5;
            }
        }
        if let Some((hero, color)) = &self.hero {
            // As large as fits; a figure in words ("After 12 months away") wraps to two lines before it gets small.
            let px = text.title_px(Face::Title, self.hero_px, hero, w, 50);
            let lines = if text.width(Face::Title, px, hero) <= w { vec![hero.clone()] } else { text.wrap(Face::Title, px, hero, w) };
            for l in lines.iter().take(2) {
                let l = text.fit(Face::Title, px, l, w);
                y += px as i32 + 6;
                text.draw(c, Face::Title, px, x, y, *color, &l);
            }
            y += 12;
        }
        y += 8;
        for (l, color) in &self.lines {
            for part in text.wrap(Face::Body, 28, l, w).into_iter().take(2) {
                if y + body > bottom {
                    return y;
                }
                y += body;
                text.draw(c, Face::Body, 28, x, y, *color, &part);
            }
            y += 6;
        }
        y
    }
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
            w.paint(c, text, MARGIN, sc.top, right - MARGIN - u(c.h, 200.0), sc.floor - tallest - u(c.h, 12.0));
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
            words("First off the shelf", &moment.game.name).line(clock(moment), p.chalk).line(names(&moment.game.system).0, p.dust).line(new_line, amber()).paint(c, text, tx, sc.top, right - tx, bottom - u(c.h, 160.0));
        }
        Card::TopGame { game, percent, .. } => {
            room(c, &sc, Some(right - u(c.h, 40.0)));
            let g = stage.games.first().cloned().unwrap_or_default();
            // #2 and #3 stand dimmer at the far left.
            let mut x = MARGIN;
            for s in stage.games.iter().skip(1).filter_map(|g| g.spine.as_deref()) {
                art::blit(c, s, x, sc.floor - s.h, 190, (0, c.h));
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
            words(kick, &game.name)
                .hero(ph::duration(game.secs), accent())
                .line(ph::sessions_text(game.sessions, game.untimed, game.secs), p.chalk)
                .line(format!("{percent}% of your time · {}", names(&game.system).0), p.dust)
                .paint(c, text, tx, sc.top, right - tx, bottom);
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
                right_of += cw / 2;
            }
            paint_header(c, text);
            let tx = (right_of + u(c.h, 40.0)).max(c.w / 2);
            let share = if *only { "All of your time, on this one.".to_string() } else { format!("{percent}% of your time") };
            let y = words("Your main console", names(system).0)
                .hero(ph::time_text(*secs, *untimed, false), accent())
                .line(format!("{} · {share}", ph::count(*games as usize, "game", "games")), p.chalk)
                .paint(c, text, tx, sc.top, right - tx, bottom);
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
                    let step = crate::type_scale::line(28, 10);
                    if ly + step > sc.floor - 8 {
                        break;
                    }
                    ly += step;
                    c.rect(bx0, ly - 19, 14, 14, cols[j % 3]);
                    // The name gets 160 px less than the column, as always, and no more than the time beside it leaves (the
                    // fixed 160 ran "GameCube" into "6 giờ 36 phút", and into "6 h 36 min" in Large on the 720x720 square).
                    let time = ph::duration(s.secs);
                    let time_w = text.width(Face::Body, 28, &time);
                    let name = text.fit(Face::Body, 28, &names(&s.system).1, (bw - 160).min(bw - 50 - time_w));
                    text.draw(c, Face::Body, 28, bx0 + 26, ly, p.chalk, &name);
                    text.draw_right(c, Face::Body, 28, right, ly, p.dust, &time);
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
            let cat_w = stand(c, Piece::Cat, MARGIN + lamp_w / 2 + u(c.h, 20.0), sc.floor + sc.k, sc.k, false);
            stand(c, Piece::Blanket, MARGIN + lamp_w / 2 + cat_w + u(c.h, 50.0), sc.floor + sc.k, sc.k, false);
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
            let mut games = stage.games.iter();
            let mut col = 0;
            let mut one = |c: &mut Canvas, text: &mut Text, g: Shown, kick: &str, name: &str, hero: String, sub: String, sticker: Sticker| {
                let cx = MARGIN + half * col + half / 2;
                let cub = piece(Piece::Cubby);
                let ck = ((half - u(c.h, 30.0)) as f32 / cub.w as f32).min(sc.k as f32 * 1.6).max(1.0);
                let (cw, ch) = ((cub.w as f32 * ck) as i32, (cub.h as f32 * ck) as i32);
                let cy = sc.floor - ch + sc.k;
                art::blit_scaled(c, &sprite_pic(cub, 1), cx - cw / 2, cy, cw, ch, 256, (0, c.h));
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
                let w = half - u(c.h, 24.0);
                let x = cx - w / 2;
                words(kick, name).big(44).hero(hero, accent()).hero_px(67).line(sub, p.dust).paint(c, text, x, sc.top - u(c.h, 30.0), w, cy - 8);
                col += 1;
            };
            if let Some(m) = longest {
                let g = games.next().cloned().unwrap_or_default();
                one(c, text, g, "Longest session", &m.game.name, ph::duration(m.secs), format!("{} · {}", ph::date(m.day), names(&m.game.system).0), Sticker::Marathon);
            }
            if let Some(b) = back {
                let g = games.next().cloned().unwrap_or_default();
                one(c, text, g, "Welcome back", &b.game.name, ph::gap(b.gap_days), format!("away, back on {} · {}", ph::date(b.day), names(&b.game.system).0), Sticker::CameBack);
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
            words("Pinned from your album", big).big(50).paint(c, text, MARGIN, y0, right - MARGIN - u(c.h, 200.0), sc.floor);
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
            if let Some(g) = stage.games.first() {
                if let Some(f) = &g.front {
                    art::soft_shadow(c, x + 4, sc.floor - 6, f.w - 8, 8, u(c.h, 14.0), 0.5, (0, c.h));
                    art::blit(c, f, x, sc.floor - f.h, 256, (0, c.h));
                    stamp(c, Sticker::TopGame, x + u(c.h, 12.0), sc.floor - f.h - u(c.h, 4.0), 1.0, -14.0, t, 0.6);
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
            if !pics.is_empty() {
                stand(c, Piece::Bookend, end, sc.floor, sc.k, false);
            }
            if let Some((con, cx, cw, ch)) = con_place {
                art::blit_scaled(c, &sprite_pic(con, 1), cx, sc.floor - ch + sc.k * 2, cw, ch, 256, (0, c.h));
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
            text.draw(c, Face::Body, 28, hx, y, p.dust, &h1);
            y += 22;
            // Three numbers in a row, each with its word under it.
            let nums = [(ph::duration(s.secs), "played"), (s.games.len().to_string(), if s.games.len() == 1 { "game" } else { "games" }), (s.days_played.to_string(), if s.days_played == 1 { "day" } else { "days" })];
            let room_w = right - MARGIN - u(c.h, 330.0);
            let mut px = 96u32;
            let gap = u(c.h, 48.0);
            while px > 50 && nums.iter().map(|(n, _)| text.width(Face::Title, px, n)).sum::<i32>() + 2 * gap > room_w {
                px -= 6;
            }
            let mut nx = hx;
            y += px as i32 + 6;
            for (j, (n, label)) in nums.iter().enumerate() {
                let nw = text.width(Face::Title, px, n);
                text.draw(c, Face::Title, px, nx, y, if j == 0 { accent() } else { p.chalk }, n);
                let lw = text.width(Face::Body, 28, label);
                // Under the figure with room for marks over the letters (Vietnamese "đã chơi").
                text.draw(c, Face::Body, 28, nx + (nw - lw).max(0) / 2, y + crate::type_scale::line(28, 22), p.dust, label);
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
            let sub = text.fit(Face::Body, 28, &sub, right - MARGIN);
            text.draw(c, Face::Body, 28, MARGIN, y + crate::type_scale::line(28, 22) + crate::type_scale::line(28, 18), p.dust, &sub);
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
    header(c, text);
    let (title, line) = empty_words(r, stage.shelf_count);
    words(kicker_of(r), title).big(60).line(line, amber()).paint(c, text, MARGIN, sc.top, right - MARGIN, sc.floor - u(c.h, 220.0));
}

// ---- the posters -------------------------------------------------------------------------------------------------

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
    text.draw(c, Face::Title, 44, m, y, p.amber, &sub);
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
            art::blit_pose(c, &sprite_pic(sp, 1), (cx - fw / 2 + 20) as f32, (shelf1 - ph_ - fh) as f32, 1.8, (-14f32).to_radians(), 255, None, (0, h));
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
        let line = format!("Main console: {console}");
        let line = text.fit(Face::Body, 40, &line, w - 2 * m);
        centred(c, text, Face::Body, 40, w / 2, shelf2 + 110, p.chalk, &line);
        crate::share_shelf::mark_at(c, text, w / 2, shelf2 + 190);
    } else {
        let line = format!("Main console: {console}");
        let line = text.fit(Face::Body, 36, &line, w / 2);
        text.draw(c, Face::Body, 36, m, shelf1 + 96, p.chalk, &line);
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
