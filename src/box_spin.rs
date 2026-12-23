//! The game's box in the hand on a two-screen handheld's lower touch screen (Settings › Screen & sound › Lower screen:
//! Game box, docs/DUAL-SCREEN.md). The upper screen browses the shelf; below, the selected game's case stands as a
//! solid box (its front with the cover, its spine, its back with the description and the screenshots) and a finger
//! turns it all the way round, with a little tilt up and down, as a box held in the hand.
//!
//! Two parts, both without the app:
//! - `Spin`: the turn under the finger. A drag turns the box with the finger (`DRAG_HALF_TURN` of the screen's width for
//!   half a turn) and tilts it a little (`PITCH_MAX`); let go, it keeps the finger's speed and slows down (`FRICTION_S`),
//!   then settles on the nearest side when it stops close to one. A double tap, or the Front / Spine / Back buttons,
//!   turn it there smoothly (`turn_to`). A new game (`show`) stands front on, and a cancelled touch (`cancel`) holds no
//!   drag. It asks for frames only while it moves (`wake`), so the screen sleeps when nobody touches it. Buttons turn it
//!   too (`keys`, Game details › Manual & media › Spin the box on every handheld): left and right held turn it at
//!   `KEY_SPEED` and let go it runs out softly; up and down held tilt it.
//! - `paint`: the box as a cuboid in perspective, each visible side mapped from its picture (`Tex`) with smooth edges
//!   and no seams between sides.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::time::{Duration, Instant};

use crate::gfx::{mix, Canvas};

/// How far the finger goes sideways, as a share of the screen's width, for half a turn: as on the game card's box
/// (`game_box::DRAG_HALF_TURN`), so both boxes feel the same in the hand.
pub const DRAG_HALF_TURN: f32 = crate::game_box::DRAG_HALF_TURN;
/// The most the box tilts toward or away from you, in radians (about 15 degrees): enough to see its top or foot.
pub const PITCH_MAX: f32 = 0.26;
/// How quickly a turn let go slows down: its speed falls to a third in this many seconds.
pub const FRICTION_S: f32 = 0.45;
/// Below this speed (radians a second) a turn let go has stopped.
const STOP_SPEED: f32 = 0.6;
/// The fastest a flick turns the box: two turns a second.
const MAX_SPEED: f32 = 2.0 * TAU;
/// A turn that stops this close to a side (radians, about 20 degrees) settles on it.
const DETENT: f32 = 0.35;
/// A touch that moves less than this share of the screen's width is a tap.
const TAP_SLOP: f32 = 0.025;
/// A tap longer than this is no tap.
const TAP_MS: u64 = 350;
/// Two taps this close in time and place are a double tap (back to the front).
const DOUBLE_MS: u64 = 400;
/// A finger that last moved longer ago than this before it lifted had stopped: no flick.
const FLICK_MS: u64 = 80;
/// A drag that heard nothing for this long is over (a lift that never came): the box no longer waits for it.
const STALE_DRAG: Duration = Duration::from_secs(3);
/// How long the tilt takes to come back level after the finger lifts (its time constant).
const PITCH_BACK_S: f32 = 0.12;
/// Left or right held turns the box this fast (radians a second): a whole turn in about two seconds.
pub const KEY_SPEED: f32 = 3.0;
/// A press starts the turn at this share of `KEY_SPEED` (a short press turns it visibly), held it reaches the whole.
const KEY_START: f32 = 0.7;
/// How quickly a held turn reaches `KEY_SPEED`, and a held tilt its limit (time constants).
const KEY_EASE_S: f32 = 0.15;
/// A turn by the buttons let go runs out quicker than a flick (`FRICTION_S`): the box stops near where it was let go.
const KEY_FRICTION_S: f32 = 0.3;

/// The sides the buttons below turn to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Front,
    Spine,
    Back,
}

impl Side {
    pub const ALL: [Side; 3] = [Side::Front, Side::Spine, Side::Back];

    /// The turn that shows this side.
    pub fn yaw(self) -> f32 {
        match self {
            Side::Front => 0.0,
            Side::Spine => FRAC_PI_2,
            Side::Back => PI,
        }
    }

    /// Its button's word (translated where it is painted). The back's key is not the "Back" that leaves a page.
    pub fn label(self) -> &'static str {
        match self {
            Side::Front => "Front",
            Side::Spine => "Spine",
            Side::Back => "Back\u{200b}",
        }
    }
}

/// The turn's angle brought into -PI..PI.
fn wrap(a: f32) -> f32 {
    let a = a.rem_euclid(TAU);
    if a > PI { a - TAU } else { a }
}

/// What a touch did (`Spin::touch`): a tap, where, and whether it was the second of a double tap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tap {
    pub x: f32,
    pub y: f32,
    pub double: bool,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    /// Where and when the finger went down.
    start: (f32, f32),
    began: Instant,
    /// Where it was last and when.
    last: (f32, f32),
    at: Instant,
    /// The box's tilt when the finger went down.
    pitch0: f32,
    /// It moved past `TAP_SLOP`: no tap.
    moved: bool,
    /// The finger's turning speed, radians a second, smoothed.
    speed: f32,
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f32,
    to: f32,
    began: Instant,
    span: Duration,
}

/// The box's turn under the finger (see the module's notes). Angles in radians: `yaw` 0 shows the front, PI/2 the spine,
/// PI the back; `pitch` above 0 tips its top toward you.
#[derive(Clone, Debug, Default)]
pub struct Spin {
    yaw: f32,
    pitch: f32,
    /// The speed of a turn let go.
    speed: f32,
    drag: Option<Drag>,
    glide: Option<Glide>,
    /// The game the box is of: another one starts front on.
    shows: Option<u64>,
    /// A drag going on as the game changed: its moves are not the new box's, until the finger lifts or comes down again.
    swallow: bool,
    /// The last tap, for a double tap.
    last_tap: Option<(Instant, (f32, f32))>,
    /// When the box moved last (`tick`).
    ticked: Option<Instant>,
    /// The buttons held (`keys`): the turn (-1 left, 1 right) and the tilt (1 its top toward you, -1 its foot).
    keys: (i8, i8),
    /// The speed it runs out with came from the buttons (`KEY_FRICTION_S`).
    key_run: bool,
}

impl Spin {
    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// The turn as degrees from the front, 0 to 360.
    pub fn degrees(&self) -> f32 {
        self.yaw.rem_euclid(TAU).to_degrees()
    }

    /// A finger is on the box.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The side nearest to the way the box is turned.
    pub fn nearest(&self) -> Side {
        let a = wrap(self.yaw).abs();
        if a < FRAC_PI_2 / 2.0 {
            Side::Front
        } else if a > PI - FRAC_PI_2 / 2.0 {
            Side::Back
        } else if wrap(self.yaw) > 0.0 {
            Side::Spine
        } else {
            // The opening edge, across from the spine: the nearer of front and back is lit.
            if a < FRAC_PI_2 { Side::Front } else { Side::Back }
        }
    }

    /// The box of game `key` is shown. Another game than before stands front on, level and still, and a drag going on
    /// turns nothing more until the finger lifts.
    pub fn show(&mut self, key: Option<u64>) {
        if self.shows == key {
            return;
        }
        self.shows = key;
        self.reset();
    }

    /// Front on, level and still, no drag (a finger still down turns nothing until it lifts).
    pub fn reset(&mut self) {
        self.swallow = self.drag.is_some();
        *self = Spin { shows: self.shows, swallow: self.swallow, ..Spin::default() };
    }

    /// Set straight to an angle (snapshots and tests).
    pub fn set(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch.clamp(-PITCH_MAX, PITCH_MAX);
        self.speed = 0.0;
        self.glide = None;
    }

    /// The touch was taken back (Android's ACTION_CANCEL, a window that lost its touches): no lift, so no tap and no
    /// flick; the box stays where the finger left it and comes back level.
    pub fn cancel(&mut self, now: Instant) {
        self.settle_from(now);
        self.drag = None;
        self.swallow = false;
        self.speed = 0.0;
    }

    /// A touch at `(x, y)` on a screen `w` x `h` (the same units, any): turns the box. A tap comes back for the buttons
    /// (`Tap::double` for the second of two); a double tap off them turns the box to its front (the caller decides).
    pub fn touch(&mut self, phase: crate::touch::Phase, (x, y): (f32, f32), (w, h): (f32, f32), now: Instant) -> Option<Tap> {
        use crate::touch::Phase;
        let (w, h) = (w.max(1.0), h.max(1.0));
        match phase {
            Phase::Down => {
                self.swallow = false;
                self.begin((x, y), now);
                None
            }
            Phase::Move => {
                if self.swallow {
                    return None;
                }
                // A move with no drag (its down was lost, or a stale drag ended): the drag starts here, without a jump.
                let Some(mut d) = self.drag else {
                    self.begin((x, y), now);
                    if let Some(d) = self.drag.as_mut() {
                        d.moved = true;
                    }
                    return None;
                };
                let dx = x - d.last.0;
                let dt = now.saturating_duration_since(d.at).as_secs_f32();
                let turn = dx / (DRAG_HALF_TURN * w) * PI;
                self.yaw += turn;
                // The tilt follows the finger's way down from where it came down, softly to its limit.
                let down = (y - d.start.1) / (0.35 * h);
                self.pitch = (d.pitch0 + PITCH_MAX * down.tanh()).clamp(-PITCH_MAX, PITCH_MAX);
                if dt > 0.004 {
                    d.speed = 0.6 * (turn / dt) + 0.4 * d.speed;
                }
                if (x - d.start.0).abs() > TAP_SLOP * w || (y - d.start.1).abs() > TAP_SLOP * w {
                    d.moved = true;
                }
                d.last = (x, y);
                d.at = now;
                self.drag = Some(d);
                None
            }
            Phase::Up => {
                if std::mem::take(&mut self.swallow) {
                    return None;
                }
                let d = self.drag.take()?;
                self.ticked = Some(now);
                let quick = now.saturating_duration_since(d.began) <= Duration::from_millis(TAP_MS);
                if !d.moved && quick {
                    let double = self.last_tap.is_some_and(|(at, (tx, ty))| {
                        now.saturating_duration_since(at) <= Duration::from_millis(DOUBLE_MS)
                            && (x - tx).abs() <= 3.0 * TAP_SLOP * w
                            && (y - ty).abs() <= 3.0 * TAP_SLOP * w
                    });
                    self.last_tap = if double { None } else { Some((now, (x, y))) };
                    return Some(Tap { x, y, double });
                }
                // A flick: the finger's speed, if it was still moving as it lifted.
                let moving = now.saturating_duration_since(d.at) <= Duration::from_millis(FLICK_MS);
                self.speed = if moving { d.speed.clamp(-MAX_SPEED, MAX_SPEED) } else { 0.0 };
                self.key_run = false;
                if self.speed.abs() < STOP_SPEED {
                    self.speed = 0.0;
                    self.settle_from(now);
                }
                None
            }
        }
    }

    fn begin(&mut self, at: (f32, f32), now: Instant) {
        // A finger on a turning box stops it where it is.
        self.speed = 0.0;
        self.key_run = false;
        self.glide = None;
        self.drag = Some(Drag { start: at, began: now, last: at, at: now, pitch0: self.pitch, moved: false, speed: 0.0 });
        self.ticked = Some(now);
    }

    /// The lower display's drawing surface is gone: drop any active drag, flick momentum, or settle glide so the
    /// 60 Hz spin timer stops waking until a surface returns.
    pub fn stop_for_surface_loss(&mut self) {
        self.drag = None;
        self.swallow = false;
        self.speed = 0.0;
        self.glide = None;
        self.pitch = 0.0;
        self.ticked = None;
    }

