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
        Tex { w, h, px, opaque, smaller }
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
        let want = if texels > 3.0 { 2 } else if texels > 1.5 { 1 } else { 0 };
        match want.min(self.smaller.len()) {
            0 => (self.w, self.h, &self.px),
            n => {
                let (w, h, px) = &self.smaller[n - 1];
                (*w, *h, px)
            }
        }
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

/// The box's corners on screen and how far each is, for `yaw` and `pitch`, fitted into `room` (x, y, w, h) so that it
/// stays inside at every turn and tilt (no zooming as it turns).
fn project(size: (f32, f32, f32), room: (i32, i32, i32, i32), yaw: f32, pitch: f32) -> ([[f32; 3]; 8], f32) {
    let dims = dims(size);
    let (rx, ry, rw, rh) = room;
    let s = fit(size, room);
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

/// Screen pixels per box height for a box `size` in `room`: as large as keeps it inside at every turn, level (no zooming
/// as it turns), some of its tilt too (the rest is held inside by `project`).
pub fn fit(size: (f32, f32, f32), room: (i32, i32, i32, i32)) -> f32 {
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
    (room.2 as f32 / 2.0 / far_x).min(room.3 as f32 / 2.0 / far_y) * 0.98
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
    // Painted natively in the screen's pixels: on a panel painted at half the design size (`Canvas::n`) the room is halved.
    let n = c.n().max(1);
    let (pts, _) = project(faces.size, (room.0 / n, room.1 / n, room.2 / n, room.3 / n), yaw, pitch);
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

/// `sample` of an opaque picture, in whole numbers (a side's inside, where most of the box's pixels are).
#[inline]
fn sample_opaque((w, h, px): (i32, i32, &[u32]), u: f32, v: f32) -> u32 {
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as i32, fy as i32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (((fx - x0 as f32) * 256.0) as u32, ((fy - y0 as f32) * 256.0) as u32);
    let (r0, r1) = ((y0 * w) as usize, (y1 * w) as usize);
    let top = lerp_px(px[r0 + x0 as usize], px[r0 + x1 as usize], tx);
    let bottom = lerp_px(px[r1 + x0 as usize], px[r1 + x1 as usize], tx);
    lerp_px(top, bottom, ty)
}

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
    let level = tex.map(|t| t.level(((t.w * t.h) as f32 / area).sqrt()));
    let opaque = tex.is_none_or(|t| t.opaque);
    let (er, eg, eb) = (((edge >> 16) & 0xff) as f32, ((edge >> 8) & 0xff) as f32, (edge & 0xff) as f32);
    // The sheen: a soft band of light across the print that slides over it as the box turns, strongest face on.
    let glow = sheen.map(|a| {
        let a = wrap(a);
        (0.5 - a * 1.4, 0.22 * a.cos().max(0.0))
    }).filter(|(_, k)| *k > 0.002);
    // A side's colour at a screen point: (colour, cover of the picture there).
    let shade = |pxf: f32, py: f32| -> Option<(u32, f32)> {
        let den = inv[6] * pxf + inv[7] * py + inv[8];
        if den.abs() < 1e-9 {
            return None;
        }
        let k = 1.0 / den;
        let u = ((inv[0] * pxf + inv[1] * py + inv[2]) * k).clamp(0.0, 1.0);
        let v = ((inv[3] * pxf + inv[4] * py + inv[5]) * k).clamp(0.0, 1.0);
        let (mut r, mut g, mut b, a) = match level {
            Some(l) if opaque => {
                let p = sample_opaque(l, u, v);
                (((p >> 16) & 0xff) as f32, ((p >> 8) & 0xff) as f32, (p & 0xff) as f32, 1.0)
            }
            Some(l) => sample(l, opaque, u, v),
            None => (er, eg, eb, 1.0),
        };
        if a <= 0.0 {
            return None;
        }
        r *= light;
        g *= light;
        b *= light;
        if let Some((mid, k)) = glow {
            let t = (u + 0.35 * v - 0.17 - mid) / 0.22;
            // Past 2.6 widths the band adds less than a tenth of a step: not worth its exp.
            if t.abs() < 2.6 {
                let s = k * (-t * t).exp();
                r += (255.0 - r) * s;
                g += (255.0 - g) * s;
                b += (255.0 - b) * s;
            }
        }
        let col = ((r.clamp(0.0, 255.0) as u32) << 16) | ((g.clamp(0.0, 255.0) as u32) << 8) | b.clamp(0.0, 255.0) as u32;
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
        let mut x = xa;
        while x < xb {
            if x >= ca && x < cb {
                x = cb;
                continue;
            }
            let pxf = x as f32 + 0.5;
            if x >= ia && x < ib {
                // Inside: no edge to measure; at half detail one picture pixel for two screen pixels.
                if let Some((col, a)) = shade(if half { pxf + 0.5 } else { pxf }, py) {
                    let n = if half && x + 1 < ib && !(x + 1 >= ca && x + 1 < cb) { 2 } else { 1 };
                    for d in 0..n {
                        let dst = &mut row[(x + d) as usize];
                        *dst = if a >= 0.999 { col } else { mix(*dst, col, (a * 256.0) as u32) };
                    }
                    x += n;
                } else {
                    x += 1;
                }
                continue;
            }
            let mut cover = 1.0f32;
            for &(nx, ny, cc, pad) in &lines {
                let d = nx * pxf + ny * py + cc + pad;
                if d < 1.0 {
                    cover = cover.min(d.max(0.0));
                }
            }
            if cover > 0.0 {
                if let Some((col, a)) = shade(pxf, py) {
                    let cover = cover * a;
                    if cover > 0.0 {
                        let dst = &mut row[x as usize];
                        *dst = if cover >= 0.999 { col } else { mix(*dst, col, (cover * 256.0) as u32) };
                    }
                }
            }
            x += 1;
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
}