    /// Entering or waking from sleep: drop held directional keys, active drags, residual velocity, and tilt so a
    /// missed release while asleep never leaves the box turning or waking the loop. Keeps the current yaw angle.
    pub fn stop_for_sleep(&mut self) {
        self.keys = (0, 0);
        self.key_run = false;
        self.stop_for_surface_loss();
    }

    /// The turn has stopped: settle only onto a printed side (Front, Spine, Back), never the unprinted opening edge.
    fn settle_from(&mut self, now: Instant) {
        let best = Side::ALL
            .into_iter()
            .map(|side| wrap(side.yaw() - self.yaw))
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.0);
        if best.abs() <= DETENT && best.abs() > 1e-4 {
            self.glide_to(self.yaw + best, now);
        }
    }

    fn glide_to(&mut self, to: f32, now: Instant) {
        let way = (to - self.yaw).abs();
        let span = crate::motion::span(crate::motion::Kind::Move, Duration::from_secs_f32(0.2 + 0.25 * (way / PI).min(1.0)));
        self.speed = 0.0;
        if span.is_zero() || way < 1e-4 {
            self.yaw = to;
            self.glide = None;
            return;
        }
        self.glide = Some(Glide { from: self.yaw, to, began: now, span });
        self.ticked = Some(now);
    }

    /// Turns the box smoothly to `side` the short way round (its buttons; a double tap: the front).
    pub fn turn_to(&mut self, side: Side, now: Instant) {
        let to = self.yaw + wrap(side.yaw() - self.yaw);
        self.drag = None;
        // A side asked for while a turn button is held: the side wins, the held button turns no more until pressed again.
        self.keys.0 = 0;
        self.glide_to(to, now);
    }

    /// The buttons held now: `turn` -1 (left), 0 or 1 (right), `tilt` 1 (up: its top toward you), 0 or -1 (down: its
    /// foot). A turn pressed starts at once and speeds up to `KEY_SPEED` while held; let go it runs out softly and settles
    /// on a side close by (as a flick). A tilt held leans the box to its limit; let go it comes back level.
    pub fn keys(&mut self, turn: i8, tilt: i8, now: Instant) {
        let (turn, tilt) = (turn.signum(), tilt.signum());
        if !self.moving() {
            // From rest: the first step is measured from now, not from the last movement long ago.
            self.ticked = Some(now);
        }
        if turn != 0 && turn != self.keys.0 {
            self.drag = None;
            self.glide = None;
            let way = f32::from(turn);
            let start = way * KEY_SPEED * KEY_START;
            // Already turning that way faster (a press again while it runs out): kept.
            if self.speed * way < start * way {
                self.speed = start;
            }
        }
        if turn != 0 || self.keys.0 != 0 {
            self.key_run = true;
        }
        if turn == 0 && self.keys.0 != 0 && self.speed.abs() < STOP_SPEED {
            self.speed = 0.0;
            self.settle_from(now);
        }
        self.keys = (turn, tilt);
    }

    /// The buttons held (`keys`).
    pub fn held(&self) -> (i8, i8) {
        self.keys
    }

    /// Moves the box on to `now`: the flick slowing down, the glide to a side, the tilt coming back level. True while it
    /// still moves.
    pub fn tick(&mut self, now: Instant) -> bool {
        let dt = self.ticked.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32()).min(0.1);
        self.ticked = Some(now);
        if let Some(d) = self.drag {
            if now.saturating_duration_since(d.at) > STALE_DRAG {
                self.cancel(now);
            }
        }
        if self.keys.0 != 0 {
            // Held: on toward the button's speed, smoothly.
            let target = self.keys.0 as f32 * KEY_SPEED;
            let k = 1.0 - (-dt / KEY_EASE_S).exp();
            let before = self.speed;
            self.speed += (target - self.speed) * k;
            self.yaw += (before + self.speed) / 2.0 * dt;
        } else if self.speed != 0.0 {
            // Exact for any step: the speed falls by e every FRICTION_S, the way it goes is its integral.
            let friction = if self.key_run { KEY_FRICTION_S } else { FRICTION_S };
            let k = (-dt / friction).exp();
            self.yaw += self.speed * friction * (1.0 - k);
            self.speed *= k;
            if self.speed.abs() < STOP_SPEED {
                self.speed = 0.0;
                self.settle_from(now);
            }
        }
        if let Some(g) = self.glide {
            let t = (now.saturating_duration_since(g.began).as_secs_f32() / g.span.as_secs_f32().max(1e-3)).min(1.0);
            // Ease in and out: it leaves and arrives gently.
            let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
            self.yaw = g.from + (g.to - g.from) * e;
            if t >= 1.0 {
                self.yaw = g.to;
                self.glide = None;
            }
        }
        if self.keys.1 != 0 {
            // Held: on toward the tilt's limit, smoothly.
            let to = self.keys.1 as f32 * PITCH_MAX;
            self.pitch += (to - self.pitch) * (1.0 - (-dt / KEY_EASE_S).exp());
            if (to - self.pitch).abs() < 0.002 {
                self.pitch = to;
            }
        } else if self.drag.is_none() && self.pitch != 0.0 {
            self.pitch *= (-dt / PITCH_BACK_S).exp();
            if self.pitch.abs() < 0.002 {
                self.pitch = 0.0;
            }
        }
        // Keep the angle small over many turns (the same picture).
        if self.drag.is_none() && self.glide.is_none() && self.keys.0 == 0 && self.yaw.abs() > TAU {
            self.yaw = self.yaw.rem_euclid(TAU);
        }
        self.moving()
    }

    /// The box moves on its own (a flick, a glide, the tilt coming back): it needs frames.
    pub fn moving(&self) -> bool {
        let tilt_to = self.keys.1 as f32 * PITCH_MAX;
        self.speed != 0.0 || self.glide.is_some() || self.keys.0 != 0 || (self.drag.is_none() && self.pitch != tilt_to)
    }

    /// When the box wants its next frame: a refresh from now while it moves on its own, else never (a finger's moves
    /// ask for their own frames, and a box at rest is not painted again).
    pub fn wake(&self, now: Instant) -> Option<Instant> {
        let stale = self.drag.map(|d| d.at + STALE_DRAG + Duration::from_millis(1));
        let frame = self.moving().then(|| now + Duration::from_micros(16_667));
        match (frame, stale) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// A side's picture: ARGB pixels (the top byte its cover, 0 clear), and the same at half and a quarter of its size
/// for a side seen at a slant (no shimmer).
#[derive(Clone, Debug)]
pub struct Tex {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    opaque: bool,
    smaller: Vec<(i32, i32, Vec<u32>)>,
    /// Per level (the picture, its half, its quarter): the rows around its middle whose every pixel is solid, first to
    /// past the last. A case's front is clear only in its round corners: a span in the rows between them needs no look at each pixel's cover.
    solid: Vec<(i32, i32)>,
}

/// The rows around the middle of a `w` wide picture that are solid from end to end (first, past the last).
fn solid_rows(w: i32, h: i32, px: &[u32]) -> (i32, i32) {
    let solid = |y: &i32| px[(y * w) as usize..((y + 1) * w) as usize].iter().all(|p| p >> 24 == 0xff);
    let above = (0..h / 2).rev().take_while(solid).count() as i32;
    let below = (h / 2..h).take_while(solid).count() as i32;
    (h / 2 - above, h / 2 + below)
}

impl Tex {
    pub fn new(w: i32, h: i32, px: Vec<u32>) -> Tex {
        let (w, h) = (w.max(1), h.max(1));
        let px = if px.len() == (w * h) as usize { px } else { vec![0xff00_0000; (w * h) as usize] };
        let opaque = px.iter().all(|p| p >> 24 == 0xff);
        let mut smaller = Vec::new();
        let (mut cw, mut ch, mut cur) = (w, h, px.clone());
        for _ in 0..2 {
            if cw < 4 || ch < 4 {
                break;
            }
            let (nw, nh) = (cw / 2, ch / 2);
            let mut next = vec![0u32; (nw * nh) as usize];
            for y in 0..nh {
                for x in 0..nw {
                    let at = |dx: i32, dy: i32| cur[((2 * y + dy) * cw + 2 * x + dx) as usize];
                    next[(y * nw + x) as usize] = average4([at(0, 0), at(1, 0), at(0, 1), at(1, 1)]);
                }
            }
            smaller.push((nw, nh, next.clone()));
            (cw, ch, cur) = (nw, nh, next);
        }
        let solid = std::iter::once((w, h, &px)).chain(smaller.iter().map(|(w, h, px)| (*w, *h, px))).map(|(w, h, px)| solid_rows(w, h, px)).collect();
        Tex { w, h, px, opaque, smaller, solid }
    }

    /// An opaque picture (the screen's pixels have no cover byte): every pixel solid.
    pub fn solid(w: i32, h: i32, px: Vec<u32>) -> Tex {
        Tex::new(w, h, px.into_iter().map(|p| p | 0xff00_0000).collect())
    }

    /// One colour.
    pub fn plain(color: u32) -> Tex {
        Tex::new(2, 2, vec![color | 0xff00_0000; 4])
    }

    /// The level for `texels` picture pixels a screen pixel: 0 the picture, 1 its half, 2 its quarter.
    fn level(&self, texels: f32) -> (i32, i32, &[u32]) {
        match self.level_at(texels) {
            0 => (self.w, self.h, &self.px),
            n => {
                let (w, h, px) = &self.smaller[n - 1];
                (*w, *h, px)
            }
        }
    }

    fn level_at(&self, texels: f32) -> usize {
        let want = if texels > 3.0 { 2 } else if texels > 1.5 { 1 } else { 0 };
        want.min(self.smaller.len())
    }
}

/// The mean of four ARGB pixels, each colour weighed by its cover.
fn average4(p: [u32; 4]) -> u32 {
    let (mut a, mut r, mut g, mut b) = (0u32, 0u32, 0u32, 0u32);
    for q in p {
        let qa = q >> 24;
        a += qa;
        r += ((q >> 16) & 0xff) * qa;
        g += ((q >> 8) & 0xff) * qa;
        b += (q & 0xff) * qa;
    }
    if a == 0 {
        return 0;
    }
    ((a / 4) << 24) | ((r / a) << 16) | ((g / a) << 8) | (b / a)
}

/// The picture at (u, v) (0 to 1 across and down), smoothly between its pixels: (colour, cover 0 to 1).
#[cfg(test)]
#[inline]
fn sample((w, h, px): (i32, i32, &[u32]), opaque: bool, u: f32, v: f32) -> (f32, f32, f32, f32) {
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as i32, fy as i32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let p = |x: i32, y: i32| px[(y * w + x) as usize];
    let q = [(p(x0, y0), (1.0 - tx) * (1.0 - ty)), (p(x1, y0), tx * (1.0 - ty)), (p(x0, y1), (1.0 - tx) * ty), (p(x1, y1), tx * ty)];
    let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (c, k) in q {
        let ca = if opaque { 1.0 } else { (c >> 24) as f32 / 255.0 };
        let k = k * ca;
        r += ((c >> 16) & 0xff) as f32 * k;
        g += ((c >> 8) & 0xff) as f32 * k;
        b += (c & 0xff) as f32 * k;
        a += k;
    }
    if a <= 1e-6 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    (r / a, g / a, b / a, a)
}

/// The box's six sides: its front, spine (its left side, as a case's on the shelf) and back as pictures, the other three
/// (top, foot, the opening edge) in `edge`'s colour; `size` is its width, height and depth in any one unit.
#[derive(Clone, Debug)]
pub struct Faces {
    pub front: Tex,
    pub spine: Tex,
    pub back: Tex,
    pub edge: u32,
    pub size: (f32, f32, f32),
}

/// Which picture a side shows, and whether it shines (a glossy print).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Front,
    Back,
    Spine,
    Plain,
}

/// The six sides as corners of the unit box (-1/1 on each axis, y down, z away from you): top left, top right, bottom
/// right, bottom left as each is seen from outside.
const SIDES: [(Part, [[i8; 3]; 4]); 6] = [
    (Part::Front, [[-1, -1, -1], [1, -1, -1], [1, 1, -1], [-1, 1, -1]]),
    (Part::Back, [[1, -1, 1], [-1, -1, 1], [-1, 1, 1], [1, 1, 1]]),
    (Part::Spine, [[-1, -1, 1], [-1, -1, -1], [-1, 1, -1], [-1, 1, 1]]),
    (Part::Plain, [[1, -1, -1], [1, -1, 1], [1, 1, 1], [1, 1, -1]]),
    (Part::Plain, [[-1, -1, 1], [1, -1, 1], [1, -1, -1], [-1, -1, -1]]),
    (Part::Plain, [[-1, 1, -1], [1, 1, -1], [1, 1, 1], [-1, 1, 1]]),
];

/// How far the eye is from the box's middle, in box heights: a hand's length, a gentle perspective.
const EYE: f32 = 4.5;

/// Screen pixels per box height for a box `size` in `room`: as large as keeps it inside at every turn, level (no zooming
/// as it turns), some of its tilt too (the rest is held inside by `project`).
pub fn fit(size: (f32, f32, f32), room: (i32, i32, i32, i32)) -> f32 {
    fit_for_extent(fit_extent(size), room)
}

/// Maximum projected half-width and half-height (at unit scale) across all turns and tilts of a box `size`.
/// Depends only on `size`, so callers can cache it once per game box instead of re-projecting 72 turns every frame.
pub fn fit_extent(size: (f32, f32, f32)) -> (f32, f32) {
    let dims = dims(size);
    let (mut far_x, mut far_y) = (1e-3f32, 1e-3f32);
    for step in 0..72 {
        // Room for some of the tilt at every turn; the rest of it where the box leaves room (`project`).
        for p in [-0.6 * PITCH_MAX, 0.0, 0.6 * PITCH_MAX] {
            for c in corners(dims, step as f32 * TAU / 72.0, p) {
                far_x = far_x.max(c[0].abs());
                far_y = far_y.max(c[1].abs());
            }
        }
    }
    (far_x, far_y)
}

/// Screen pixels per box height for a precomputed [`fit_extent`] in `room`.
pub fn fit_for_extent((far_x, far_y): (f32, f32), room: (i32, i32, i32, i32)) -> f32 {
    (room.2 as f32 / 2.0 / far_x).min(room.3 as f32 / 2.0 / far_y) * 0.98
}

/// The box's corners on screen and how far each is, using a precomputed `extent` (`fit_extent(size)`).
fn project_with_extent(size: (f32, f32, f32), extent: (f32, f32), room: (i32, i32, i32, i32), yaw: f32, pitch: f32) -> ([[f32; 3]; 8], f32) {
    let dims = dims(size);
    let (rx, ry, rw, rh) = room;
    let s = fit_for_extent(extent, room);
    // The tilt as far as the box stays inside: a box seen from its long side tilts less than one seen face on.
    let inside = |p: f32| corners(dims, yaw, p).iter().all(|c| (c[1] * s).abs() <= rh as f32 / 2.0 - 2.0 && (c[0] * s).abs() <= rw as f32 / 2.0 - 2.0);
    let pitch = if inside(pitch) {
        pitch
    } else {
        let (mut lo, mut hi) = (0.0f32, pitch);
        for _ in 0..12 {
            let mid = (lo + hi) / 2.0;
            if inside(mid) { lo = mid } else { hi = mid }
        }
        lo
    };
    let (cx, cy) = (rx as f32 + rw as f32 / 2.0, ry as f32 + rh as f32 / 2.0);
    let out = corners(dims, yaw, pitch).map(|[x, y, z]| [cx + s * x, cy + s * y, z]);
    (out, s)
}

/// The box's width, height and depth with its height 1.
fn dims((bw, bh, bd): (f32, f32, f32)) -> (f32, f32, f32) {
    (bw / bh.max(1e-3), 1.0, bd / bh.max(1e-3))
}

/// The eight corners of a box `dims` (width, height, depth, height 1) turned and tilted, in perspective at the unit scale
/// around the middle: (x, y, depth). Corner `i` has bit 0 its right side, bit 1 its foot, bit 2 its back.
fn corners(dims: (f32, f32, f32), yaw: f32, pitch: f32) -> [[f32; 3]; 8] {
    let (bw, bh, bd) = dims;
    let (sy, cyaw) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    std::array::from_fn(|i| {
        let (x, y, z) = (
            if i & 1 == 0 { -0.5 * bw } else { 0.5 * bw },
            if i & 2 == 0 { -0.5 * bh } else { 0.5 * bh },
            if i & 4 == 0 { -0.5 * bd } else { 0.5 * bd },
        );
        let (x1, z1) = (x * cyaw - z * sy, x * sy + z * cyaw);
        let (y2, z2) = (y * cp - z1 * sp, y * sp + z1 * cp);
        let k = EYE / (EYE + z2);
        [x1 * k, y2 * k, z2]
    })
}

fn corner(c: [i8; 3]) -> usize {
    (c[0] > 0) as usize | ((c[1] > 0) as usize) << 1 | ((c[2] > 0) as usize) << 2
}

/// Paints the box of `faces` turned by `yaw` and tilted by `pitch` into `room` (x, y, w, h, design pixels) of `c`, over
/// what is there. Returns the rectangle it painted in (design pixels).
pub fn paint(c: &mut Canvas, faces: &Faces, room: (i32, i32, i32, i32), yaw: f32, pitch: f32) -> (i32, i32, i32, i32) {
    paint_at(c, faces, room, yaw, pitch, Detail::Full)
}

/// How finely the sides' pictures are mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Every screen pixel its own (a box at rest, and every frame on a panel up to 640x480).
    Full,
    /// Inside a side, a picture pixel for each 2x2 screen pixels; the outlines stay smooth at full size. Only while the
    /// box turns on a large panel painted in software (`coarse_while_moving`): a quarter of the work, unseen in motion.
    Half,
}

/// Whether a panel `w` x `h` screen pixels big maps the box at half detail while it moves: larger than 640x480.
pub fn coarse_while_moving(w: i32, h: i32) -> bool {
    w as i64 * h as i64 > 640 * 480
}

/// `paint` at `detail`.
pub fn paint_at(c: &mut Canvas, faces: &Faces, room: (i32, i32, i32, i32), yaw: f32, pitch: f32, detail: Detail) -> (i32, i32, i32, i32) {
    paint_at_extent(c, faces, room, yaw, pitch, detail, fit_extent(faces.size))
}

/// `paint_at` with a cached `extent` from [`fit_extent`], avoiding per-frame 72-turn bounding projections.
pub fn paint_at_extent(c: &mut Canvas, faces: &Faces, room: (i32, i32, i32, i32), yaw: f32, pitch: f32, detail: Detail, extent: (f32, f32)) -> (i32, i32, i32, i32) {
    // Painted natively in the screen's pixels: on a panel painted at half the design size (`Canvas::n`) the room is halved.
    let n = c.n().max(1);
    let (pts, _) = project_with_extent(faces.size, extent, (room.0 / n, room.1 / n, room.2 / n, room.3 / n), yaw, pitch);
    // Which sides face the eye: those whose outward normal points toward it (the eye at -EYE, in box heights).
    let mut seen = [false; 6];
    let mut quads = [[[0.0f32; 3]; 4]; 6];
    for (i, (_, cs)) in SIDES.iter().enumerate() {
        let q: [[f32; 3]; 4] = std::array::from_fn(|k| pts[corner(cs[k])]);
        quads[i] = q;
        // On screen, a side seen from outside runs clockwise (y down): positive area.
        let area: f32 = (0..4).map(|k| { let (a, b) = (q[k], q[(k + 1) % 4]); a[0] * b[1] - b[0] * a[1] }).sum();
        seen[i] = area > 0.5;
    }
    let light = side_light(yaw, pitch);
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for i in 0..6 {
        if !seen[i] {
            continue;
        }
        let cs = SIDES[i].1;
        // An edge shared with another side in view is no outline: painted half a pixel past, the two meet without a seam.
        let inner: [bool; 4] = std::array::from_fn(|k| {
            let (a, b) = (corner(cs[k]), corner(cs[(k + 1) % 4]));
            (0..6).any(|j| j != i && seen[j] && (0..4).any(|m| corner(SIDES[j].1[m]) == b && corner(SIDES[j].1[(m + 1) % 4]) == a))
        });
        let part = SIDES[i].0;
        let tex = match part {
            Part::Front => Some(&faces.front),
            Part::Back => Some(&faces.back),
            Part::Spine => Some(&faces.spine),
            Part::Plain => None,
        };
        let sheen = match part {
            Part::Front => Some(yaw),
            Part::Back => Some(yaw - PI),
            _ => None,
        };
        let r = fill_side(c, &quads[i], inner, tex, faces.edge, light[i], sheen, detail);
        if let Some((a, b, cc, d)) = r {
            (x0, y0, x1, y1) = (x0.min(a), y0.min(b), x1.max(cc), y1.max(d));
        }
    }
    if x1 < x0 {
        return (room.0, room.1, 0, 0);
    }
    let r = (x0 * n, y0 * n, (x1 - x0) * n, (y1 - y0) * n);
    crate::shares::mark("box-spin", r.0, r.1, r.2, r.3);
    r
}

/// How bright each side is (0 to 1): the light from above, to the left and in front, a little ambient everywhere.
fn side_light(yaw: f32, pitch: f32) -> [f32; 6] {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let l = { let v = [-0.35f32, -0.55, -1.0]; let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt(); [v[0] / n, v[1] / n, v[2] / n] };
    let normals: [[f32; 3]; 6] = [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
    normals.map(|[x, y, z]| {
        let (x1, z1) = (x * cy - z * sy, x * sy + z * cy);
        let (y2, z2) = (y * cp - z1 * sp, y * sp + z1 * cp);
        let d = (x1 * l[0] + y2 * l[1] + z2 * l[2]).max(0.0);
        (0.5 + 0.55 * d).min(1.0)
    })
}

/// One ARGB pixel between `a` and `b`, `t` of 256 toward `b` (the colour only).
#[inline]
fn lerp_px(a: u32, b: u32, t: u32) -> u32 {
    let s = 256 - t;
    let rb = (((a & 0xff00ff) * s + (b & 0xff00ff) * t) >> 8) & 0xff00ff;
    let g = (((a & 0xff00) * s + (b & 0xff00) * t) >> 8) & 0xff00;
    rb | g
}

/// Scales packed `0x00RRGGBB` pixel `p` by `q8` in `0..=256` with rounding (SWAR integer lighting).
#[inline]
fn mul_px(p: u32, q8: u32) -> u32 {
    let rb = (((p & 0x00ff_00ff) * q8 + 0x0080_0080) >> 8) & 0x00ff_00ff;
    let g = (((p & 0x0000_ff00) * q8 + 0x0000_8000) >> 8) & 0x0000_ff00;
    rb | g
}

/// 512-entry Q15 lookup table for `exp(-t²)` over `t² ∈ [0, 2.6²]` (`2.6² = 6.76`): replaces per-pixel `expf()`
/// with a single 1 KiB L1-resident array load (< 0.37/255 sheen error).
const EXP_LUT_LEN: usize = 512;
const EXP_LUT_MAX_T2: f64 = 2.6 * 2.6;
const EXP_LUT_SCALE: f32 = (EXP_LUT_LEN - 1) as f32 / (2.6 * 2.6);
const EXP_LUT: [u16; EXP_LUT_LEN] = make_exp_lut();

const fn make_exp_lut() -> [u16; EXP_LUT_LEN] {
    let mut lut = [0u16; EXP_LUT_LEN];
    let mut i = 0;
    while i < EXP_LUT_LEN {
        let x = (i as f64) * EXP_LUT_MAX_T2 / ((EXP_LUT_LEN - 1) as f64);
        // Range-reduce by 16 (`y <= 0.4225`) so a 12-term alternating Taylor series is accurate to < 1e-13.
        let y = x / 16.0;
        let mut sum = 1.0;
        let mut term = 1.0;
        let mut k = 1;
        while k <= 12 {
            term = -term * y / (k as f64);
            sum += term;
            k += 1;
        }
        // Raise to the 16th power by 4 squarings.
        let mut v = sum;
        v *= v;
        v *= v;
        v *= v;
        v *= v;
        let q = (v * 32768.0 + 0.5) as u32;
        lut[i] = if q > 32768 { 32768 } else { q as u16 };
        i += 1;
    }
    lut
}

#[inline]
fn exp_neg_sq_q15(t2: f32) -> u32 {
    let idx = (t2 * EXP_LUT_SCALE + 0.5) as usize;
    if idx < EXP_LUT_LEN { EXP_LUT[idx] as u32 } else { 0 }
}

/// 1-tap nearest texel lookup from Q16 texel coordinates (used for `Detail::Half` interior while spinning,
/// where `Tex::level` already picked the matching mipmap). Returns `(0x00RRGGBB, alpha 0..=255)`.
#[inline]
fn sample_nearest_q16((w, h, px): (i32, i32, &[u32]), opaque: bool, ux: i32, vy: i32) -> (u32, u32) {
    let x = ((ux + 0x8000) >> 16).clamp(0, w - 1) as usize;
    let y = ((vy + 0x8000) >> 16).clamp(0, h - 1) as usize;
    let p = px[y * w as usize + x];
    let a = if opaque { 255 } else { p >> 24 };
    (p & 0x00ff_ffff, a)
}

/// Integer bilinear texel lookup from Q16 texel coordinates with an opaque-4-texel SWAR fastpath: even when a
/// case front or spine has rounded transparent corners (`Tex::opaque == false`), >99% of interior pixels hit the
/// 3-`lerp_px` fastpath without float conversions, falling back to alpha-weighted blending only at transparent corners.
#[inline]
fn sample_bilinear_q16((w, h, px): (i32, i32, &[u32]), opaque: bool, ux: i32, vy: i32) -> (u32, u32) {
    let ux = ux.clamp(0, (w - 1) << 16);
    let vy = vy.clamp(0, (h - 1) << 16);
    let x0 = (ux >> 16) as usize;
    let y0 = (vy >> 16) as usize;
    let wu = w as usize;
    let x1 = (x0 + 1).min(wu - 1);
    let y1 = (y0 + 1).min(h as usize - 1);
    let r0 = y0 * wu;
    let r1 = y1 * wu;
    let p00 = px[r0 + x0];
    let p10 = px[r0 + x1];
    let p01 = px[r1 + x0];
    let p11 = px[r1 + x1];
    let tx = ((ux >> 8) & 0xff) as u32;
    let ty = ((vy >> 8) & 0xff) as u32;
    if opaque || (p00 & p10 & p01 & p11) >= 0xff00_0000 {
        let top = lerp_px(p00, p10, tx);
        let bot = lerp_px(p01, p11, tx);
        return (lerp_px(top, bot, ty), 255);
    }
    let (sx, sy) = (256 - tx, 256 - ty);
    let qs = [(p00, sx * sy), (p10, tx * sy), (p01, sx * ty), (p11, tx * ty)];
    let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
    for (c, w16) in qs {
        let ca = c >> 24;
        if ca == 0 {
            continue;
        }
        let k = (w16 * ca + 128) >> 8;
        a += k;
        r += ((c >> 16) & 0xff) * k;
        g += ((c >> 8) & 0xff) * k;
        b += (c & 0xff) * k;
    }
    if a == 0 {
        return (0, 0);
    }
    let col = (((r / a).min(255)) << 16) | (((g / a).min(255)) << 8) | (b / a).min(255);
    let alpha = ((a + 128) >> 8).min(255);
    (col, alpha)
}

/// Applies SWAR lighting and optional glossy sheen (`EXP_LUT`) to an RGB pixel.
#[inline]
fn shade_rgb(rgb: u32, light_q8: u32, k_q16: u32, t: f32) -> u32 {
    let mut col = mul_px(rgb, light_q8);
    if k_q16 != 0 && t.abs() < 2.6 {
        let s_q8 = (k_q16 * exp_neg_sq_q15(t * t) + (1 << 22)) >> 23;
        if s_q8 > 0 {
            col = lerp_px(col, 0x00ff_ffff, s_q8);
        }
    }
    col
}

/// A half-detail span inside the picture: one picture pixel (`sample_nearest_q16`) for every two of `out`, through `shade`.
#[inline(always)]
fn span_nearest(out: &mut [u32], (w, _, px): (i32, i32, &[u32]), (mut ux, mut vy): (i32, i32), (dux, dvy): (i32, i32), mut shade: impl FnMut(u32) -> u32) {
    let (dux, dvy) = (dux.wrapping_mul(2), dvy.wrapping_mul(2));
    let mut next = || {
        let p = px[((vy + 0x8000) >> 16) as usize * w as usize + ((ux + 0x8000) >> 16) as usize];
        ux = ux.wrapping_add(dux);
        vy = vy.wrapping_add(dvy);
        shade(p)
    };
    let mut pairs = out.chunks_exact_mut(2);
    for two in &mut pairs {
        let col = next();
        two[0] = col;
        two[1] = col;
    }
    if let [one] = pairs.into_remainder() {
        *one = next();
    }
}

/// A full-detail span inside the picture and its solid rows: `sample_bilinear_q16` for every pixel of `out`, through `shade`.
#[inline(always)]
fn span_bilinear(out: &mut [u32], (w, _, px): (i32, i32, &[u32]), (mut ux, mut vy): (i32, i32), (dux, dvy): (i32, i32), mut shade: impl FnMut(u32) -> u32) {
    let w = w as usize;
    for dst in out {
        let at = (vy >> 16) as usize * w + (ux >> 16) as usize;
        let (above, below) = (&px[at..at + 2], &px[at + w..at + w + 2]);
        let (tx, ty) = (((ux >> 8) & 0xff) as u32, ((vy >> 8) & 0xff) as u32);
        *dst = shade(lerp_px(lerp_px(above[0], above[1], tx), lerp_px(below[0], below[1], tx), ty));
        ux = ux.wrapping_add(dux);
        vy = vy.wrapping_add(dvy);
    }
}

/// Writes an interior shaded pixel with alpha `0..=255` onto `dst`.
#[inline]
fn put_alpha(dst: &mut u32, col: u32, alpha: u32) {
    if alpha >= 255 {
        *dst = col;
    } else if alpha > 0 {
        *dst = mix(*dst, col, alpha + (alpha >> 7));
    }
}

/// Affine span length in screen pixels: perspective error at `EYE = 4.5` stays under 0.1 texel across 16 pixels,
/// cutting per-pixel `1.0 / den` divisions by 16×.
const AFFINE_SPAN: i32 = 16;

/// One side: the quad `q` (screen x, y and depth per corner, in the order of `SIDES`) filled with its picture (or `edge`),
/// lit by `light`, with smooth outlines and a sheen across a glossy print turned `sheen` from facing you, at `detail`.
/// The painted rectangle, if any.
#[allow(clippy::too_many_arguments)]
fn fill_side(c: &mut Canvas, q: &[[f32; 3]; 4], inner: [bool; 4], tex: Option<&Tex>, edge: u32, light: f32, sheen: Option<f32>, detail: Detail) -> Option<(i32, i32, i32, i32)> {
    // The screen's pixels: `stride` a row.
    let stride = c.stride().max(1);
    let (w, h) = (stride as i32, (c.pixels().len() / stride) as i32);
    let minx = q.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    let maxx = q.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
    let miny = q.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let maxy = q.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let (bx0, bx1) = (((minx - 1.0).floor() as i32).max(0), ((maxx + 1.0).ceil() as i32).min(w));
    let (by0, by1) = (((miny - 1.0).floor() as i32).max(0), ((maxy + 1.0).ceil() as i32).min(h));
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    // The edges' lines, their normals pointing inside, a pixel long: distance = n . p + c.
    let lines: [(f32, f32, f32, f32); 4] = std::array::from_fn(|k| {
        let (a, b) = (q[k], q[(k + 1) % 4]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt().max(1e-6);
        let (nx, ny) = (-dy / len, dx / len);
        // An inner edge reaches half a pixel further (the neighbour's smooth edge lies over it).
        let pad = if inner[k] { 1.0 } else { 0.5 };
        (nx, ny, -(nx * a[0] + ny * a[1]), pad)
    });
    // Screen to picture (Heckbert's square to quad, inverted): u, v = (A x + B y + C) / (G x + H y + I).
    let inv = square_to_quad(q).and_then(invert)?;
    let area = {
        let s: f32 = (0..4).map(|k| { let (a, b) = (q[k], q[(k + 1) % 4]); a[0] * b[1] - b[0] * a[1] }).sum();
        (s / 2.0).abs().max(1.0)
    };
    let texels = |t: &Tex| ((t.w * t.h) as f32 / area).sqrt();
    let level = tex.map(|t| t.level(texels(t)));
    let opaque = tex.is_none_or(|t| t.opaque);
    // The picture's rows without a clear pixel: a span that stays in them needs no look at each pixel's cover.
    let solid = tex.map_or((0, 0), |t| if t.opaque { (0, i32::MAX) } else { t.solid[t.level_at(texels(t))] });
    let light_q8 = (light.clamp(0.0, 1.0) * 256.0).round() as u32;
    let plain_col = mul_px(edge, light_q8);
    // The sheen: a soft band of light across the print that slides over it as the box turns, strongest face on.
    let glow = sheen
        .map(|a| {
            let a = wrap(a);
            (0.5 - a * 1.4, 0.22 * a.cos().max(0.0))
        })
        .filter(|(_, k)| *k > 0.002)
        .map(|(mid, k)| (mid, (k * 65536.0).round() as u32));
    const INV_022: f32 = 1.0 / 0.22;
    // Projective (u, v) at one screen coordinate (pxf, py), unclamped so affine span endpoints never skew slopes.
    let proj_uv_raw = |pxf: f32, py: f32| -> Option<(f32, f32)> {
        let den = inv[6] * pxf + inv[7] * py + inv[8];
        if den.abs() < 1e-9 {
            return None;
        }
        let k = 1.0 / den;
        let u = (inv[0] * pxf + inv[1] * py + inv[2]) * k;
        let v = (inv[3] * pxf + inv[4] * py + inv[5]) * k;
        Some((u, v))
    };
    // Exact per-pixel shade for the 1-2 px anti-aliased silhouette border on each row.
    let shade_edge = |pxf: f32, py: f32| -> Option<(u32, u32)> {
        let Some(l) = level else {
            return Some((plain_col, 255));
        };
        let (u, v) = proj_uv_raw(pxf, py)?;
        let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
        let ux = ((u * l.0 as f32 - 0.5) * 65536.0) as i32;
        let vy = ((v * l.1 as f32 - 0.5) * 65536.0) as i32;
        let (rgb, a) = sample_bilinear_q16(l, opaque, ux, vy);
        if a == 0 {
            return None;
        }
        let col = match glow {
            Some((mid, k_q16)) => shade_rgb(rgb, light_q8, k_q16, (u + 0.35 * v - 0.17 - mid) * INV_022),
            None => mul_px(rgb, light_q8),
        };
        Some((col, a))
    };
    let half = detail == Detail::Half;
    // The last row's inside, for a half-detail row to take over (y, first x, past the last x).
    let mut above: Option<(i32, i32, i32)> = None;
    let px = c.pixels_mut();
    for y in by0..by1 {
        let py = y as f32 + 0.5;
        // The row's span inside every edge (with its smooth half pixel), and its inside, at least a pixel past every edge:
        // there the picture covers the pixel whole and no edge is measured.
        let (mut xl, mut xr) = (bx0 as f32, bx1 as f32);
        let (mut il, mut ir) = (bx0 as f32, bx1 as f32);
        let mut empty = false;
        for &(nx, ny, cc, pad) in &lines {
            let rest = ny * py + cc + pad;
            if nx.abs() < 1e-6 {
                if rest < 0.0 {
                    empty = true;
                }
                if rest < 1.0 {
                    il = f32::MAX;
                }
                continue;
            }
            let at = -rest / nx;
            let inside = (1.0 - rest) / nx;
            if nx > 0.0 {
                xl = xl.max(at - 0.5);
                il = il.max(inside);
            } else {
                xr = xr.min(at + 0.5);
                ir = ir.min(inside);
            }
        }
        if empty || xr <= xl {
            continue;
        }
        let (xa, xb) = ((xl.floor() as i32).max(bx0), (xr.ceil() as i32).min(bx1));
        // Pixels whose middle lies in il..=ir.
        let (ia, ib) = if il <= ir { (((il - 0.5).ceil() as i32).max(xa), ((ir - 0.5).floor() as i32 + 1).min(xb)) } else { (xa, xa) };
        let (ia, ib) = if ib > ia { (ia, ib) } else { (xa, xa) };
        // Half detail: every other row takes the row above's inside where both are inside.
        let (ca, cb) = match above {
            Some((ay, aa, ab)) if half && ay == y - 1 && (y - by0) % 2 == 1 => (aa.max(ia), ab.min(ib)),
            _ => (0, 0),
        };
        if cb > ca {
            let (from, to) = ((y as usize - 1) * stride, y as usize * stride);
            px.copy_within(from + ca as usize..from + cb as usize, to + ca as usize);
        }
        above = Some((y, ia, ib));
        let row = &mut px[y as usize * stride..][..w as usize];

        // 1. Left anti-aliased edge: xa..ia (or xa..xb when there is no interior).
        let left_end = if ib > ia { ia } else { xb };
        for x in xa..left_end {
            let pxf = x as f32 + 0.5;
            let mut cover = 1.0f32;
            for &(nx, ny, cc, pad) in &lines {
                let d = nx * pxf + ny * py + cc + pad;
                if d < 1.0 {
                    cover = cover.min(d.max(0.0));
                }
            }
            if cover > 0.0 {
                if let Some((col, a)) = shade_edge(pxf, py) {
                    let ca = (cover * (a as f32 / 255.0) * 256.0) as u32;
                    let dst = &mut row[x as usize];
                    if ca >= 256 {
                        *dst = col;
                    } else if ca > 0 {
                        *dst = mix(*dst, col, ca);
                    }
                }
            }
        }

        // 2. Interior spans (ia..ib excluding the copied half-detail band ca..cb): affine 16-px spans, zero edge math.
        if ib > ia {
            let segs = if cb > ca { [(ia, ca), (cb, ib)] } else { [(ia, ib), (0, 0)] };
            for (sa, sb) in segs {
                if sb <= sa {
                    continue;
                }
                let Some(l) = level else {
                    row[sa as usize..sb as usize].fill(plain_col);
                    continue;
                };
                let (tw_q16, th_q16) = (l.0 as f32 * 65536.0, l.1 as f32 * 65536.0);
                let mut sx = sa;
                let sample_off = if half { 1.0f32 } else { 0.5f32 };
                let mut uv_start = proj_uv_raw(sx as f32 + sample_off, py);
                while sx < sb {
                    let ex = (sx + AFFINE_SPAN).min(sb);
                    let len = ex - sx;
                    let uv_end = proj_uv_raw(ex as f32 + sample_off, py);
                    if let (Some((u0, v0)), Some((u1, v1))) = (uv_start, uv_end) {
                        let inv_len = 1.0 / len as f32;
                        let (du, dv) = ((u1 - u0) * inv_len, (v1 - v0) * inv_len);
                        let mut ux = ((u0 * l.0 as f32 - 0.5) * 65536.0) as i32;
                        let mut vy = ((v0 * l.1 as f32 - 0.5) * 65536.0) as i32;
                        let dux = (du * tw_q16) as i32;
                        let dvy = (dv * th_q16) as i32;
                        // Skip sheen evaluation for the entire 16-px span when both endpoints lie outside |t| < 2.6 on the same side.
                        let span_sheen = glow.and_then(|(mid, k_q16)| {
                            let t0 = (u0 + 0.35 * v0 - 0.17 - mid) * INV_022;
                            let t1 = (u1 + 0.35 * v1 - 0.17 - mid) * INV_022;
                            if (t0 >= 2.6 && t1 >= 2.6) || (t0 <= -2.6 && t1 <= -2.6) {
                                None
                            } else {
                                Some((k_q16, t0, (t1 - t0) * inv_len))
                            }
                        });
                        // A span that stays inside the picture and its solid rows, as nearly all do: no pixel is held to
                        // the picture's edge or asked for its cover. The same pixels as below.
                        let steps = if half { (len - 1) / 2 * 2 } else { len - 1 };
                        let ends = |a: i32, d: i32| { let b = a.wrapping_add(d.wrapping_mul(steps)); (a.min(b), a.max(b)) };
                        let ((x_lo, x_hi), (y_lo, y_hi)) = (ends(ux, dux), ends(vy, dvy));
                        let plain = if half {
                            x_lo >= -0x8000 && (x_hi + 0x8000) >> 16 < l.0 && y_lo >= -0x8000 && (y_lo + 0x8000) >> 16 >= solid.0 && (y_hi + 0x8000) >> 16 < solid.1.min(l.1)
                        } else {
                            x_lo >= 0 && (x_hi >> 16) + 1 < l.0 && y_lo >= 0 && y_lo >> 16 >= solid.0 && (y_hi >> 16) + 1 < solid.1.min(l.1)
                        };
                        if plain {
                            let out = &mut row[sx as usize..ex as usize];
                            match (half, span_sheen) {
                                (true, None) => span_nearest(out, l, (ux, vy), (dux, dvy), |p| mul_px(p, light_q8)),
                                (true, Some((k_q16, t, dt))) => {
                                    let mut t = t;
                                    span_nearest(out, l, (ux, vy), (dux, dvy), |p| {
                                        let col = shade_rgb(p, light_q8, k_q16, t);
                                        t += dt * 2.0;
                                        col
                                    })
                                }
                                (false, None) => span_bilinear(out, l, (ux, vy), (dux, dvy), |p| mul_px(p, light_q8)),
                                (false, Some((k_q16, t, dt))) => {
                                    let mut t = t;
                                    span_bilinear(out, l, (ux, vy), (dux, dvy), |p| {
                                        let col = shade_rgb(p, light_q8, k_q16, t);
                                        t += dt;
                                        col
                                    })
                                }
                            }
                        } else if half {
                            let (dux2, dvy2) = (dux.wrapping_mul(2), dvy.wrapping_mul(2));
                            match span_sheen {
                                None => {
                                    let mut x = sx;
                                    while x < ex {
                                        let (rgb, a) = sample_nearest_q16(l, opaque, ux, vy);
                                        if a > 0 {
                                            let col = mul_px(rgb, light_q8);
                                            put_alpha(&mut row[x as usize], col, a);
                                            if x + 1 < ex {
                                                put_alpha(&mut row[(x + 1) as usize], col, a);
                                            }
                                        }
                                        ux = ux.wrapping_add(dux2);
                                        vy = vy.wrapping_add(dvy2);
                                        x += 2;
                                    }
                                }
                                Some((k_q16, mut t, dt)) => {
                                    let dt2 = dt * 2.0;
                                    let mut x = sx;
                                    while x < ex {
                                        let (rgb, a) = sample_nearest_q16(l, opaque, ux, vy);
                                        if a > 0 {
                                            let col = shade_rgb(rgb, light_q8, k_q16, t);
                                            put_alpha(&mut row[x as usize], col, a);
                                            if x + 1 < ex {
                                                put_alpha(&mut row[(x + 1) as usize], col, a);
                                            }
                                        }
                                        ux = ux.wrapping_add(dux2);
                                        vy = vy.wrapping_add(dvy2);
                                        t += dt2;
                                        x += 2;
                                    }
                                }
                            }
                        } else {
                            match span_sheen {
                                None => {
                                    for x in sx..ex {
                                        let (rgb, a) = sample_bilinear_q16(l, opaque, ux, vy);
                                        if a > 0 {
                                            let col = mul_px(rgb, light_q8);
                                            put_alpha(&mut row[x as usize], col, a);
                                        }
                                        ux = ux.wrapping_add(dux);
                                        vy = vy.wrapping_add(dvy);
                                    }
                                }
                                Some((k_q16, mut t, dt)) => {
                                    for x in sx..ex {
                                        let (rgb, a) = sample_bilinear_q16(l, opaque, ux, vy);
                                        if a > 0 {
                                            let col = shade_rgb(rgb, light_q8, k_q16, t);
                                            put_alpha(&mut row[x as usize], col, a);
                                        }
                                        ux = ux.wrapping_add(dux);
                                        vy = vy.wrapping_add(dvy);
                                        t += dt;
                                    }
                                }
                            }
                        }
                    }
                    uv_start = uv_end;
                    sx = ex;
                }
            }

            // 3. Right anti-aliased edge: ib..xb.
            for x in ib..xb {
                let pxf = x as f32 + 0.5;
                let mut cover = 1.0f32;
                for &(nx, ny, cc, pad) in &lines {
                    let d = nx * pxf + ny * py + cc + pad;
                    if d < 1.0 {
                        cover = cover.min(d.max(0.0));
                    }
                }
                if cover > 0.0 {
                    if let Some((col, a)) = shade_edge(pxf, py) {
                        let ca = (cover * (a as f32 / 255.0) * 256.0) as u32;
                        let dst = &mut row[x as usize];
                        if ca >= 256 {
                            *dst = col;
                        } else if ca > 0 {
                            *dst = mix(*dst, col, ca);
                        }
                    }
                }
            }
        }
    }
    Some((bx0, by0, bx1, by1))
}

/// The projective map from the unit square (u, v) to the quad's corners (Heckbert): x = (a u + b v + c) / (g u + h v + 1),
/// y = (d u + e v + f) / (g u + h v + 1), as a row-major 3x3 [a b c; d e f; g h 1].
fn square_to_quad(q: &[[f32; 3]; 4]) -> Option<[f64; 9]> {
    let p: [(f64, f64); 4] = std::array::from_fn(|k| (q[k][0] as f64, q[k][1] as f64));
    let ((x0, y0), (x1, y1), (x2, y2), (x3, y3)) = (p[0], p[1], p[2], p[3]);
    let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
    let (g, h) = if sx.abs() < 1e-9 && sy.abs() < 1e-9 {
        (0.0, 0.0)
    } else {
        let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
        let den = dx1 * dy2 - dx2 * dy1;
        if den.abs() < 1e-12 {
            return None;
        }
        ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den)
    };
    Some([x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0])
}

/// The inverse of a 3x3 (up to its scale, which a projective map ignores), as f32.
fn invert(m: [f64; 9]) -> Option<[f32; 9]> {
    let [a, b, c, d, e, f, g, h, i] = m;
    let adj = [e * i - f * h, c * h - b * i, b * f - c * e, f * g - d * i, a * i - c * g, c * d - a * f, d * h - e * g, b * g - a * h, a * e - b * d];
    let det = a * adj[0] + b * adj[3] + c * adj[6];
    if det.abs() < 1e-12 {
        return None;
    }
    Some(adj.map(|v| (v / det) as f32))
}

/// Where the box and its buttons (Front, Spine, Back) go on a `w` x `h` screen: (the box's room, the buttons). The
/// buttons are at least `touch` tall (a thumb's size where the panel's millimetres are known) and `label` plus some
/// paper wide. Under the box, side by side, on a screen about as tall as wide (the Duo's 4:3 lower panel); on a wide one
/// (16:9) in a column at its right, so the box keeps the whole height.
pub fn layout(w: i32, h: i32, touch: i32, label: i32) -> ((i32, i32, i32, i32), [(i32, i32, i32, i32); 3]) {
    let k = (h as f32 / 720.0).max(0.5);
    let px = |n: f32| (n * k) as i32;
    let bh = px(64.0).max(touch);
    let gap = px(18.0);
    if w * 3 > h * 4 + h / 4 {
        // Wide: a column at the right, in the middle of the height.
        let bw = (label + px(56.0)).max(px(190.0)).min(w / 4);
        let x = w - bw - px(40.0);
        let total = 3 * bh + 2 * gap;
        let y0 = (h - total) / 2;
        let buttons = std::array::from_fn(|i| (x, y0 + i as i32 * (bh + gap), bw, bh));
        let room = (px(32.0), px(24.0), (x - px(32.0) - px(32.0)).max(1), h - 2 * px(24.0));
        return (room, buttons);
    }
    let bw = (label + px(56.0)).max(px(170.0)).min((w - 4 * gap) / 3);
    let total = 3 * bw + 2 * gap;
    let x0 = (w - total) / 2;
    let y = h - bh - px(28.0);
    let buttons = std::array::from_fn(|i| (x0 + i as i32 * (bw + gap), y, bw, bh));
    let room = (px(32.0), px(24.0), w - 2 * px(32.0), (y - px(20.0) - px(24.0)).max(1));
    (room, buttons)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::Phase;

    const W: f32 = 1280.0;
    const H: f32 = 960.0;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    /// A drag from `x0` to `x1` across the middle in `steps` moves of 16 ms, lifted `lift_ms` after the last move.
    fn drag(s: &mut Spin, t0: Instant, x0: f32, x1: f32, steps: u64, lift_ms: u64) -> Instant {
        s.touch(Phase::Down, (x0, H / 2.0), (W, H), t0);
        for i in 1..=steps {
            let x = x0 + (x1 - x0) * i as f32 / steps as f32;
            s.touch(Phase::Move, (x, H / 2.0), (W, H), at(t0, 16 * i));
        }
        let up = at(t0, 16 * steps + lift_ms);
        s.touch(Phase::Up, (x1, H / 2.0), (W, H), up);
        up
    }

    /// Runs the box on at 60 Hz until it rests (or `max_ms`); when it rested.
    fn run(s: &mut Spin, from: Instant, max_ms: u64) -> Option<u64> {
        for ms in (0..=max_ms).step_by(16) {
            if !s.tick(at(from, ms)) {
                return Some(ms);
            }
        }
        None
    }

    #[test]
    fn a_drag_turns_the_box_with_the_finger_and_a_slow_lift_keeps_it_there() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        // 15 % of the width at the drag's rate: a third of a half turn (60 degrees), clear of any side.
        let up = drag(&mut s, t0, 400.0, 400.0 + 0.15 * W, 10, 300);
        let want = 0.15 / DRAG_HALF_TURN * PI;
        assert!((s.yaw() - want).abs() < 1e-3, "yaw {} want {want}", s.yaw());
        assert!(!s.dragging());
        // Lifted after the finger had stopped: no flick; not near a side: it stays where the finger left it.
        assert!(!s.moving(), "a slow lift leaves nothing turning");
        run(&mut s, up, 2000).expect("at rest");
        assert!((s.yaw() - want).abs() < 1e-3, "rests where it was left: {}", s.yaw());
        // Right turns toward the spine, left back again.
        let mut l = Spin::default();
        drag(&mut l, t0, 800.0, 700.0, 5, 300);
        assert!(l.yaw() < 0.0);
    }

    #[test]
    fn a_flick_keeps_turning_slows_down_and_comes_to_rest_on_a_side() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        let up = drag(&mut s, t0, 200.0, 330.0, 6, 0);
        let lifted = s.yaw();
        assert!(s.moving(), "a flick goes on after the lift");
        let rested = run(&mut s, up, 5000).expect("the flick comes to rest");
        assert!(rested < 3000, "rests within 3 s, took {rested} ms");
        assert!(s.yaw() > lifted + 0.5, "it turned on after the lift: {lifted} -> {}", s.yaw());
        assert!(!s.moving() && s.wake(at(up, rested + 16)).is_none(), "at rest it asks for no frames");
        // Where it rests: on a side when it stopped close to one, else where it stopped; never between frames.
        let q = s.yaw() / FRAC_PI_2;
        let off = (q - q.round()).abs() * FRAC_PI_2;
        assert!(off < 1e-3 || off > DETENT * 0.9, "rests on a side or clearly between: {}", s.degrees());
    }

    #[test]
    fn it_asks_for_frames_only_while_it_moves() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        assert!(s.wake(t0).is_none(), "a box nobody touched sleeps");
        s.touch(Phase::Down, (500.0, 400.0), (W, H), t0);
        assert!(s.wake(t0).is_some_and(|w| w > at(t0, 2000)), "a still finger asks only for the stale check");
        s.touch(Phase::Move, (560.0, 400.0), (W, H), at(t0, 16));
        s.touch(Phase::Up, (560.0, 400.0), (W, H), at(t0, 20));
        assert!(s.wake(at(t0, 20)).is_some_and(|w| w <= at(t0, 40)), "a flick wants the next refresh");
        let rested = run(&mut s, at(t0, 20), 5000).unwrap();
        assert!(s.wake(at(t0, 20 + rested)).is_none());
    }

    #[test]
    fn a_cancelled_touch_holds_no_drag_no_tap_and_no_flick() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        s.touch(Phase::Down, (300.0, 300.0), (W, H), t0);
        s.touch(Phase::Move, (500.0, 520.0), (W, H), at(t0, 16));
        assert!(s.dragging() && s.pitch() > 0.0);
        let yaw = s.yaw();
        s.cancel(at(t0, 20));
        assert!(!s.dragging(), "cancel ends the drag");
        assert!(s.touch(Phase::Up, (500.0, 520.0), (W, H), at(t0, 30)).is_none(), "the lift after a cancel is no tap");
        run(&mut s, at(t0, 30), 2000).unwrap();
        assert!((s.yaw() - yaw).abs() < 1e-4 || (s.yaw() / FRAC_PI_2 - (s.yaw() / FRAC_PI_2).round()).abs() < 1e-3, "no flick after a cancel");
        assert_eq!(s.pitch(), 0.0, "the tilt comes back level");
        // The next touch starts afresh.
        drag(&mut s, at(t0, 100), 400.0, 400.0, 1, 10);
        assert!(!s.dragging());
    }

    #[test]
    fn a_new_game_stands_front_on_and_an_old_finger_turns_it_no_more() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        s.show(Some(1));
        s.touch(Phase::Down, (300.0, 400.0), (W, H), t0);
        s.touch(Phase::Move, (700.0, 500.0), (W, H), at(t0, 16));
        assert!(s.yaw() > 1.0);
        s.show(Some(2));
        assert_eq!((s.yaw(), s.pitch(), s.dragging(), s.moving()), (0.0, 0.0, false, false), "front on, level, still");
        s.touch(Phase::Move, (900.0, 500.0), (W, H), at(t0, 32));
        assert_eq!(s.yaw(), 0.0, "the old drag turns the new box no more");
        assert!(s.touch(Phase::Up, (900.0, 500.0), (W, H), at(t0, 40)).is_none());
        s.show(Some(2));
        drag(&mut s, at(t0, 100), 300.0, 400.0, 3, 200);
        assert!(s.yaw() > 0.0, "a new touch turns it");
        s.show(Some(2));
        assert!(s.yaw() > 0.0, "the same game keeps its turn");
    }

    #[test]
    fn a_double_tap_and_the_buttons_turn_it_smoothly_the_short_way() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        s.set(2.5, 0.0);
        let tap = |s: &mut Spin, ms: u64| {
            s.touch(Phase::Down, (640.0, 400.0), (W, H), at(t0, ms));
            s.touch(Phase::Up, (642.0, 401.0), (W, H), at(t0, ms + 60))
        };
        assert_eq!(tap(&mut s, 0).map(|t| t.double), Some(false));
        assert_eq!(tap(&mut s, 200).map(|t| t.double), Some(true));
        s.turn_to(Side::Front, at(t0, 260));
        let mid = { let mut m = s.clone(); m.tick(at(t0, 360)); m.yaw() };
        assert!(mid > 0.0 && mid < 2.5, "half way it is between: {mid}");
        run(&mut s, at(t0, 260), 2000).unwrap();
        assert!(s.yaw().abs() < 1e-4 || (s.yaw() - TAU).abs() < 1e-4, "front: {}", s.yaw());
        // From a little past the back, the back is the short way.
        s.set(PI + 0.4, 0.0);
        s.turn_to(Side::Back, t0);
        run(&mut s, t0, 2000).unwrap();
        assert!((s.yaw() - PI).abs() < 1e-4);
        s.turn_to(Side::Spine, t0);
        run(&mut s, t0, 2000).unwrap();
        assert!((s.yaw() - FRAC_PI_2).abs() < 1e-4);
        assert_eq!(s.nearest(), Side::Spine);
    }

    #[test]
    fn a_drag_down_tips_the_top_toward_you_within_its_limit() {
        let mut s = Spin::default();
        let t0 = Instant::now();
        s.touch(Phase::Down, (640.0, 100.0), (W, H), t0);
        s.touch(Phase::Move, (640.0, 900.0), (W, H), at(t0, 16));
        assert!(s.pitch() > 0.0 && s.pitch() <= PITCH_MAX);
        s.touch(Phase::Move, (640.0, -2000.0), (W, H), at(t0, 32));
        assert!(s.pitch() < 0.0 && s.pitch() >= -PITCH_MAX);
    }

    fn tex(color: u32) -> Tex {
        Tex::plain(color)
    }

    fn faces() -> Faces {
        Faces { front: tex(0xd02020), spine: tex(0x20c020), back: tex(0x2040e0), edge: 0x808080, size: (135.0, 190.0, 14.0) }
    }

    /// The share of the canvas's pixels nearest to each of red, green and blue (the sides' colours, lit or shaded).
    fn shares(px: &[u32]) -> (f32, f32, f32) {
        let n = px.len() as f32;
        let mut s = (0.0, 0.0, 0.0);
        for p in px {
            let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
            if r > 2 * g && r > 2 * b { s.0 += 1.0 }
            if g > 2 * r && g > 2 * b { s.1 += 1.0 }
            if b > 2 * r && b > 2 * g { s.2 += 1.0 }
        }
        (s.0 / n, s.1 / n, s.2 / n)
    }

    fn render(yaw: f32, pitch: f32) -> Vec<u32> {
        let (w, h) = (640, 480);
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w as u32, h as u32);
        paint(&mut c, &faces(), (0, 0, w, h), yaw, pitch);
        px
    }

    #[test]
    fn the_box_shows_its_front_spine_and_back_as_it_turns() {
        let front = shares(&render(0.0, 0.0));
        assert!(front.0 > 0.2 && front.1 == 0.0 && front.2 == 0.0, "front on: the front only {front:?}");
        let slant = shares(&render(PI / 4.0, 0.0));
        assert!(slant.0 > 0.05 && slant.1 > 0.005 && slant.2 == 0.0, "at 45 degrees: front and spine {slant:?}");
        let spine = shares(&render(FRAC_PI_2, 0.0));
        assert!(spine.1 > 0.02 && spine.0 < 0.01 && spine.2 < 0.01, "at 90 degrees: the spine {spine:?}");
        let back = shares(&render(PI, 0.0));
        assert!(back.2 > 0.2 && back.0 == 0.0 && back.1 == 0.0, "at 180 degrees: the back only {back:?}");
        // As large at every turn: no zooming as it turns.
        assert!((front.0 - back.2).abs() < 0.01);
    }

    #[test]
    fn a_tilt_shows_the_top_and_the_box_stays_in_its_room() {
        let level = render(0.0, 0.0);
        let tipped = render(0.0, PITCH_MAX);
        let grey = |px: &[u32]| px.iter().filter(|p| { let (r, g, b) = ((*p >> 16) & 0xff, (*p >> 8) & 0xff, *p & 0xff); r > 30 && r.abs_diff(g) < 12 && g.abs_diff(b) < 12 }).count();
        assert_eq!(grey(&level), 0, "level and front on: no top in view");
        assert!(grey(&tipped) > 200, "tipped: its top in view");
        // Never past the room, at any turn and tilt: the canvas's outer frame stays clear.
        for deg in (0..360).step_by(15) {
            for p in [-PITCH_MAX, 0.0, PITCH_MAX] {
                let px = render((deg as f32).to_radians(), p);
                let (w, h) = (640usize, 480usize);
                let edge = (0..w).any(|x| px[x] != 0 || px[(h - 1) * w + x] != 0) || (0..h).any(|y| px[y * w] != 0 || px[y * w + w - 1] != 0);
                assert!(!edge, "{deg} degrees, tilt {p}: the box reaches the edge");
            }
        }
    }

    #[test]
    fn a_panel_painted_at_half_size_shows_the_same_box_natively() {
        let (w, h) = (320u32, 240u32);
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::screen(&mut px, (w, h), 2);
        let r = paint(&mut c, &faces(), (0, 0, 640, 480), 0.0, 0.0);
        let full = render(0.0, 0.0);
        // The same share of the screen is the front, and the rectangle is in design pixels.
        assert!((shares(&px).0 - shares(&full).0).abs() < 0.02, "{:?} vs {:?}", shares(&px), shares(&full));
        assert!(r.2 > 160 && r.2 < 640 && r.0 + r.2 <= 640, "{r:?}");
    }

    #[test]
    fn sides_meet_without_a_seam_and_the_outline_is_smooth() {
        // At 45 degrees front and spine meet along an upright line: no pixel there is darker than both sides around it.
        let px = render(PI / 4.0, 0.0);
        let (w, h) = (640usize, 480usize);
        let y = h / 2;
        let row = &px[y * w..(y + 1) * w];
        let lum = |p: u32| ((p >> 16) & 0xff) + ((p >> 8) & 0xff) + (p & 0xff);
        let inside: Vec<usize> = (0..w).filter(|&x| row[x] != 0).collect();
        let (a, b) = (inside[0], *inside.last().unwrap());
        for x in a + 2..b - 2 {
            let (l, m) = (lum(row[x - 2]).min(lum(row[x + 2])), lum(row[x]));
            assert!(m + 24 >= l, "a dark seam at x={x}: {m} between {l}");
        }
        // The outline is smooth: its left edge has a pixel between the background and the side.
        let front = render(0.1, 0.0);
        let row = &front[y * w..(y + 1) * w];
        let first = (0..w).find(|&x| row[x] != 0).unwrap();
        let full = lum(row[first + 3]);
        assert!(lum(row[first]) < full, "a smooth outline pixel at the box's edge");
    }

    #[test]
    fn half_detail_while_it_moves_looks_as_the_whole_box_with_the_same_smooth_outline() {
        assert!(coarse_while_moving(1024, 768) && coarse_while_moving(720, 720) && coarse_while_moving(1920, 1080));
        assert!(!coarse_while_moving(640, 480), "the H700's panel paints every pixel");
        // A front with fine stripes and a sloping line: the worst case for one picture pixel per four screen pixels.
        let (tw, th) = (120, 170);
        let front = Tex::solid(tw, th, (0..tw * th).map(|i| { let (x, y) = (i % tw, i / tw); if (x / 12 + y / 12) % 2 == 0 { 0xc04030 } else { 0xf0e0b0 } }).collect());
        let f = Faces { front, spine: tex(0x20c020), back: tex(0x2040e0), edge: 0x808080, size: (135.0, 190.0, 14.0) };
        let (w, h) = (1024, 768);
        let shot = |detail: Detail| {
            let mut px = vec![0u32; (w * h) as usize];
            let mut c = Canvas::new(&mut px, w as u32, h as u32);
            paint_at(&mut c, &f, (0, 0, w, h), 0.5, 0.1, detail);
            px
        };
        let (full, half) = (shot(Detail::Full), shot(Detail::Half));
        let lum = |p: u32| (((p >> 16) & 0xff) + ((p >> 8) & 0xff) + (p & 0xff)) as i32;
        let painted = full.iter().filter(|p| **p != 0).count();
        let off = full.iter().zip(&half).filter(|(a, b)| (lum(**a) - lum(**b)).abs() > 90).count();
        assert!((off as f32) < painted as f32 * 0.08, "half detail is the same picture: {off} of {painted} pixels far off");
        assert_ne!(full, half, "half detail maps fewer picture pixels");
        // The outline is the whole box's, pixel for pixel: the same pixels painted and none more.
        let covered = |px: &[u32]| px.iter().map(|p| *p != 0).collect::<Vec<_>>();
        assert_eq!(covered(&full), covered(&half), "the same outline");
        for y in (0..h as usize).step_by(7) {
            let row = |px: &[u32]| px[y * w as usize..(y + 1) * w as usize].iter().position(|p| *p != 0);
            if let (Some(a), Some(b)) = (row(&full), row(&half)) {
                assert_eq!(full[y * w as usize + a], half[y * w as usize + b], "row {y}: the smooth edge pixel is the whole box's");
            }
        }
    }

    #[test]
    fn a_picture_on_a_side_reads_the_right_way_round() {
        // The front: red on its left half, green on its right; the back: blue on its left half, white on its right, as
        // each is seen from outside.
        let (tw, th) = (40, 60);
        let half = |l: u32, r: u32| Tex::solid(tw, th, (0..tw * th).map(|i| if i % tw < tw / 2 { l } else { r }).collect());
        let f = Faces { front: half(0xff0000, 0x00ff00), spine: tex(0x404040), back: half(0x0000ff, 0xffffff), edge: 0x808080, size: (135.0, 190.0, 14.0) };
        let (w, h) = (640, 480);
        let shot = |yaw: f32| {
            let mut px = vec![0u32; (w * h) as usize];
            let mut c = Canvas::new(&mut px, w as u32, h as u32);
            paint(&mut c, &f, (0, 0, w, h), yaw, 0.0);
            px
        };
        let px = shot(0.0);
        let row = &px[(h / 2 * w) as usize..((h / 2 + 1) * w) as usize];
        let xs: Vec<usize> = (0..w as usize).filter(|&x| row[x] != 0).collect();
        let (l, r) = (row[xs[4]], row[xs[xs.len() - 5]]);
        assert!(l >> 16 & 0xff > 150 && r >> 8 & 0xff > 150, "front: red left, green right");
        let px = shot(PI);
        let row = &px[(h / 2 * w) as usize..((h / 2 + 1) * w) as usize];
        let xs: Vec<usize> = (0..w as usize).filter(|&x| row[x] != 0).collect();
        let (l, r) = (row[xs[4]], row[xs[xs.len() - 5]]);
        assert!(l & 0xff > 150 && l >> 16 & 0xff < 100, "back: blue on the left as seen, not mirrored");
        assert!(r >> 16 & 0xff > 150 && r >> 8 & 0xff > 150, "back: white on the right");
    }

    #[test]
    fn the_buttons_sit_apart_inside_the_screen_beside_the_room() {
        for (w, h) in [(1280, 960), (1920, 1080), (1024, 768), (720, 720), (640, 480), (1240, 1080)] {
            let (r, b) = layout(w, h, 80, 120);
            for (x, y, bw, bh) in b {
                assert!(x >= 0 && y >= 0 && x + bw <= w && y + bh <= h && bh >= 80, "{w}x{h}: {b:?}");
                let clear = x >= r.0 + r.2 || y >= r.1 + r.3;
                assert!(clear, "{w}x{h}: a button {:?} in the box's room {r:?}", (x, y, bw, bh));
            }
            let row = b[0].1 == b[1].1;
            if row {
                assert!(b[0].0 + b[0].2 < b[1].0 && b[1].0 + b[1].2 < b[2].0, "{w}x{h}: apart {b:?}");
            } else {
                assert!(b[0].1 + b[0].3 < b[1].1 && b[1].1 + b[1].3 < b[2].1, "{w}x{h}: apart {b:?}");
            }
            assert_eq!(row, w * 3 <= h * 4 + h / 4, "{w}x{h}: a row under the box on a squarer screen, a column on a wide one");
            assert!(r.3 > h / 2 && r.2 > w / 2, "{w}x{h}: the room is most of the screen {r:?}");
        }
    }

    #[test]
    fn settle_never_snaps_to_the_opening_edge_and_surface_loss_stops_spin() {
        let t0 = Instant::now();
        // Near the unprinted opening edge (-90 deg / +270 deg): settling must leave the angle untouched, never snap to -90 deg.
        for start in [-FRAC_PI_2 - 0.14, -FRAC_PI_2 + 0.14, 3.0 * FRAC_PI_2 - 0.12, 3.0 * FRAC_PI_2 + 0.12] {
            let mut s = Spin::default();
            s.set(start, 0.0);
            s.cancel(t0);
            assert!(!s.moving(), "angle {:.1} deg near opening edge must not start a settle glide", start.to_degrees());
            assert!((s.yaw() - start).abs() < 1e-5, "angle {:.1} deg snapped to {:.1} deg", start.to_degrees(), s.yaw().to_degrees());
        }
        // Printed sides (Front 0, Spine +90, Back 180) still snap cleanly within DETENT.
        for (start, want) in [(0.15, 0.0), (FRAC_PI_2 - 0.15, FRAC_PI_2), (PI + 0.15, PI), (TAU - 0.15, TAU)] {
            let mut s = Spin::default();
            s.set(start, 0.0);
            s.cancel(t0);
            let mut now = t0;
            for _ in 0..120 {
                now = at(now, 16);
                if !s.tick(now) {
                    break;
                }
            }
            assert!((s.yaw() - want).abs() < 1e-3, "printed side {:.1} deg did not settle to {:.1} deg (got {:.1})", start.to_degrees(), want.to_degrees(), s.yaw().to_degrees());
        }
        // Surface loss mid-flick immediately halts motion and cancels 60 Hz wakeups.
        let mut flick = Spin::default();
        flick.touch(Phase::Down, (200.0, 400.0), (W, H), t0);
        flick.touch(Phase::Move, (700.0, 450.0), (W, H), at(t0, 20));
        flick.touch(Phase::Up, (700.0, 450.0), (W, H), at(t0, 25));
        assert!(flick.moving() && flick.wake(at(t0, 30)).is_some(), "flick is active before surface loss");
        flick.stop_for_surface_loss();
        assert!(!flick.moving() && !flick.dragging() && flick.wake(at(t0, 30)).is_none(), "surface loss halts spin and wakeups");
    }

    /// Reference float renderer (per-pixel `1/den` + float `sample` + `expf`) used to guard the fast integer/affine path.
    fn paint_reference_full(c: &mut Canvas, faces: &Faces, room: (i32, i32, i32, i32), yaw: f32, pitch: f32) {
        let (pts, _) = project_with_extent(faces.size, fit_extent(faces.size), room, yaw, pitch);
        let mut seen = [false; 6];
        let mut quads = [[[0.0f32; 3]; 4]; 6];
        for (i, (_, cs)) in SIDES.iter().enumerate() {
            let q: [[f32; 3]; 4] = std::array::from_fn(|k| pts[corner(cs[k])]);
            quads[i] = q;
            let area: f32 = (0..4).map(|k| { let (a, b) = (q[k], q[(k + 1) % 4]); a[0] * b[1] - b[0] * a[1] }).sum();
            seen[i] = area > 0.5;
        }
        let lights = side_light(yaw, pitch);
        let stride = c.stride().max(1);
        let (w, h) = (stride as i32, (c.pixels().len() / stride) as i32);
        for i in 0..6 {
            if !seen[i] {
                continue;
            }
            let cs = SIDES[i].1;
            let inner: [bool; 4] = std::array::from_fn(|k| {
                let (a, b) = (corner(cs[k]), corner(cs[(k + 1) % 4]));
                (0..6).any(|j| j != i && seen[j] && (0..4).any(|m| corner(SIDES[j].1[m]) == b && corner(SIDES[j].1[(m + 1) % 4]) == a))
            });
            let part = SIDES[i].0;
            let tex = match part {
                Part::Front => Some(&faces.front),
                Part::Back => Some(&faces.back),
                Part::Spine => Some(&faces.spine),
                Part::Plain => None,
            };
            let sheen = match part {
                Part::Front => Some(yaw),
                Part::Back => Some(yaw - PI),
                _ => None,
            };
            let q = &quads[i];
            let minx = q.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
            let maxx = q.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
            let miny = q.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
            let maxy = q.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
            let (bx0, bx1) = (((minx - 1.0).floor() as i32).max(0), ((maxx + 1.0).ceil() as i32).min(w));
            let (by0, by1) = (((miny - 1.0).floor() as i32).max(0), ((maxy + 1.0).ceil() as i32).min(h));
            let lines: [(f32, f32, f32, f32); 4] = std::array::from_fn(|k| {
                let (a, b) = (q[k], q[(k + 1) % 4]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                let (nx, ny) = (-dy / len, dx / len);
                (nx, ny, -(nx * a[0] + ny * a[1]), if inner[k] { 1.0 } else { 0.5 })
            });
            let Some(inv) = square_to_quad(q).and_then(invert) else { continue };
            let area = {
                let s: f32 = (0..4).map(|k| { let (a, b) = (q[k], q[(k + 1) % 4]); a[0] * b[1] - b[0] * a[1] }).sum();
                (s / 2.0).abs().max(1.0)
            };
            let level = tex.map(|t| t.level(((t.w * t.h) as f32 / area).sqrt()));
            let opaque = tex.is_none_or(|t| t.opaque);
            let (er, eg, eb) = (((faces.edge >> 16) & 0xff) as f32, ((faces.edge >> 8) & 0xff) as f32, (faces.edge & 0xff) as f32);
            let glow = sheen.map(|a| { let a = wrap(a); (0.5 - a * 1.4, 0.22 * a.cos().max(0.0)) }).filter(|(_, k)| *k > 0.002);
            let light = lights[i];
            let px = c.pixels_mut();
            for y in by0..by1 {
                let py = y as f32 + 0.5;
                for x in bx0..bx1 {
                    let pxf = x as f32 + 0.5;
                    let mut cover = 1.0f32;
                    for &(nx, ny, cc, pad) in &lines {
                        let d = nx * pxf + ny * py + cc + pad;
                        if d < 1.0 { cover = cover.min(d.max(0.0)); }
                    }
                    if cover <= 0.0 { continue; }
                    let den = inv[6] * pxf + inv[7] * py + inv[8];
                    if den.abs() < 1e-9 { continue; }
                    let k = 1.0 / den;
                    let u = ((inv[0] * pxf + inv[1] * py + inv[2]) * k).clamp(0.0, 1.0);
                    let v = ((inv[3] * pxf + inv[4] * py + inv[5]) * k).clamp(0.0, 1.0);
                    let (mut r, mut g, mut b, a) = match level {
                        Some(l) => sample(l, opaque, u, v),
                        None => (er, eg, eb, 1.0),
                    };
                    if a <= 0.0 { continue; }
                    r *= light;
                    g *= light;
                    b *= light;
                    if let Some((mid, gk)) = glow {
                        let t = (u + 0.35 * v - 0.17 - mid) / 0.22;
                        if t.abs() < 2.6 {
                            let s = gk * (-t * t).exp();
                            r += (255.0 - r) * s;
                            g += (255.0 - g) * s;
                            b += (255.0 - b) * s;
                        }
                    }
                    let col = ((r.clamp(0.0, 255.0) as u32) << 16) | ((g.clamp(0.0, 255.0) as u32) << 8) | b.clamp(0.0, 255.0) as u32;
                    let total = cover * a;
                    let dst = &mut px[y as usize * stride + x as usize];
                    *dst = if total >= 0.999 { col } else { mix(*dst, col, (total * 256.0) as u32) };
                }
            }
        }
    }

    #[test]
    fn fast_affine_swar_exp_lut_matches_exact_float_reference_within_two_steps() {
        // Check EXP_LUT accuracy directly across its domain.
        for i in 0..EXP_LUT_LEN {
            let t2 = i as f32 * (2.6 * 2.6) / (EXP_LUT_LEN - 1) as f32;
            let got = EXP_LUT[i] as f32 / 32768.0;
            let want = (-t2).exp();
            assert!((got - want).abs() < 2e-4, "EXP_LUT[{i}]={got} vs exp(-{t2})={want}");
        }
        // Build a smooth gradient front with transparent rounded corners (testing opaque-4-texel fastpath + alpha corners),
        // gradient spine, and solid back.
        let (tw, th) = (136i32, 192i32);
        let front_px: Vec<u32> = (0..th).flat_map(|y| {
            (0..tw).map(move |x| {
                let corner = (x < 6 || x >= tw - 6) && (y < 6 || y >= th - 6);
                let a = if corner { 0x60u32 } else { 0xffu32 };
                let r = (x * 255 / tw) as u32;
                let g = (y * 255 / th) as u32;
                let b = ((x + y) * 127 / (tw + th)) as u32;
                (a << 24) | (r << 16) | (g << 8) | b
            })
        }).collect();
        let spine_px: Vec<u32> = (0..th).flat_map(|y| (0..24i32).map(move |x| 0xff00_0000 | (((x * 10) as u32) << 16) | (((y * 255 / th) as u32) << 8) | 0x55)).collect();
        let back_px: Vec<u32> = (0..th).flat_map(|y| (0..tw).map(move |x| (((255 - x * 255 / tw) as u32) << 16) | (((y * 255 / th) as u32) << 8) | 0x90)).collect();
        let faces = Faces {
            front: Tex::new(tw, th, front_px),
            spine: Tex::new(24, th, spine_px),
            back: Tex::solid(tw, th, back_px),
            edge: 0x3a322c,
            size: (135.0, 190.0, 16.0),
        };
        assert!(!faces.front.opaque, "front exercises transparent rounded corners with opaque interior fastpath");
        let (w, h) = (640, 480);
        let room = (40, 20, 560, 440);
        for deg in [0.0f32, 28.0, 90.0, 180.0] {
            let yaw = deg.to_radians();
            let pitch = if deg == 28.0 { 0.12 } else { 0.0 };
            let mut fast_px = vec![0x1c1816u32; (w * h) as usize];
            let mut ref_px = vec![0x1c1816u32; (w * h) as usize];
            let fast_rect = paint_at(&mut Canvas::new(&mut fast_px, w as u32, h as u32), &faces, room, yaw, pitch, Detail::Full);
            paint_reference_full(&mut Canvas::new(&mut ref_px, w as u32, h as u32), &faces, room, yaw, pitch);
            let mut max_diff = 0i32;
            let mut sq_err = 0f64;
            for (i, (&a, &b)) in fast_px.iter().zip(&ref_px).enumerate() {
                for shift in [16, 8, 0] {
                    let d = (((a >> shift) & 0xff) as i32 - ((b >> shift) & 0xff) as i32).abs();
                    max_diff = max_diff.max(d);
                    sq_err += (d * d) as f64;
                    assert!(d <= 2, "yaw={deg} px ({}, {}) ch shift {shift}: fast={a:#08x} ref={b:#08x} diff={d}", i % w as usize, i / w as usize);
                }
            }
            // Nothing painted outside fast_rect (guarantees partial-rect-restore leaves zero ghost pixels).
            let (rx0, ry0, rw, rh) = fast_rect;
            for y in 0..h {
                for x in 0..w {
                    if x < rx0 || x >= rx0 + rw || y < ry0 || y >= ry0 + rh {
                        assert_eq!(fast_px[(y * w + x) as usize], 0x1c1816, "yaw={deg}: pixel outside returned rect {fast_rect:?} at ({x},{y})");
                    }
                }
            }
            let rmse = (sq_err / (w as f64 * h as f64 * 3.0)).sqrt();
            assert!(rmse < 0.5, "yaw={deg}: rmse={rmse:.3} max_diff={max_diff}");
        }
    }

    /// The quick loops for a span inside its picture read what the samplers with their limits and covers read, for spans
    /// of every length, forward, backward and slanted, up to the picture's last pixel.
    #[test]
    fn the_quick_span_loops_read_what_the_samplers_read() {
        let (w, h) = (41i32, 29i32);
        let px: Vec<u32> = (0..(w * h) as u32).map(|i| 0xff00_0000 | i.wrapping_mul(0x9e37_79b1) >> 8).collect();
        let l = (w, h, &px[..]);
        let mut seed = 7u32;
        let mut upto = |n: i32| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); ((seed >> 8) % n as u32) as i32 };
        for round in 0..20_000 {
            let len = 1 + round % AFFINE_SPAN;
            for half in [true, false] {
                // Both ends within what `fill_side` lets through: half a pixel past the edge for the nearest pixel, the
                // last pixel but one for the four around a point.
                let (low, wide, high) = if half { (-0x8000, w << 16, h << 16) } else { (0, (w - 1) << 16, (h - 1) << 16) };
                let steps = if half { (len - 1) / 2 * 2 } else { len - 1 };
                let (a, b) = ((low + upto(wide), low + upto(high)), (low + upto(wide), low + upto(high)));
                let d = if steps == 0 { (0, 0) } else { ((b.0 - a.0) / steps, (b.1 - a.1) / steps) };
                let (mut quick, mut plain) = (vec![0u32; len as usize], vec![0u32; len as usize]);
                let shade = |p: u32| mul_px(p, 200);
                if half { span_nearest(&mut quick, l, a, d, shade) } else { span_bilinear(&mut quick, l, a, d, shade) }
                for (x, dst) in plain.iter_mut().enumerate() {
                    let x = if half { x as i32 / 2 * 2 } else { x as i32 };
                    let (u, v) = (a.0 + d.0 * x, a.1 + d.1 * x);
                    let (rgb, cover) = if half { sample_nearest_q16(l, false, u, v) } else { sample_bilinear_q16(l, false, u, v) };
                    put_alpha(dst, shade(rgb), cover);
                }
                assert_eq!(quick, plain, "round {round}, half {half}: from {a:?} by {d:?}");
            }
        }
    }
}
