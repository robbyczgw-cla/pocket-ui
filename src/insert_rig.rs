//! A game going into its console's real mechanism (Cozy + Playful cases, docs/DESIGN.md "Starting a game"): a PS1's lid
//! opens, the disc comes down onto the spindle and the lid shuts; a tray slides out and takes the disc in; a cartridge
//! is pushed into its slot behind the slot's lip and clicks; a front-loader's door (the NES) lifts, the cartridge slides in
//! lying flat, is pressed down and the door drops shut. Systems without a [`Rig`] keep the plain animation
//! (`insert_scene`), and so does every system in Quick.
//!
//! A rig is pictures made from public-domain photos with PixelLab (`assets/media/rig/SOURCES.md`, never drawn in code),
//! plus where things are on them. [`pose`] is the one timeline, a pure function of the time since A: the medium is in
//! at `cabinet::IN_AT_COZY` with its sound, a disc rests for a moment and the lid or tray shuts [`SHUT_AFTER`] later with
//! the clunk (`Sound::DiscDrop`, `Sound::DiscShut`), and nothing runs past `cabinet::INSERT_COZY`.
//!
//! Pictures and `rig.json` are read once on the animation's first frame and go with it; each frame only maps them.
//! `POCKETUI_RIG_ASSETS=<dir>` reads `<dir>/<system>/` from disk instead of the compiled-in files, for working on a
//! rig without a build.

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

use crate::cabinet::{ease_in_out, ease_out, IN_AT_COZY};
use crate::media::Game;

/// Screen pixels per pixel of the rigs' art.
pub const SCALE: f32 = 2.0;
/// A disc is down this long before its lid or tray has shut: the pause, then the close.
pub const SHUT_AFTER: Duration = Duration::from_millis(280);
/// The disc lies still on its spindle this long before the lid or tray starts to close.
const REST_MS: f32 = 110.0;
/// A console with a front picture turns round to its back between these moments (ms after A): as long as the game box's
/// turn on the card (280 ms), eased at both ends, while the console comes up and before its cover opens.
pub const TURN_MS: (f32, f32) = (180.0, 460.0);
/// A handheld's display comes up between these moments (ms after the medium is in), a moment after its power light
/// (which takes 90 to 240).
pub const LIT_AFTER: (f32, f32) = (110.0, 270.0);
/// The power light starts coming up this long (ms) after the game is in, as its switch is slid on (`insert_scene::switch_on_cue`).
pub const LED_AFTER_MS: u64 = 90;
/// How long a console's light takes to come on after its lid, tray or door has shut (`pose_of`'s `led`): quick, the launch
/// fade follows the clunk (over 150 ms it was swallowed by the fade).
const LED_RISE_MS: f32 = 40.0;
/// A console that turned round to its back for its game (the PSP) turns back to its front once its door has shut, as long as
/// the turn there (`TURN_MS`) and in the same motion, before its display lights: its power light and display come this much
/// later, and so do the fade and the game's window (16.11., the PSP's display lights too, a little longer start).
pub const TURN_BACK: Duration = Duration::from_millis(SHUT_AFTER.as_millis() as u64 + (TURN_MS.1 - TURN_MS.0) as u64);
/// A front-loader's cartridge, slid in, is pressed down over this long, ending with the click at `IN_AT_COZY`.
pub(crate) const PRESS_MS: f32 = 110.0;

type V = (f32, f32);

fn add(a: V, b: V) -> V {
    (a.0 + b.0, a.1 + b.1)
}
fn sub(a: V, b: V) -> V {
    (a.0 - b.0, a.1 - b.1)
}
fn mul(a: V, k: f32) -> V {
    (a.0 * k, a.1 * k)
}
fn lerp(a: V, b: V, t: f32) -> V {
    add(a, mul(sub(b, a), t))
}
fn cross(a: V, b: V) -> f32 {
    a.0 * b.1 - a.1 * b.0
}

/// A lid's thickness as a part of its depth (front to hinge): a PlayStation's lid is about 7 of 110 mm.
pub const LID_THICK: f32 = 0.065;

/// A top-loader's lid, turning about its hinge in 3D. All in the art's pixels.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Lid {
    /// Where the pictures' top-left corner is on the base: `top.png`, its top side as it lies shut, cut out of the shut
    /// console's picture; `under.png`, its underside, warped to lie where `top` lies (so the same map shows it).
    pub at: V,
    /// The hinge: two points of its line on the base.
    pub hinge: (V, V),
    /// The lid's front as the picture shows it: from the hinge towards the edge that lifts.
    pub front: V,
    /// The same real length straight up, as the picture shows it.
    pub up: V,
    /// How far it opens, degrees past shut.
    pub open_deg: f32,
    /// The hinge sits this far (art pixels, straight down the picture) in from the lid's rear edge, on the rim of the
    /// opening: what of the lid is behind the hinge goes down into the console as the lid opens (a real lid is hinged under
    /// its rear lip, so it stands up out of the console instead of floating above it). Open, that part is left out
    /// ([`Lid::trimmed`]) and the rest drawn over the console: its foot stands on the top, never behind the console.
    #[serde(default)]
    pub tuck: f32,
    /// The medium goes in behind it: the PSP-1000's UMD slides down into its cover, which stands open a little, and the
    /// cover shuts with it. Drawn over the medium all the time.
    #[serde(default)]
    pub medium_behind: bool,
    /// A display on its underside (the GBA SP's glass is in its lid), in `under.png`'s pixels: lit as the lid stands open.
    #[serde(default)]
    pub display: Option<Display>,
    /// Rigid 90-degree front bend of an L-shaped front-loader door (the NES), in base art pixels: the horizontal top
    /// strip runs from `hinge` to `bend` and the vertical front lip hangs down from `bend` along `-up`, rotating together
    /// as one rigid piece about the single rear `hinge`.
    #[serde(default)]
    pub bend: Option<V>,
}

/// Where a lid's picture lands: its pixel (s, t) goes to `o + s·u + t·v` (art pixels).
#[derive(Clone, Copy, Debug)]
pub struct LidMap {
    pub o: V,
    pub u: V,
    pub v: V,
    /// Past standing up: its underside shows.
    pub under: bool,
    /// 0 lying, 1 standing: for its shade.
    pub turned: f32,
}

impl Lid {
    /// The map at `open` (0 shut, 1 `open_deg`).
    pub fn map(self, open: f32) -> LidMap {
        let th = open.max(-0.02) * self.open_deg.to_radians();
        let (sin, cos) = th.sin_cos();
        let hinge = (add(self.hinge.0, (0.0, self.tuck)), add(self.hinge.1, (0.0, self.tuck)));
        let a = sub(hinge.1, hinge.0);
        let f = self.front;
        let f_now = add(mul(f, cos), mul(self.up, sin));
        // Picture direction d = α·a + β·f goes to α·a + β·f_now.
        let det = cross(a, f);
        let map = |d: V| {
            let alpha = cross(d, f) / det;
            let beta = cross(a, d) / det;
            add(mul(a, alpha), mul(f_now, beta))
        };
        let (u, v) = (map((1.0, 0.0)), map((0.0, 1.0)));
        let o = add(hinge.0, map(sub(self.at, hinge.0)));
        LidMap { o, u, v, under: cross(a, f_now) * det < 0.0, turned: sin.abs() }
    }

    /// `px` (a `w` wide picture lying where `top.png` lies, `top` or `under`) without what lies behind the hinge
    /// ([`Lid::tuck`]): that part goes down into the console as the lid opens. `None` without a tuck.
    pub fn trimmed(self, px: &[u32], w: usize) -> Option<Vec<u32>> {
        self.trimmed_to(px, w, 1.0)
    }

    /// [`Lid::trimmed`] `part` (0-1) of the way: the cut from the lid's rear edge (`hinge` untucked) to its hinge, as the
    /// part behind it goes down behind the console's rear lip while the lid starts to open.
    pub fn trimmed_to(self, px: &[u32], w: usize, part: f32) -> Option<Vec<u32>> {
        if self.tuck <= 0.0 || w == 0 {
            return None;
        }
        let h0 = add(self.hinge.0, (0.0, self.tuck * part.clamp(0.0, 1.0)));
        let a = sub(self.hinge.1, self.hinge.0);
        let ahead = cross(a, self.front);
        Some(
            px.iter()
                .enumerate()
                .map(|(i, &p)| {
                    let at = add(self.at, ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5));
                    if cross(a, sub(at, h0)) * ahead >= 0.0 { p } else { 0 }
                })
                .collect(),
        )
    }

    /// The map for the vertical front lip of a rigid L-shaped front-loader door ([`Lid::bend`]) at `open` (0 shut, 1
    /// `open_deg`). The front lip hangs down from `bend` along `-up` when shut and rotates rigidly with the top strip
    /// about the single rear `hinge`, so the two faces stay locked at 90 degrees throughout the opening.
    pub fn front_lip_map(self, open: f32) -> Option<LidMap> {
        let bend = self.bend?;
        let th = open.max(-0.02) * self.open_deg.to_radians();
        let (sin, cos) = th.sin_cos();
        let h0 = add(self.hinge.0, (0.0, self.tuck));
        let h1 = add(self.hinge.1, (0.0, self.tuck));
        let a = sub(h1, h0);
        let f = self.front;
        let f_now = add(mul(f, cos), mul(self.up, sin));
        let det1 = cross(a, f);
        let b_off = sub(bend, h0);
        let bend_now = add(h0, add(mul(a, cross(b_off, f) / det1), mul(f_now, cross(a, b_off) / det1)));
        let f2_orig = mul(self.up, -1.0);
        let f2_now = add(mul(f2_orig, cos), mul(f, sin));
        let det2 = cross(a, f2_orig);
        let map2 = |d: V| add(mul(a, cross(d, f2_orig) / det2), mul(f2_now, cross(a, d) / det2));
        let (u, v) = (map2((1.0, 0.0)), map2((0.0, 1.0)));
        let o = add(bend_now, map2(sub(self.at, bend)));
        Some(LidMap { o, u, v, under: cross(a, f2_now) * det2 < 0.0, turned: 0.0 })
    }

    /// Splits a shut L-shaped door picture (`top` or `under`, `w` wide) along the bend line into `(top_strip, front_lip)`
    /// with a small overlap along the crease so no seam opens while turning, and trims the dark closed-state shadow line
    /// baked into the right edge where the lid meets the console shell.
    pub fn split_bend(self, px: &[u32], w: usize) -> Option<(Vec<u32>, Vec<u32>)> {
        let bend = self.bend?;
        if w == 0 {
            return None;
        }
        let h0 = add(self.hinge.0, (0.0, self.tuck));
        let h1 = add(self.hinge.1, (0.0, self.tuck));
        let a = sub(h1, h0);
        let a_len = a.0.hypot(a.1);
        if a_len < 1e-3 {
            return None;
        }
        let mut top_strip = vec![0u32; px.len()];
        let mut front_lip = vec![0u32; px.len()];
        for (i, &p) in px.iter().enumerate() {
            if p >> 24 == 0 {
                continue;
            }
            // Drop the 1-pixel closed-state shadow from the adjacent dark trim so it never dangles off the lifted lid.
            let max_rgb = ((p >> 16) & 255).max((p >> 8) & 255).max(p & 255);
            if max_rgb < 60 {
                continue;
            }
            let at = add(self.at, ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5));
            let dist = cross(a, sub(at, bend)) / a_len;
            if dist <= 0.0 {
                top_strip[i] = p;
            }
            if dist >= -0.15 {
                front_lip[i] = p;
            }
        }
        Some((top_strip, front_lip))
    }

    /// Where the lid's other face is at `open`, from the face the map shows (art pixels): the lid is a slab
    /// [`LID_THICK`] of its depth thick, its other face along its normal (`up` turned with it). Grows in over the first
    /// moment of the opening: shut, its edge is part of the console's picture.
    pub fn thickness(self, open: f32) -> V {
        let th = open.max(0.0) * self.open_deg.to_radians();
        let (sin, cos) = th.sin_cos();
        let normal = sub(mul(self.up, cos), mul(self.front, sin));
        let grow = (open / 0.15).clamp(0.0, 1.0);
        mul(normal, -LID_THICK * grow * grow * (3.0 - 2.0 * grow))
    }
}

/// A tray: slides out of the console along a line.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Tray {
    /// Where `tray.png`'s top-left corner is on the base, all the way out.
    pub at: V,
    /// From shut to all the way out. Shut, the base's `over` must hide it whole.
    pub out: V,
}

#[derive(Clone, Copy, Debug)]
pub enum Mech {
    Lid(Lid),
    Tray(Tray),
    /// A front-loader's door (the NES): it lifts about its hinge at the back, the cartridge slides in under it lying flat
    /// through the opening (`Rig::mouth`), is pressed down (`Seat::press`) and the door drops shut over it.
    Door(Lid),
    /// The medium goes in by itself: a cartridge, a card, a slot-loader.
    Fixed,
}

/// Where the medium ends up. All in the art's pixels.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Seat {
    /// Its middle when it is in. On a tray: all the way out, and it rides in with the tray.
    pub at: V,
    /// From its middle to the middle of its right edge and of its bottom edge, as the picture shows them lying there.
    pub u: V,
    pub v: V,
    /// Where it hangs, before it goes in.
    pub hover: V,
    /// Already lying as in its seat when it gets to the hover (a disc coming to a tray from the front).
    #[serde(default)]
    pub flat: bool,
    /// The cartridge's or card's slot, two ends on the base: its middle is where the medium's middle goes (tests).
    #[serde(default)]
    pub slot: Option<(V, V)>,
    /// A front-loader: once slid in, the cartridge is pressed this far (art pixels, its last part of the way to `at`).
    #[serde(default)]
    pub press: V,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Led {
    pub at: V,
    pub color: u32,
}

impl Rig {
    /// Held in the hands a little over the floor, its cartridge coming from below: a clamshell with its slot at its lower
    /// edge (the GBA SP). A console with a bottom slot on its own stand (the Virtual Boy) stands on the floor.
    pub fn held_up(&self) -> bool {
        self.bottom_slot && self.clamshell.is_some()
    }

    /// All status lights on the console (power LED and optional disc-in LED).
    pub fn leds(&self) -> [Option<Led>; 2] {
        [self.led, self.led2]
    }

    /// Its display: on the console's picture, or on its clamshell's lid (the GBA SP).
    pub fn any_display(&self) -> Option<Display> {
        self.display.or_else(|| self.clamshell.and_then(|l| l.display)).or(self.front_display)
    }
}

/// A handheld's display (or its two): the part of the console's picture its light comes up in, found by filling out from
/// a point on it (`display_mask`), so it follows the picture's tilt and the glass's edge whatever the console. Nothing is
/// drawn for it; the picture's own pixels are lit (`lit_pixels`).
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Display {
    /// A point on the display, art pixels; a second display (the DS's lower, the 3DS's) has its own.
    pub a: V,
    #[serde(default)]
    pub b: Option<V>,
    /// How far a pixel may differ (per channel, of 255) from the one at the point and still be the display.
    #[serde(default = "Display::default_fuzz")]
    pub fuzz: u32,
    /// The light it ends in, 0xRRGGBB (`light_of` says it for a picture; a test keeps the two together).
    pub lit: u32,
}

impl Display {
    fn default_fuzz() -> u32 {
        24
    }

    /// The points to fill out from.
    pub fn seeds_of(&self) -> impl Iterator<Item = V> {
        std::iter::once(self.a).chain(self.b)
    }
}

/// The pixels of an `w` x `h` picture (0xAARRGGBB, solid from alpha 255) that are the display: filled out from `seeds`
/// over neighbours within `fuzz` of the seed's own colour.
pub fn display_mask(px: &[u32], w: usize, h: usize, seeds: impl IntoIterator<Item = V>, fuzz: u32) -> Vec<bool> {
    let mut mask = vec![false; w * h];
    let mut stack = Vec::new();
    for (sx, sy) in seeds {
        let (x, y) = ((sx.round().max(0.0) as usize).min(w.saturating_sub(1)), (sy.round().max(0.0) as usize).min(h.saturating_sub(1)));
        let at = y * w + x;
        if px.len() < w * h || px[at] >> 24 != 255 || mask[at] {
            continue;
        }
        let seed = px[at];
        let near = |p: u32| p >> 24 == 255 && [16u32, 8, 0].iter().all(|s| ((p >> s & 0xff) as i32 - (seed >> s & 0xff) as i32).unsigned_abs() <= fuzz);
        mask[at] = true;
        stack.push((x, y));
        while let Some((x, y)) = stack.pop() {
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h && !mask[ny * w + nx] && near(px[ny * w + nx]) {
                    mask[ny * w + nx] = true;
                    stack.push((nx, ny));
                }
            }
        }
    }
    mask
}

/// The brightest a lit display may be, per channel (of 255): a muted tone, not white.
pub const MUTED_MAX: u32 = 0xb0;

/// How much of the display's own picture is kept when it is lit (of 255): its edge and shading stay, its colour goes to
/// the light.
const LIT_KEEPS: u32 = 40;

/// The light a display is lit in, from the glass in the picture: its mean colour taken towards white, the darker the glass
/// the further, but muted ([`MUTED_MAX`] at most per channel): in a dark room only the display is bright and it must not
/// glare (12.11., a review: the first version lit nearly white). One rule for every handheld; `Display::lit` keeps its
/// result, and a test keeps the two together.
pub fn display_light(px: &[u32], mask: &[bool]) -> u32 {
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for (&p, _) in px.iter().zip(mask).filter(|(_, &on)| on) {
        for (i, s) in [16u32, 8, 0].iter().enumerate() {
            sum[i] += (p >> s & 0xff) as u64;
        }
        n += 1;
    }
    if n == 0 {
        return 0xdd_e0dc;
    }
    let mean = ((sum[0] / n) as u32) << 16 | ((sum[1] / n) as u32) << 8 | (sum[2] / n) as u32;
    let lum = (0.30 * (mean >> 16 & 0xff) as f32 + 0.59 * (mean >> 8 & 0xff) as f32 + 0.11 * (mean & 0xff) as f32) / 255.0;
    let lit = crate::gfx::mix(mean, 0xff_ffff, ((0.22 + 0.3 * (1.0 - lum)) * 255.0).round() as u32);
    // However light the glass was, never past the muted top.
    let cap = |shift: u32| ((lit >> shift & 0xff).min(MUTED_MAX)) << shift;
    cap(16) | cap(8) | cap(0)
}

/// The display lit: the picture's pixels on `mask` (a picture `w` wide) taken to `light`, and the ring of pixels around it
/// (the glass's anti-aliased edge, which the fill leaves out), nothing elsewhere (0): laid over the console it brightens
/// only the glass.
pub fn lit_pixels(px: &[u32], mask: &[bool], w: usize, light: u32) -> Vec<u32> {
    let at = |i: usize| mask.get(i).copied().unwrap_or(false);
    (0..px.len())
        .map(|i| {
            let (x, p) = (i % w.max(1), px[i]);
            let near = at(i) || (x > 0 && at(i - 1)) || (x + 1 < w && at(i + 1)) || (i >= w && at(i - w)) || at(i + w);
            // A transparent pixel stays so; a ring pixel is as solid as the picture's own.
            if near && p >> 24 == 255 {
                0xff00_0000 | crate::gfx::mix(light & 0xff_ffff, p & 0xff_ffff, LIT_KEEPS)
            } else {
                0
            }
        })
        .collect()
}

/// How a rig's medium moves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Comes down onto its seat, a lid shuts over it.
    Lid,
    /// Comes down onto its tray, the tray takes it in.
    Tray,
    /// Pushed in along its own length, clicks.
    Cart,
    /// Slides in flat under a lifted door, is pressed down and the door shuts.
    Door,
}

/// How a registered pixel-art multi-frame rig maps `Pose` onto its keyframes (`closed`, `half`, `open`, optional `led`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelMode {
    /// Lid, sliding tray, or front door driven by `pose.open` (`psx`, `gamecube`, `saturn`, `dreamcast`, `ps2`, `nes`,
    /// `xbox`).
    /// When `pixel_led.png` exists (`nes`), switches to it once `pose.led > 0.0` and the door is shut.
    #[default]
    Lid,
    /// Clamshell handheld driven by `clamshell_open` (or waking to open on launch) (`gba-sp`, `nds`, `3ds`).
    Clamshell,
    /// Front-to-back UMD flip handheld driven by `pose.face` and `pose.open` (`psp`).
    UmdFlip,
    /// Top-loading cartridge console with 4 frames: `closed` (idle), `half` (slot flaps open), `open` (cart seated),
    /// `led` (cart seated + power LED) (`n64`, `snes`, `megadrive`, `snes-us`, `famicom`, `mastersystem`). The game's
    /// own cartridge stays drawn in the slot over the frames' seated stand-in (`insert_scene::paint_rig_layers`).
    CartSeat,
    /// Self-contained 4-frame slot-in feed: `closed` (idle), `half` (medium sliding in), `open` (seating + wake),
    /// `led` (powered on / boot glow) (`gba`, `wii`, `ps3`, `wiiu`, `gb`, `gbc`, `gamegear`, `pcengine`).
    SlotFeed,
}

/// Metadata for a hand-registered pixel-art multi-frame rig (`pixel_closed.png`, `pixel_half.png`, `pixel_open.png`,
/// and optional `pixel_led.png`). All coordinates are in the pixel-art frames' native pixels (zero wobble across states).
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct PixelRig {
    /// Animation mode mapping `Pose` onto the pixel-art keyframes.
    #[serde(default)]
    pub mode: PixelMode,
    /// Where the medium seats on the pixel-art open frame (disc spindle or cartridge slot).
    pub seat: Seat,
    /// Spindle on the half-extended frame. Pixel trays move in discrete
    /// steps, independently of the continuous tray in the alternate art.
    #[serde(default)]
    pub half_tray: Option<V>,
    /// Power LED on the pixel-art chassis (lights up once the lid shuts or the console wakes).
    #[serde(default)]
    pub led: Option<Led>,
    /// Optional handheld display on `pixel_open.png` (or `pixel_closed.png` for front-face handhelds).
    #[serde(default)]
    pub display: Option<Display>,
    /// True when the medium slides behind the lower shell edge (GBA SP bottom-front slot).
    #[serde(default)]
    pub behind_lower: bool,
    /// True when frame progression follows `clamshell_open` instead of `pose.open`.
    #[serde(default)]
    pub clamshell: bool,
    /// True for handhelds whose display shows the game's picture on the dual-screen deck (`nds`, `3ds`, `gba`, `psp`,
    /// `gb`, `gbc`, `gamegear`). Every handheld's rig does now (`HANDHELD_RIGS`): kept so the rigs read as they did.
    #[serde(default)]
    pub desk_live_screen: bool,
}

impl PixelRig {
    /// Slot feeds use the registered centre as the mouth. The lower edge
    /// stays outside, including on an upright drive where the disc turns.
    pub fn flight_seat(self, game: Game, mechanism: Kind) -> Seat {
        let mut seat = self.seat;
        if mechanism == Kind::Door {
            // A front-loader turns its cartridge round. The bottom of the label
            // goes in first, so local v points into the slot instead of out.
            seat.hover = sub(seat.at, seat.v);
            seat.at = add(seat.at, seat.v);
        } else if self.effective_mode() == PixelMode::CartSeat {
            // The mouth is the centre of the painted slot. Leave the label
            // above it and bury the connector end behind the front rim.
            seat.at = sub(seat.at, mul(seat.v, 0.64));
        } else if self.effective_mode() == PixelMode::SlotFeed && self.display.is_none() {
            if game == Game::HuCard {
                // The keyframe shows half a card. A quarter remains visible at rest.
                seat.v = mul(seat.v, 2.0);
            } else if seat.hover.0 > seat.at.0 {
                (seat.u, seat.v) = (mul(seat.v, -1.0), seat.u);
            }
            seat.hover = add(seat.at, seat.v);
            seat.at = sub(seat.at, mul(seat.v, 2.0 * Self::inserted_share(game) - 1.0));
        }
        seat
    }

    pub fn inserted_share(game: Game) -> f32 {
        if game == Game::HuCard { 0.75 } else { 1.0 }
    }

    /// Effective animation mode, keeping legacy `clamshell: true` rigs compatible.
    pub fn effective_mode(self) -> PixelMode {
        if self.clamshell && self.mode == PixelMode::Lid {
            PixelMode::Clamshell
        } else {
            self.mode
        }
    }
}

/// The registered pixel-art animation frames (`pixel_closed.png`, `pixel_half.png`, `pixel_open.png`, optional `pixel_led.png`).
#[derive(Clone)]
pub struct PixelFrames {
    pub closed: Cow<'static, [u8]>,
    pub half: Cow<'static, [u8]>,
    pub open: Cow<'static, [u8]>,
    pub led: Option<Cow<'static, [u8]>>,
}

/// `rig.json`: where things are on the pictures.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Rig {
    #[serde(flatten)]
    pub mech: MechJson,
    pub seat: Seat,
    /// Goes in behind the whole console (a handheld's slot at its back).
    #[serde(default)]
    pub behind: bool,
    /// Front-view handheld: the label turns away before entering its rear slot.
    #[serde(default)]
    pub label_away: bool,
    /// The cartridge travels in from below, connector first: a clamshell's at its lower edge (the GBA SP), the Virtual Boy's
    /// up into the underside of its visor.
    #[serde(default)]
    pub bottom_slot: bool,
    /// The medium lies turned in its seat (the Amiga's disk a quarter round, its shutter to the drive in the machine's
    /// side; the 1541's turned half round, its window first): it turns in its own plane on its way there, never squeezed
    /// through its middle.
    #[serde(default)]
    pub turns: bool,
    /// The display on the front of a console that turns round to its back for its game (`front.png`, the PSP): its glass,
    /// dark while it is off, lit once it has turned back (`pose_of`).
    #[serde(default)]
    pub front_display: Option<Display>,
    /// SP: the screen opens before insertion and stays open; independent of a disc mechanism.
    #[serde(default)]
    pub clamshell: Option<Lid>,
    /// A front-loader's opening: where the console's front cuts the plane the cartridge lies in, two ends on the base. What
    /// of the cartridge is beyond it is inside the console, seen only through the opening.
    #[serde(default)]
    pub mouth: Option<(V, V)>,
    #[serde(default)]
    pub led: Option<Led>,
    /// Optional second status light (e.g., disc-in indicator beside the power LED on slot-loading consoles).
    #[serde(default)]
    pub led2: Option<Led>,
    /// The handheld's display, which lights up with its power light (Cozy, Motion Full; `insert_scene`).
    #[serde(default)]
    pub display: Option<Display>,
    /// Optional pixel-art multi-frame rig metadata (`pixel_closed.png`, `pixel_half.png`, `pixel_open.png`).
    #[serde(default)]
    pub pixel_rig: Option<PixelRig>,
    /// True when the lower dual-screen console deck renders the system's upgraded `assets/systems/` sprite
    /// through its dedicated `console_deck::sprite_slot` instead of this rig (`neogeo`, `atari2600`, `amiga`).
    #[serde(default)]
    pub desk_sprite: bool,
}

/// `lid` or `tray` in `rig.json`; neither: it goes in by itself.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct MechJson {
    #[serde(default)]
    pub lid: Option<Lid>,
    #[serde(default)]
    pub tray: Option<Tray>,
    #[serde(default)]
    pub door: Option<Lid>,
}

/// A rig's files: `base` the console without what moves; `over` what is in front of the medium and the tray, the same
/// size as the base and the rest clear; `top` and `under` a lid's two sides or `top` a tray.
#[derive(Clone)]
pub struct Files {
    pub rig: Rig,
    /// A handheld that takes its game at its back (the PSP): its front, which turns round to the back first ([`Pose::face`]).
    pub front: Option<Cow<'static, [u8]>>,
    pub base: Cow<'static, [u8]>,
    pub over: Option<Cow<'static, [u8]>>,
    pub top: Option<Cow<'static, [u8]>>,
    pub under: Option<Cow<'static, [u8]>>,
    /// Registered pixel-art animation frames (`closed`, `half`, `open`) when this rig ships pixel-art frames.
    pub pixel_frames: Option<PixelFrames>,
}

/// The medium now, in screen pixels.
#[derive(Clone, Copy, Debug)]
pub struct MediumAt {
    /// The visible face is the cartridge's back, with its label facing away.
    pub back: bool,
    pub at: V,
    pub u: V,
    pub v: V,
    /// While it turns round on its way to a rear slot (`turn_angle`): how far (0 to π) and its half width before the
    /// turn narrowed `u`. The face is then off its middle by half its thickness and its edge shows beside it.
    pub turn: Option<(f32, V)>,
}

impl Rig {
    pub fn kind(&self) -> Kind {
        match self.mech() {
            Mech::Fixed => Kind::Cart,
            Mech::Lid(_) => Kind::Lid,
            Mech::Tray(_) => Kind::Tray,
            Mech::Door(_) => Kind::Door,
        }
    }

    pub fn mech(&self) -> Mech {
        match (self.mech.lid, self.mech.tray, self.mech.door) {
            (Some(l), _, _) => Mech::Lid(l),
            (_, Some(t), _) => Mech::Tray(t),
            (_, _, Some(d)) => Mech::Door(d),
            _ => Mech::Fixed,
        }
    }

    /// A front-loader's cartridge at `m` (at `pose`): how much of its picture, from its top row (the end
    /// nearest the player, its connector goes first), is still outside the console, 0 to 1. `screen` maps the art to the
    /// screen as for `m`. Slid all the way in it is inside, pressed down or not: the press takes the plane it lies in
    /// down with it, below the opening's lip.
    pub fn outside(&self, m: &MediumAt, pose: &Pose, screen: impl Fn(V) -> V) -> f32 {
        let Some((a, b)) = self.mouth else { return 1.0 };
        if pose.drop >= 1.0 {
            return 0.0;
        }
        let (q, d) = (screen(a), sub(screen(b), screen(a)));
        let along = cross(m.v, d);
        if along.abs() < 1e-3 {
            return 1.0;
        }
        // m.at + k·m.v is on the mouth's line at k; the picture's rows run from k = -1 (top) to 1 (bottom).
        let k = cross(sub(q, m.at), d) / along;
        ((k + 1.0) / 2.0).clamp(0.0, 1.0)
    }

    /// The medium's screen height lying in its seat as a size to print it at (the larger the two sizes wins).
    pub fn seated_h(&self, scale: f32) -> i32 {
        (2.0 * self.seat.u.0.hypot(self.seat.u.1) * scale).ceil() as i32
    }

    /// The tray's picture's top-left corner at `open` (0 in, 1 all the way out).
    pub fn tray_at(&self, t: Tray, open: f32) -> V {
        sub(t.at, mul(t.out, 1.0 - open))
    }

    /// Where the medium is at `pose`: from `start` (screen, face-on, `near` wide and high) to the hover and in. `scale`:
    /// screen pixels per pixel of the art ([`SCALE`] on the handhelds, where the arc's 24 pixels were measured).
    pub fn medium_at(&self, start: V, screen: impl Fn(V) -> V, near: V, pose: &Pose, scale: f32) -> MediumAt {
        let s = self.seat;
        let (u1, v1) = (mul(s.u, scale), mul(s.v, scale));
        // Over its place it already lies as it will lie in its seat: a disc is carried flat, label up, and lowered onto
        // its spindle or tray (the consoles' manuals), never held upright over it. It turns from face-on beside its case
        // to lying on the way there.
        let (u_hover, v_hover) = (u1, v1);
        let (u0, v0) = ((near.0 / 2.0, 0.0), (0.0, near.1 / 2.0));
        let hover = screen(s.hover);
        let (mut at, mut u, mut v) = if pose.fly < 1.0 {
            // A shallow arc on the way.
            let mid = lerp(start, hover, pose.fly);
            let arc = (pose.fly * std::f32::consts::PI).sin() * 24.0 * (scale / SCALE);
            (add(mid, (0.0, -arc)), lerp(u0, u_hover, pose.fly), lerp(v0, v_hover, pose.fly))
        } else if self.kind() == Kind::Door {
            // Slid in lying flat, then pressed down.
            let slid = sub(s.at, s.press);
            (add(lerp(hover, screen(slid), pose.drop), mul(s.press, pose.press * scale)), u1, v1)
        } else {
            let tilt = (pose.drop / 0.75).min(1.0);
            (lerp(hover, screen(s.at), pose.drop), lerp(u_hover, u1, tilt), lerp(v_hover, v1, tilt))
        };
        // A cartridge that goes in turned around (the NES's: label up, its connector away from the player) turns on the
        // way, as the SP's does, both axes together: lerping each would squeeze it through nothing.
        if (self.bottom_slot || self.turns || self.kind() == Kind::Door) && pose.fly < 1.0 {
            // Rotate both axes together to put the connector edge towards the SP.
            // Directly lerping opposite axes would collapse the cartridge through its centre.
            let angle = u1.1.atan2(u1.0);
            let rotate = |p: V, a: f32| { let (sn, cs) = a.sin_cos(); (p.0 * cs - p.1 * sn, p.0 * sn + p.1 * cs) };
            u = rotate(lerp(u0, rotate(u1, -angle), pose.fly), angle * pose.fly);
            v = rotate(lerp(v0, rotate(v1, -angle), pose.fly), angle * pose.fly);
        }
        // On a tray it rides with the tray once it is on it.
        if let (Mech::Tray(t), true) = (self.mech(), pose.landed >= 1.0) {
            at = add(at, mul(t.out, -(1.0 - pose.open) * scale));
        }
        // After it is in, a small bounce along its way in (a front-loader's: along the press).
        if pose.settle != 0.0 {
            let dir = if self.kind() == Kind::Door { s.press } else { sub(screen(s.at), hover) };
            let n = dir.0.hypot(dir.1).max(1.0);
            at = add(at, mul(dir, pose.settle * scale / n));
        }
        let squash = pose.squash;
        if squash != 0.0 {
            u = mul(u, 1.0 + 0.03 * squash);
            v = mul(v, 1.0 - 0.05 * squash);
        }
        let (width, back) = face_at(self.label_away, pose.fly);
        let turn = turn_angle(self.label_away, pose.fly).map(|a| (a, u));
        u = mul(u, width);
        MediumAt { at, u, v, back, turn }
    }
}

/// The cartridge leaves its case label-first, then turns around its upright axis on the
/// flight to a rear slot. The back image has its own handedness; never mirror either face.
/// This also drives the plain launch (GBC and Quick), so they cannot retain the old label.
pub fn face_at(away: bool, fly: f32) -> (f32, bool) {
    if !away {
        return (1.0, false);
    }
    let turn = turn_of(fly);
    ((turn * std::f32::consts::PI).cos().abs(), turn > 0.5)
}

/// How far a cartridge has turned round (0 to 1) at `fly`: over most of its flight, so no 60 Hz frame turns it by much
/// more than a tenth of the way (the first version turned it in the middle 60 %, by up to 45 degrees a frame).
fn turn_of(fly: f32) -> f32 {
    ((fly - 0.08) / 0.84).clamp(0.0, 1.0)
}

/// While a cartridge turns round on its way to a rear slot (`face_at`), how far it has turned: 0 to π.
pub fn turn_angle(away: bool, fly: f32) -> Option<f32> {
    let turn = turn_of(fly);
    (away && turn > 0.0 && turn < 1.0).then(|| turn * std::f32::consts::PI)
}

/// A cartridge's or card's thickness as a part of its width: what of its edge shows while it turns (a Game Boy cartridge
/// is about 8 of 57 mm, a GBA's 8 of 57, a DS card 3.8 of 35, a Game Gear cartridge 10 of 68).
pub fn thickness(game: Game) -> f32 {
    match game {
        Game::Card | Game::Card3ds => 0.11,
        _ => 0.14,
    }
}

/// These handhelds are viewed from their screen side, with a cartridge slot behind them.
pub fn label_away(system: &str) -> bool {
    matches!(
        system,
        "gb" | "gbh" | "gbc" | "gbch" | "gba" | "gbah" | "gba-sp" | "nds" | "ndsh" | "gamegear" | "ggh" | "3ds" | "n3ds" | "ngp" | "ngpc" | "atarilynx" | "lynx"
            | "wonderswan" | "wonderswancolor" | "pokemini"
    )
}

/// Everything that moves, at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// The medium coming out of its case: 0 behind it, 1 beside it.
    pub out: f32,
    /// From beside the case to over its place.
    pub fly: f32,
    /// From over its place to in (a front-loader: slid in).
    pub drop: f32,
    /// A front-loader's cartridge pressed down, 0 to 1.
    pub press: f32,
    /// It has touched down.
    pub landed: f32,
    /// A small bounce after that, art pixels along its way in (positive deeper).
    pub settle: f32,
    /// Squashed a little with the click (a cartridge).
    pub squash: f32,
    /// The lid or tray: 0 shut, 1 open.
    pub open: f32,
    /// The console giving under the click, art pixels down.
    pub dip: f32,
    /// The power light: 0 off, 1 on.
    pub led: f32,
    /// A handheld's display lit: 0 off, 1 on (a moment after its power light).
    pub lit: f32,
    /// A disc's lid has shut over it: nothing of it to draw.
    pub shut_in: bool,
    /// A console with a front picture (`Files::front`): 0 its front, 1 turned round to its back, where the game goes in.
    pub face: f32,
}

fn phase(ms: f32, a: f32, b: f32) -> f32 {
    ((ms - a) / (b - a)).clamp(0.0, 1.0)
}

/// A damped swing starting at 0: `hz` swings a second, dying by e every `decay` ms.
fn swing(ms: f32, hz: f32, decay: f32) -> f32 {
    if ms <= 0.0 {
        return 0.0;
    }
    (-ms / decay).exp() * (std::f32::consts::TAU * hz * ms / 1000.0).sin()
}

/// The shared timeline: where everything is `t` after A. In at `IN_AT_COZY`; a lid or tray shut [`SHUT_AFTER`] later.
pub fn pose(kind: Kind, t: Duration) -> Pose {
    pose_of(kind, t, false)
}

/// [`pose`]; `back`: a console that turned round to its back turns back to its front after its door has shut, and its
/// lights come after that (`TURN_BACK`).
pub fn pose_of(kind: Kind, t: Duration, back: bool) -> Pose {
    let ms = t.as_secs_f32() * 1000.0;
    let in_at = IN_AT_COZY.as_secs_f32() * 1000.0;
    let out = ease_in_out(phase(ms, 120.0, 420.0));
    let fly = ease_in_out(phase(ms, 420.0, 900.0));
    let after = ms - in_at;
    let lights = if back { in_at + TURN_BACK.as_secs_f32() * 1000.0 } else { in_at };
    // A console with a lid, tray or door lights once it is shut, with the clunk (03.12.: its light came on while the
    // PlayStation's lid was still half open); a handheld as its game is in (its switch's sound waits for it, `switch_on_cue`).
    let led = if !back && matches!(kind, Kind::Lid | Kind::Tray | Kind::Door) {
        let shut = in_at + SHUT_AFTER.as_secs_f32() * 1000.0;
        phase(ms, shut, shut + LED_RISE_MS)
    } else {
        phase(ms, lights + LED_AFTER_MS as f32, lights + 240.0)
    };
    let lit = ease_in_out(phase(ms, lights + LIT_AFTER.0, lights + LIT_AFTER.1));
    let landed = if ms >= in_at { 1.0 } else { 0.0 };
    if kind == Kind::Cart {
        // Pushed: slowly at first, then home.
        let drop = ease_in_out(phase(ms, 900.0, in_at));
        // Past the seat with the click, a hair back out.
        let settle = 2.0 * swing(after, 5.0, 100.0);
        let squash = 0.9 * (-after.max(0.0) / 85.0).exp() * landed;
        let dip = 2.0 * swing(after, 6.0, 110.0).abs();
        return Pose { out, fly, drop, landed, settle, squash, open: 0.0, dip, led, shut_in: false, press: 0.0, face: 1.0, lit };
    }
    // Falling: slow off the hover, fast at the end; it rocks on the spindle, then lies still. A front-loader's cartridge
    // slides in, then is pressed down with the click.
    let (drop, press) = if kind == Kind::Door {
        (ease_in_out(phase(ms, 900.0, in_at - PRESS_MS)), ease_in_out(phase(ms, in_at - PRESS_MS, in_at)))
    } else {
        (phase(ms, 900.0, in_at).powi(2), 0.0)
    };
    let settle = if kind == Kind::Door { 0.5 * swing(after, 6.0, 60.0) } else { -1.5 * swing(after, 7.0, 45.0).abs() };
    let shut = in_at + SHUT_AFTER.as_secs_f32() * 1000.0;
    let opening = ease_out(phase(ms, 360.0, 720.0));
    // Over a little as it stops, as a lid on a hinge does.
    let open_over = 0.04 * swing(ms - 720.0, 2.2, 100.0);
    let begins = in_at + REST_MS;
    let (closing, rebound, dip) = match kind {
        // A lid picks up speed and lands with the clunk, a small rebound; so does a front-loader's door.
        Kind::Lid | Kind::Door => (phase(ms, begins, shut).powi(2), 0.022 * swing(ms - shut, 6.0, 65.0).abs(), swing(ms - shut, 8.0, 55.0).abs()),
        // A tray is driven: it starts and stops softly.
        _ => (ease_in_out(phase(ms, begins, shut)), 0.0, 0.5 * swing(ms - shut, 8.0, 55.0).abs()),
    };
    let open = opening * (1.0 - closing) + open_over * (1.0 - closing) + rebound;
    let mut face = ease_in_out(phase(ms, TURN_MS.0, TURN_MS.1));
    if back {
        face *= 1.0 - ease_in_out(phase(ms, shut, shut + TURN_MS.1 - TURN_MS.0));
    }
    Pose { out, fly, drop, press, landed, settle, squash: 0.0, open, dip, led, lit, shut_in: ms >= shut, face }
}

/// How far [`Pose::out`] has gone when the case visibly opens: a jewel or UMD case's cover has swung about 3 % of its width
/// (a few pixels), a cartridge or card has slid out of its case by a finger's width.
const OPEN_SEEN: f32 = 0.15;

/// When, after A, the case on the shelf visibly opens with a rig's scene (Cozy, Playful): the sound of its opening
/// (`ui_sound::opening`) comes then, not at A. The timeline starts slowly (eased in), so this is a good 0.2 s after the press,
/// the same for every console.
pub fn case_opens_at() -> Duration {
    (0..IN_AT_COZY.as_millis() as u64).map(Duration::from_millis).find(|t| pose(Kind::Cart, *t).out >= OPEN_SEEN).unwrap_or_default()
}

/// The compiled-in rigs by system: its names, `rig.json`, base, over, top, under.
type Row = (&'static [&'static str], &'static [u8], &'static [u8], Option<&'static [u8]>, Option<&'static [u8]>, Option<&'static [u8]>);

macro_rules! bytes {
    ($id:literal, $file:literal) => {
        include_bytes!(concat!("../assets/media/rig/", $id, "/", $file)).as_slice()
    };
}

#[cfg(not(feature = "mini-rigs"))]
const RIGS: &[Row] = &[
    (&["psx", "ps1", "playstation"], bytes!("psx", "rig.json"), bytes!("psx", "base.png"), Some(bytes!("psx", "over.png")), Some(bytes!("psx", "top.png")), Some(bytes!("psx", "under.png"))),
    (&["ps2", "playstation2"], bytes!("ps2", "rig.json"), bytes!("ps2", "base.png"), Some(bytes!("ps2", "over.png")), Some(bytes!("ps2", "tray.png")), None),
    (&["gamecube", "gc"], bytes!("gamecube", "rig.json"), bytes!("gamecube", "base.png"), None, Some(bytes!("gamecube", "top.png")), Some(bytes!("gamecube", "under.png"))),
    (&["snes", "sfc", "snesh", "satellaview", "sufami"], bytes!("snes", "rig.json"), bytes!("snes", "base.png"), Some(bytes!("snes", "over.png")), None, None),
    (&["snes-us"], bytes!("snes-us", "rig.json"), bytes!("snes-us", "base.png"), Some(bytes!("snes-us", "over.png")), None, None),
    (&["gba"], bytes!("gba", "rig.json"), bytes!("gba", "base.png"), None, None, None),
    (&["gba-sp"], bytes!("gba-sp", "rig.json"), bytes!("gba-sp", "base.png"), Some(bytes!("gba-sp", "over.png")), Some(bytes!("gba-sp", "top.png")), Some(bytes!("gba-sp", "under.png"))),
    (&["gb"], bytes!("gb", "rig.json"), bytes!("gb", "base.png"), None, None, None),
    (&["gbc"], bytes!("gbc", "rig.json"), bytes!("gbc", "base.png"), None, None, None),
    (&["gamegear"], bytes!("gamegear", "rig.json"), bytes!("gamegear", "base.png"), None, None, None),
    (&["n64"], bytes!("n64", "rig.json"), bytes!("n64", "base.png"), Some(bytes!("n64", "over.png")), None, None),
    (&["megadrive", "genesis", "megadrive-japan"], bytes!("megadrive", "rig.json"), bytes!("megadrive", "base.png"), Some(bytes!("megadrive", "over.png")), None, None),
    (&["dreamcast"], bytes!("dreamcast", "rig.json"), bytes!("dreamcast", "base.png"), Some(bytes!("dreamcast", "over.png")), Some(bytes!("dreamcast", "top.png")), Some(bytes!("dreamcast", "under.png"))),
    (&["saturn"], bytes!("saturn", "rig.json"), bytes!("saturn", "base.png"), Some(bytes!("saturn", "over.png")), Some(bytes!("saturn", "top.png")), Some(bytes!("saturn", "under.png"))),
    (&["xbox"], bytes!("xbox", "rig.json"), bytes!("xbox", "base.png"), Some(bytes!("xbox", "over.png")), Some(bytes!("xbox", "tray.png")), None),
    (&["ngpc"], bytes!("ngpc", "rig.json"), bytes!("ngpc", "base.png"), None, None, None),
    (&["3ds"], bytes!("3ds", "rig.json"), bytes!("3ds", "base.png"), None, None, None),
    (&["nds"], bytes!("nds", "rig.json"), bytes!("nds", "base.png"), None, None, None),
    (&["wii"], bytes!("wii", "rig.json"), bytes!("wii", "base.png"), Some(bytes!("wii", "over.png")), None, None),
    (&["ps3", "playstation3"], bytes!("ps3", "rig.json"), bytes!("ps3", "base.png"), Some(bytes!("ps3", "over.png")), None, None),
    (&["wiiu"], bytes!("wiiu", "rig.json"), bytes!("wiiu", "base.png"), Some(bytes!("wiiu", "over.png")), None, None),
    (&["psp"], bytes!("psp", "rig.json"), bytes!("psp", "base.png"), None, Some(bytes!("psp", "top.png")), Some(bytes!("psp", "under.png"))),
    (&["pcengine"], bytes!("pcengine", "rig.json"), bytes!("pcengine", "base.png"), Some(bytes!("pcengine", "over.png")), None, None),
    (&["mastersystem"], bytes!("mastersystem", "rig.json"), bytes!("mastersystem", "base.png"), Some(bytes!("mastersystem", "over.png")), None, None),
    (&["neogeo", "neogeoaes"], bytes!("neogeo", "rig.json"), bytes!("neogeo", "base.png"), Some(bytes!("neogeo", "over.png")), None, None),
    (&["atarilynx", "lynx"], bytes!("atarilynx", "rig.json"), bytes!("atarilynx", "base.png"), None, None, None),
    (&["wonderswan", "wonderswancolor"], bytes!("wonderswan", "rig.json"), bytes!("wonderswan", "base.png"), None, None, None),
    (&["nes"], bytes!("nes", "rig.json"), bytes!("nes", "base.png"), Some(bytes!("nes", "over.png")), Some(bytes!("nes", "top.png")), Some(bytes!("nes", "under.png"))),
    (&["famicom"], bytes!("famicom", "rig.json"), bytes!("famicom", "base.png"), Some(bytes!("famicom", "over.png")), None, None),
    (&["tg16"], bytes!("tg16", "rig.json"), bytes!("tg16", "base.png"), Some(bytes!("tg16", "over.png")), None, None),
    (&["pc", "dos"], bytes!("pc", "rig.json"), bytes!("pc", "base.png"), Some(bytes!("pc", "over.png")), None, None),
    (&["segacd", "megacd", "megacdjp"], bytes!("segacd", "rig.json"), bytes!("segacd", "base.png"), Some(bytes!("segacd", "over.png")), Some(bytes!("segacd", "tray.png")), None),
    (&["neocd"], bytes!("neocd", "rig.json"), bytes!("neocd", "base.png"), Some(bytes!("neocd", "over.png")), Some(bytes!("neocd", "top.png")), Some(bytes!("neocd", "under.png"))),
    (&["atari2600"], bytes!("atari2600", "rig.json"), bytes!("atari2600", "base.png"), Some(bytes!("atari2600", "over.png")), None, None),
    (&["atari7800"], bytes!("atari7800", "rig.json"), bytes!("atari7800", "base.png"), Some(bytes!("atari7800", "over.png")), None, None),
    (&["atarijaguar", "jaguar"], bytes!("atarijaguar", "rig.json"), bytes!("atarijaguar", "base.png"), Some(bytes!("atarijaguar", "over.png")), None, None),
    (&["pcenginecd", "tg16cd", "turbografxcd", "tg-cd"], bytes!("pcenginecd", "rig.json"), bytes!("pcenginecd", "base.png"), Some(bytes!("pcenginecd", "over.png")), Some(bytes!("pcenginecd", "top.png")), Some(bytes!("pcenginecd", "under.png"))),
    (&["sega32x"], bytes!("sega32x", "rig.json"), bytes!("sega32x", "base.png"), Some(bytes!("sega32x", "over.png")), None, None),
    (&["3do"], bytes!("3do", "rig.json"), bytes!("3do", "base.png"), Some(bytes!("3do", "over.png")), Some(bytes!("3do", "tray.png")), None),
    (&["virtualboy"], bytes!("virtualboy", "rig.json"), bytes!("virtualboy", "base.png"), Some(bytes!("virtualboy", "over.png")), None, None),
    (&["pokemini"], bytes!("pokemini", "rig.json"), bytes!("pokemini", "base.png"), None, None, None),
    (&["fds"], bytes!("fds", "rig.json"), bytes!("fds", "base.png"), Some(bytes!("fds", "over.png")), None, None),
    (&["supergrafx"], bytes!("supergrafx", "rig.json"), bytes!("supergrafx", "base.png"), Some(bytes!("supergrafx", "over.png")), None, None),
    (&["sg-1000", "sg1000"], bytes!("sg-1000", "rig.json"), bytes!("sg-1000", "base.png"), Some(bytes!("sg-1000", "over.png")), None, None),
    (&["colecovision"], bytes!("colecovision", "rig.json"), bytes!("colecovision", "base.png"), Some(bytes!("colecovision", "over.png")), None, None),
    (&["vectrex"], bytes!("vectrex", "rig.json"), bytes!("vectrex", "base.png"), Some(bytes!("vectrex", "over.png")), None, None),
    (&["amiga", "amiga500", "amiga1200"], bytes!("amiga", "rig.json"), bytes!("amiga", "base.png"), Some(bytes!("amiga", "over.png")), None, None),
    (&["c64"], bytes!("c64", "rig.json"), bytes!("c64", "base.png"), Some(bytes!("c64", "over.png")), None, None),
    (&["zxspectrum"], bytes!("zxspectrum", "rig.json"), bytes!("zxspectrum", "base.png"), Some(bytes!("zxspectrum", "over.png")), None, None),
    (&["atari5200"], bytes!("atari5200", "rig.json"), bytes!("atari5200", "base.png"), Some(bytes!("atari5200", "over.png")), None, None),
    (&["atari800"], bytes!("atari800", "rig.json"), bytes!("atari800", "base.png"), Some(bytes!("atari800", "over.png")), None, None),
    (&["intellivision"], bytes!("intellivision", "rig.json"), bytes!("intellivision", "base.png"), Some(bytes!("intellivision", "over.png")), None, None),
    (&["psvita"], bytes!("psvita", "rig.json"), bytes!("psvita", "base.png"), None, None, None),
];

/// pocket-ui mini (`mini-rigs`): only the rigs of the systems the mini runs. A pixel-art rig's closed frame stands as its
/// base (the scene draws it from its frames alone, `insert_scene::Rigged::of_files`), so none of its photo layers is in
/// the binary; the systems without a pixel-art rig yet keep their photo rig, as in pocket-ui.
#[cfg(feature = "mini-rigs")]
const RIGS: &[Row] = &[
    (&["psx", "ps1", "playstation"], bytes!("psx", "rig.json"), bytes!("psx", "pixel_closed.png"), None, None, None),
    (&["snes", "sfc", "snesh", "satellaview", "sufami"], bytes!("snes", "rig.json"), bytes!("snes", "pixel_closed.png"), None, None, None),
    (&["snes-us"], bytes!("snes-us", "rig.json"), bytes!("snes-us", "pixel_closed.png"), None, None, None),
    (&["gba"], bytes!("gba", "rig.json"), bytes!("gba", "pixel_closed.png"), None, None, None),
    (&["gba-sp"], bytes!("gba-sp", "rig.json"), bytes!("gba-sp", "pixel_closed.png"), None, None, None),
    (&["gb"], bytes!("gb", "rig.json"), bytes!("gb", "pixel_closed.png"), None, None, None),
    (&["gbc"], bytes!("gbc", "rig.json"), bytes!("gbc", "pixel_closed.png"), None, None, None),
    (&["gamegear"], bytes!("gamegear", "rig.json"), bytes!("gamegear", "pixel_closed.png"), None, None, None),
    (&["megadrive", "genesis", "megadrive-japan"], bytes!("megadrive", "rig.json"), bytes!("megadrive", "pixel_closed.png"), None, None, None),
    (&["pcengine"], bytes!("pcengine", "rig.json"), bytes!("pcengine", "pixel_closed.png"), None, None, None),
    (&["mastersystem"], bytes!("mastersystem", "rig.json"), bytes!("mastersystem", "pixel_closed.png"), None, None, None),
    (&["nes"], bytes!("nes", "rig.json"), bytes!("nes", "pixel_closed.png"), None, None, None),
    (&["famicom"], bytes!("famicom", "rig.json"), bytes!("famicom", "pixel_closed.png"), None, None, None),
    (&["ngpc"], bytes!("ngpc", "rig.json"), bytes!("ngpc", "base.png"), None, None, None),
    (&["wonderswan", "wonderswancolor"], bytes!("wonderswan", "rig.json"), bytes!("wonderswan", "base.png"), None, None, None),
    (&["atari2600"], bytes!("atari2600", "rig.json"), bytes!("atari2600", "base.png"), Some(bytes!("atari2600", "over.png")), None, None),
    (&["atarilynx", "lynx"], bytes!("atarilynx", "rig.json"), bytes!("atarilynx", "base.png"), None, None, None),
    (&["virtualboy"], bytes!("virtualboy", "rig.json"), bytes!("virtualboy", "base.png"), Some(bytes!("virtualboy", "over.png")), None, None),
    (&["pokemini"], bytes!("pokemini", "rig.json"), bytes!("pokemini", "base.png"), None, None, None),
    (&["segacd", "megacd", "megacdjp"], bytes!("segacd", "rig.json"), bytes!("segacd", "base.png"), Some(bytes!("segacd", "over.png")), Some(bytes!("segacd", "tray.png")), None),
    (&["neogeo", "neogeoaes"], bytes!("neogeo", "rig.json"), bytes!("neogeo", "base.png"), Some(bytes!("neogeo", "over.png")), None, None),
];

/// Every compiled-in rig, by its first name.
pub fn rig_ids() -> impl Iterator<Item = &'static str> {
    RIGS.iter().map(|r| r.0[0])
}

/// The consoles that turn round from their front to their back first ([`Files::front`]).
#[cfg(not(feature = "mini-rigs"))]
const FRONTS: &[(&str, &[u8])] = &[("psp", bytes!("psp", "front.png"))];
#[cfg(feature = "mini-rigs")]
const FRONTS: &[(&str, &[u8])] = &[];

/// Compiled-in registered pixel-art multi-frame rigs (`closed`, `half`, `open`, optional `led`).
pub(crate) const PIXEL_FRAMES: &[(&str, (&[u8], &[u8], &[u8], Option<&[u8]>))] = &[
    ("psx", (bytes!("psx", "pixel_closed.png"), bytes!("psx", "pixel_half.png"), bytes!("psx", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("gamecube", (bytes!("gamecube", "pixel_closed.png"), bytes!("gamecube", "pixel_half.png"), bytes!("gamecube", "pixel_open.png"), None)),
    ("gba-sp", (bytes!("gba-sp", "pixel_closed.png"), bytes!("gba-sp", "pixel_half.png"), bytes!("gba-sp", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("saturn", (bytes!("saturn", "pixel_closed.png"), bytes!("saturn", "pixel_half.png"), bytes!("saturn", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("dreamcast", (bytes!("dreamcast", "pixel_closed.png"), bytes!("dreamcast", "pixel_half.png"), bytes!("dreamcast", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("ps2", (bytes!("ps2", "pixel_closed.png"), bytes!("ps2", "pixel_half.png"), bytes!("ps2", "pixel_open.png"), Some(bytes!("ps2", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("nds", (bytes!("nds", "pixel_closed.png"), bytes!("nds", "pixel_half.png"), bytes!("nds", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("3ds", (bytes!("3ds", "pixel_closed.png"), bytes!("3ds", "pixel_half.png"), bytes!("3ds", "pixel_open.png"), None)),
    #[cfg(not(feature = "mini-rigs"))]
    ("psp", (bytes!("psp", "pixel_closed.png"), bytes!("psp", "pixel_half.png"), bytes!("psp", "pixel_open.png"), None)),
    ("nes", (bytes!("nes", "pixel_closed.png"), bytes!("nes", "pixel_half.png"), bytes!("nes", "pixel_open.png"), Some(bytes!("nes", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("n64", (bytes!("n64", "pixel_closed.png"), bytes!("n64", "pixel_half.png"), bytes!("n64", "pixel_open.png"), Some(bytes!("n64", "pixel_led.png")))),
    ("snes", (bytes!("snes", "pixel_closed.png"), bytes!("snes", "pixel_half.png"), bytes!("snes", "pixel_open.png"), Some(bytes!("snes", "pixel_led.png")))),
    ("megadrive", (bytes!("megadrive", "pixel_closed.png"), bytes!("megadrive", "pixel_half.png"), bytes!("megadrive", "pixel_open.png"), Some(bytes!("megadrive", "pixel_led.png")))),
    ("gba", (bytes!("gba", "pixel_closed.png"), bytes!("gba", "pixel_half.png"), bytes!("gba", "pixel_open.png"), Some(bytes!("gba", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("wii", (bytes!("wii", "pixel_closed.png"), bytes!("wii", "pixel_half.png"), bytes!("wii", "pixel_open.png"), Some(bytes!("wii", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("ps3", (bytes!("ps3", "pixel_closed.png"), bytes!("ps3", "pixel_half.png"), bytes!("ps3", "pixel_open.png"), Some(bytes!("ps3", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("wiiu", (bytes!("wiiu", "pixel_closed.png"), bytes!("wiiu", "pixel_half.png"), bytes!("wiiu", "pixel_open.png"), Some(bytes!("wiiu", "pixel_led.png")))),
    ("gb", (bytes!("gb", "pixel_closed.png"), bytes!("gb", "pixel_half.png"), bytes!("gb", "pixel_open.png"), Some(bytes!("gb", "pixel_led.png")))),
    ("gbc", (bytes!("gbc", "pixel_closed.png"), bytes!("gbc", "pixel_half.png"), bytes!("gbc", "pixel_open.png"), Some(bytes!("gbc", "pixel_led.png")))),
    ("famicom", (bytes!("famicom", "pixel_closed.png"), bytes!("famicom", "pixel_half.png"), bytes!("famicom", "pixel_open.png"), Some(bytes!("famicom", "pixel_led.png")))),
    ("snes-us", (bytes!("snes-us", "pixel_closed.png"), bytes!("snes-us", "pixel_half.png"), bytes!("snes-us", "pixel_open.png"), Some(bytes!("snes-us", "pixel_led.png")))),
    ("mastersystem", (bytes!("mastersystem", "pixel_closed.png"), bytes!("mastersystem", "pixel_half.png"), bytes!("mastersystem", "pixel_open.png"), Some(bytes!("mastersystem", "pixel_led.png")))),
    ("gamegear", (bytes!("gamegear", "pixel_closed.png"), bytes!("gamegear", "pixel_half.png"), bytes!("gamegear", "pixel_open.png"), Some(bytes!("gamegear", "pixel_led.png")))),
    ("pcengine", (bytes!("pcengine", "pixel_closed.png"), bytes!("pcengine", "pixel_half.png"), bytes!("pcengine", "pixel_open.png"), Some(bytes!("pcengine", "pixel_led.png")))),
    #[cfg(not(feature = "mini-rigs"))]
    ("xbox", (bytes!("xbox", "pixel_closed.png"), bytes!("xbox", "pixel_half.png"), bytes!("xbox", "pixel_open.png"), Some(bytes!("xbox", "pixel_led.png")))),
];

/// A rig from `POCKETUI_RIG_ASSETS` (module doc).
fn from_disk(system: &str) -> Option<Files> {
    let dir = PathBuf::from(std::env::var_os("POCKETUI_RIG_ASSETS")?).join(system);
    let read = |f: &str| std::fs::read(dir.join(f)).ok().map(Cow::Owned);
    let json = read("rig.json")?;
    let pixel_frames = match (read("pixel_closed.png"), read("pixel_half.png"), read("pixel_open.png")) {
        (Some(closed), Some(half), Some(open)) => Some(PixelFrames { closed, half, open, led: read("pixel_led.png") }),
        _ => None,
    };
    Some(Files { rig: serde_json::from_slice(&json).ok()?, front: read("front.png"), base: read("base.png")?, over: read("over.png"), top: read("top.png").or_else(|| read("tray.png")), under: read("under.png"), pixel_frames })
}

/// Which rig a game goes into: a US SNES cartridge fits the US console only; the Famicom has its own top-loader rig
/// (distinct from the front-loading NES), and the TurboGrafx-16 has its own HuCard rig via `system_art::picture_id`.
/// None when the console's rig is made for another medium than the game's ([`takes`]): the CD32 shares the Amiga's
/// picture, not its disk drive.
pub fn rig_id(system: &str, game: Game) -> Option<&str> {
    let id = if game == Game::SnesUs {
        "snes-us"
    } else if system == "famicom" {
        "famicom"
    } else {
        crate::system_art::picture_id(system)
    };
    takes(id, game).then_some(id)
}

/// Whether rig `id`'s slot takes `game`: a computer's rig is its drive, deck or cartridge slot and takes only that
/// medium (the Amiga's drive a 3.5-inch disk, never the CD32's disc; the C64's 1541 a 5.25-inch one; the +2's deck a
/// tape; the Atari 800's slot a cartridge, not its disk images). Every console's rig takes its games.
pub fn takes(id: &str, game: Game) -> bool {
    match id {
        "amiga" => game == Game::Floppy35,
        "c64" => game == Game::Floppy525,
        "zxspectrum" => game == Game::Tape,
        "atari800" => game == Game::Cart,
        _ => true,
    }
}

/// The light a handheld's display ends in (0xRRGGBB), from its console's picture, as the launch scene lights it and the
/// game's picture comes up out of it (`crt_on`); None for a system without a lit display of its own in a rig.
pub fn light_of(system: &str, game: Game) -> Option<u32> {
    files(system, game)?.rig.any_display().map(|d| d.lit)
}

/// A front's glass while the console is off (`Rig::front_display`; the PSP's picture has it light, as if on): a dark tint,
/// the picture's own pixel kept a little (40 of 255).
pub fn glass_off(p: u32) -> u32 {
    0xff00_0000 | crate::gfx::mix(0x16181c, p & 0xff_ffff, 40)
}

/// A game's console turns round to its back for it and back to its front to light its display (`pose_of`, the PSP).
pub fn turns_back(system: &str, game: Game) -> bool {
    files(system, game).is_some_and(|f| f.front.is_some() && f.rig.front_display.is_some())
}

/// A game's rig has a lid, tray or door to shut after the medium is in (the launch splits its sound for that, and the way
/// back starts with it shut).
pub fn takes_disc(system: &str, game: Game) -> bool {
    moving_kind(system, game).is_some()
}

/// The moving part of a console's rig, when it has one.
pub fn moving_kind(system: &str, game: Game) -> Option<Kind> {
    files(system, game).map(|f| f.rig.kind()).filter(|&kind| kind != Kind::Cart)
}

/// Whether `system`'s rig has its slot behind the console (`Rig::behind`), or `None` when the system has no rig.
pub fn is_behind(system: &str, game: Game) -> Option<bool> {
    let id = rig_id(system, game)?;
    if std::env::var_os("POCKETUI_RIG_ASSETS").is_some() {
        if let Some(f) = from_disk(id) {
            return Some(f.rig.behind);
        }
    }
    static TABLE: std::sync::OnceLock<Vec<(&'static [&'static str], bool)>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        RIGS.iter()
            .map(|r| (r.0, serde_json::from_slice::<Rig>(r.1).is_ok_and(|rig| rig.behind)))
            .collect()
    });
    table.iter().find(|(names, _)| names.contains(&id)).map(|(_, behind)| *behind)
}

/// Whether `system`'s rig inserts from the console's lower edge (`Rig::bottom_slot`).
pub fn is_bottom_slot(system: &str, game: Game) -> bool {
    let Some(id) = rig_id(system, game) else { return false };
    if std::env::var_os("POCKETUI_RIG_ASSETS").is_some() {
        if let Some(f) = from_disk(id) {
            return f.rig.bottom_slot;
        }
    }
    static TABLE: std::sync::OnceLock<Vec<(&'static [&'static str], bool)>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        RIGS.iter()
            .map(|r| (r.0, serde_json::from_slice::<Rig>(r.1).is_ok_and(|rig| rig.bottom_slot)))
            .collect()
    });
    table.iter().find(|(names, _)| names.contains(&id)).is_some_and(|(_, bottom)| *bottom)
}

/// A game's rig, if its console has one.
pub fn files(system: &str, game: Game) -> Option<Files> {
    let id = rig_id(system, game)?;
    if let Some(f) = from_disk(id) {
        return Some(f);
    }
    // The console in the colour the player chose (Console page, Left/Right): the same rig, its own base picture.
    let coloured = crate::system_art::colour_rig(system).filter(|_| id == crate::system_art::picture_id(system));
    files_of(id, coloured)
}

/// Whether `system` has a registered pixel-art multi-frame rig (`pixel_rig` in `rig.json` plus its frames).
/// Legacy photo-cutout rigs return `false`, so the dual-screen console deck keeps its unified pixel-art look.
pub fn is_pixel_rig(system: &str, game: Game) -> bool {
    files(system, game).is_some_and(|f| f.rig.pixel_rig.is_some() && f.pixel_frames.is_some())
}

/// The handhelds' rigs: their display shows the game on the deck (`insert_scene::Rigged::display_frame`).
pub const HANDHELD_RIGS: [&str; 13] = ["gb", "gbc", "gba", "gba-sp", "nds", "3ds", "gamegear", "psp", "psvita", "ngpc", "wonderswan", "atarilynx", "pokemini"];

/// Whether `system` should use its rig on the lower dual-screen console deck: every multi-frame pixel-art rig,
/// every handheld rig in every colour (with its live display lit on the deck), and every single-base layered
/// pixel-art console rig without a dedicated desk sprite slot (`!desk_sprite`). The deck and the shelf start
/// draw one rig, one seat and one slot for all of them.
pub fn is_desk_pixel_rig(system: &str, game: Game) -> bool {
    let handheld = rig_id(system, game).is_some_and(|id| HANDHELD_RIGS.contains(&id));
    let Some(f) = files(system, game) else { return false };
    handheld
        || (f.rig.pixel_rig.is_some() && f.pixel_frames.is_some())
        || (f.rig.pixel_rig.is_none() && f.rig.any_display().is_none() && !f.rig.desk_sprite)
}

/// Extra art-pixel headroom above `y = 0` of a layered rig's `base.png` needed for its hovering or seated
/// medium and opening lid so the dual-screen console deck never clips the top edge of the panel.
/// Multi-frame `pixel_frames` rigs already bake open-lid headroom into their canvas and return `0.0`.
pub fn headroom_art(system: &str, game: Game, in_flight: bool) -> f32 {
    let Some(f) = files(system, game) else { return 0.0 };
    if f.rig.pixel_rig.is_some() && f.pixel_frames.is_some() {
        return 0.0;
    }
    let s = f.rig.seat;
    let half_h = s.u.1.abs() + s.v.1.abs();
    let mut above = 0.0f32;
    if in_flight {
        above = above.max(-(s.hover.1 - half_h)).max(-(s.at.1 - half_h));
        if let Mech::Lid(l) | Mech::Door(l) = f.rig.mech() {
            let th = l.open_deg.to_radians();
            let lid_top = l.hinge.0.1.min(l.hinge.1.1) + l.tuck + l.up.1 * th.sin();
            above = above.max(-lid_top);
        }
    } else if f.rig.kind() == Kind::Cart {
        above = above.max(-(s.at.1 - half_h));
    }
    above
}

/// Width and height of a rig's active base picture in art pixels, read from its PNG header without decoding.
pub fn base_size(system: &str, game: Game) -> Option<(u32, u32)> {
    let f = files(system, game)?;
    let bytes = match (&f.rig.pixel_rig, &f.pixel_frames) {
        (Some(_), Some(pf)) => pf.closed.as_ref(),
        _ => f.base.as_ref(),
    };
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// The compiled-in rig `id` (a name of `RIGS`), in the colour `coloured` (its base and layers) or the original.
pub fn files_of(id: &str, coloured: Option<(&'static [u8], crate::system_art::RigLayers)>) -> Option<Files> {
    let r = RIGS.iter().find(|r| r.0.contains(&id))?;
    let has_colour = coloured.is_some();
    let (base, layers) = coloured.unwrap_or((r.2, Default::default()));
    let front = layers.front.or_else(|| FRONTS.iter().find(|f| f.0 == r.0[0]).map(|f| f.1)).map(Cow::Borrowed);
    // A colour of a pixel-art rig brings its own frames; a colour of a photo rig keeps that rig's layers.
    let pixel_frames = match layers.pixel {
        Some([c, h, o]) => Some(PixelFrames { closed: Cow::Borrowed(c), half: Cow::Borrowed(h), open: Cow::Borrowed(o), led: layers.pixel_led.map(Cow::Borrowed) }),
        None if has_colour => None,
        None => PIXEL_FRAMES.iter().find(|f| f.0 == r.0[0]).map(|(_, (c, h, o, l))| PixelFrames {
            closed: Cow::Borrowed(c),
            half: Cow::Borrowed(h),
            open: Cow::Borrowed(o),
            led: l.map(Cow::Borrowed),
        }),
    };
    Some(Files {
        rig: serde_json::from_slice(r.1).ok()?,
        front,
        base: Cow::Borrowed(base),
        over: layers.over.or(r.3).map(Cow::Borrowed),
        top: layers.top.or(r.4).map(Cow::Borrowed),
        under: layers.under.or(r.5).map(Cow::Borrowed),
        pixel_frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cabinet::INSERT_COZY;

    fn at(kind: Kind, ms: u64) -> Pose {
        pose(kind, Duration::from_millis(ms))
    }

    const KINDS: [Kind; 4] = [Kind::Lid, Kind::Tray, Kind::Cart, Kind::Door];

    #[test]
    fn the_medium_is_in_with_its_sound_rests_and_a_lid_shuts_with_the_clunk() {
        let in_ms = IN_AT_COZY.as_millis() as u64;
        for kind in KINDS {
            assert!(at(kind, in_ms - 40).landed == 0.0 && at(kind, in_ms).landed == 1.0, "{kind:?}");
            assert_eq!(at(kind, in_ms).drop, 1.0, "{kind:?}");
        }
        let shut = in_ms + SHUT_AFTER.as_millis() as u64;
        for kind in [Kind::Lid, Kind::Tray, Kind::Door] {
            assert!(at(kind, in_ms - 300).open > 0.95, "{kind:?}: open before the disc is down");
            assert!(at(kind, in_ms + 60).open > 0.95, "{kind:?}: still open while the disc rests");
            assert!(at(kind, shut).open.abs() < 0.01, "{kind:?}: {:?}", at(kind, shut));
        }
        // Its light comes on with the clunk, never while the lid, tray or door still moves.
        for kind in [Kind::Lid, Kind::Tray, Kind::Door] {
            assert_eq!(at(kind, shut - 1).led, 0.0, "{kind:?}: lit before it is shut");
            assert!(at(kind, shut + 50).led >= 1.0, "{kind:?}: lit soon after the clunk, before the launch fade darkens it");
        }
        // The launch fade runs after the clunk, and the game's window comes when the fade is done (`launch_fade_at`).
        let fade_starts = crate::cabinet::FADE_AT_COZY.as_millis() as u64 + 250 * 55 / 100;
        assert!(fade_starts >= shut, "{fade_starts} {shut}");
    }

    #[test]
    fn everything_is_still_by_the_end_of_the_animation() {
        let end = INSERT_COZY.as_millis() as u64;
        for kind in KINDS {
            let p = at(kind, end);
            assert!(p.open.abs() < 0.002 && p.settle.abs() < 0.05 && p.dip.abs() < 0.05 && p.squash.abs() < 0.01, "{kind:?}: {p:?}");
            assert_eq!(p.led, 1.0);
        }
    }

    #[test]
    fn the_medium_moves_only_one_way_until_it_is_in() {
        for kind in KINDS {
            let mut last = Pose::default();
            for ms in (0..=IN_AT_COZY.as_millis() as u64).step_by(8) {
                let p = at(kind, ms);
                assert!(p.out >= last.out && p.fly >= last.fly && p.drop >= last.drop, "{kind:?} at {ms}");
                last = p;
            }
        }
    }

    /// The rigs whose medium lies flat and slides into a slot in a front or a side seen turned (`a_cartridge_sits_in_the_middle_of_its_slot`).
    const FLAT_IN_A_FRONT: [&str; 3] = ["fds", "supergrafx", "vectrex"];

    #[test]
    fn a_cartridge_sits_in_the_middle_of_its_slot() {
        for r in RIGS {
            let f = files_of(r.0[0], None).expect(r.0[0]);
            if f.rig.kind() != Kind::Cart {
                continue;
            }
            let s = f.rig.seat;
            let (a, b) = s.slot.unwrap_or_else(|| panic!("{}: its slot is measured in rig.json", r.0[0]));
            let mid = lerp(a, b, 0.5);
            // Along the slot, from its middle to the medium's: under a pixel of the art.
            let axis = sub(b, a);
            let off = if f.rig.bottom_slot || f.rig.turns || (s.flat && cross(axis, s.v).abs() > cross(axis, s.u).abs()) {
                // Oblique front slots (SP, PS3, Wii U) and turned media (1541, Intellivision) project depth along the
                // medium's depth axis to the mouth rather than assuming perpendicular screen axes.
                cross(sub(s.at, mid), s.v) / cross(axis, s.v) * axis.0.hypot(axis.1)
            } else if FLAT_IN_A_FRONT.contains(&r.0[0]) {
                // A medium lying flat goes into a slot in a front or a side seen turned: the picture shows its way in at a
                // slant to the slot. Where its way crosses the slot is the slot's middle.
                let way = sub(s.at, s.hover);
                cross(sub(s.at, mid), way) / cross(axis, way) * axis.0.hypot(axis.1)
            } else {
                ((s.at.0 - mid.0) * axis.0 + (s.at.1 - mid.1) * axis.1) / axis.0.hypot(axis.1)
            };
            assert!(off.abs() <= 1.0, "{}: {off:.2} art pixels off the slot's middle", r.0[0]);
            // And it fills no more than its slot.
            assert!(s.u.0.hypot(s.u.1) * 2.0 <= axis.0.hypot(axis.1) + 2.0, "{}: wider than its slot", r.0[0]);
        }
    }

    #[test]
    fn every_insert_uses_the_real_slot_direction_and_label_side() {
        // Independently reviewed hardware expectations: screen coordinates of travel from hover
        // to seat, rear occlusion, and which face a player in front of the console sees.
        let expected = [
            ("psx", Kind::Lid, false, (0, 1), false),
            // Laid on its open tray from above (03.12., review: it came from below the tray, at the floor, and slid up onto it).
            ("ps2", Kind::Tray, false, (0, 1), false),
            ("gamecube", Kind::Lid, false, (-1, 1), false),
            ("snes", Kind::Cart, false, (0, 1), false),
            ("snes-us", Kind::Cart, false, (0, 1), false),
            ("gba", Kind::Cart, true, (-1, 1), true),
            ("gba-sp", Kind::Cart, false, (1, -1), true),
            ("gb", Kind::Cart, true, (-1, 1), true),
            ("gbc", Kind::Cart, true, (-1, 1), true),
            ("gamegear", Kind::Cart, true, (-1, 1), true),
            // Turned round to its back: the UMD slides down into its open cover, label out (PSP-1000 manual).
            ("psp", Kind::Lid, false, (0, 1), false),
            ("mastersystem", Kind::Cart, false, (0, 1), false),
            // The HuCard slides in from the front, lying on the slot's ramp, up and right on the picture.
            ("pcengine", Kind::Cart, false, (1, -1), false),
            ("n64", Kind::Cart, false, (0, 1), false),
            ("megadrive", Kind::Cart, false, (0, 1), false),
            ("dreamcast", Kind::Lid, false, (0, 1), false),
            ("saturn", Kind::Lid, false, (0, 1), false),
            ("xbox", Kind::Tray, false, (0, 1), false),
            ("nds", Kind::Cart, true, (-1, 1), true),
            ("3ds", Kind::Cart, true, (-1, 1), true),
            // The Neo Geo Pocket's cartridge goes into the top at the back, label to the back, like the GBA's.
            ("ngpc", Kind::Cart, true, (-1, 1), true),
            ("wii", Kind::Cart, false, (1, 1), false),
            // Front slot-in Blu-ray / optical drives: disc slides in flat, up and right into the front mouth.
            ("ps3", Kind::Cart, false, (1, -1), false),
            ("wiiu", Kind::Cart, false, (1, -1), false),
            // Slid in towards the back (up and right on the picture), then pressed down: checked below.
            ("nes", Kind::Door, false, (1, -1), false),
            // The GoldStar 3DO: the disc is laid on its tray, out of the slit under the drawer front, from above.
            ("3do", Kind::Tray, false, (0, 1), false),
            // The Virtual Boy's Game Pak goes up into the slot under the front of its visor, contacts first.
            ("virtualboy", Kind::Cart, false, (0, -1), false),
            // The Pokemon mini's cartridge goes down into its top at the back, label to the back, like the Game Boy's.
            ("pokemini", Kind::Cart, true, (-1, 1), true),
            // The Disk System's Quick Disk slides flat into its drive's front slot, read window first, label up.
            ("fds", Kind::Cart, false, (1, -1), false),
            // The SuperGrafx's HuCard slides flat into the slot in its front, contacts first, label up.
            ("supergrafx", Kind::Cart, false, (-1, -1), false),
            // The SG-1000's and the ColecoVision's cartridges go straight down into the slot in their top, label to the front.
            ("sg-1000", Kind::Cart, false, (0, 1), false),
            ("colecovision", Kind::Cart, false, (0, 1), false),
            // The Vectrex's cartridge slides flat into the slot low in its right side, label up (its games' manuals).
            ("vectrex", Kind::Cart, false, (-1, -1), false),
            // The AES's big cartridge goes straight down into the slot in its top, label to the front.
            ("neogeo", Kind::Cart, false, (0, 1), false),
            // The Lynx's card and the WonderSwan's cartridge go into the back from above, label to the back (manuals).
            ("atarilynx", Kind::Cart, true, (-1, 1), true),
            ("wonderswan", Kind::Cart, true, (-1, 1), true),
            // Top-loader Famicom: straight down into the top slot, label to the front.
            ("famicom", Kind::Cart, false, (0, 1), false),
            // TurboGrafx-16: HuCard slides in from the front up-right on the slot ramp, contacts first, label up.
            ("tg16", Kind::Cart, false, (1, -1), false),
            // Retro DOS PC: 3.5-inch floppy slides straight up from the front into the drive bay, shutter first.
            ("pc", Kind::Cart, false, (0, -1), false),
            // Sega CD Model 1: disc drops flat onto the extended front tray.
            ("segacd", Kind::Tray, false, (0, 1), false),
            // Neo Geo CD top-loader: disc drops flat onto the spindle under the open lid.
            ("neocd", Kind::Lid, false, (0, 1), false),
            // Top-slot cartridges and the CD-ROM2 top-loading disc lid.
            ("atari2600", Kind::Cart, false, (0, 1), false),
            ("atari7800", Kind::Cart, false, (0, 1), false),
            ("atarijaguar", Kind::Cart, false, (0, 1), false),
            ("pcenginecd", Kind::Lid, false, (0, 1), false),
            ("sega32x", Kind::Cart, false, (0, 1), false),
            // The Amiga 500's drive is in its right side (edge on in the picture): the disk lies flat, shutter first, to the left.
            ("amiga", Kind::Cart, false, (-1, 0), false),
            // The 1541's slit in its front: the disk lies flat, label up, window first, away from the player (up and right).
            ("c64", Kind::Cart, false, (1, -1), false),
            // The +2's Datacorder: the tape goes down into its door, the open tape edge first, label to the front.
            ("zxspectrum", Kind::Cart, false, (0, 1), false),
            // The 5200's slot in the middle of its top and the Atari 800's under its hatch: straight down, label to the front.
            ("atari5200", Kind::Cart, false, (0, 1), false),
            ("atari800", Kind::Cart, false, (0, 1), false),
            // The Intellivision's slot is in its right end: flat, label up, contacts first, along the console's length.
            ("intellivision", Kind::Cart, false, (-1, -1), false),
            // The Vita's card slot is in its top edge, left of the middle: down behind it, its label to the front.
            ("psvita", Kind::Cart, true, (-1, 1), false),
        ];
        assert_eq!(expected.len(), RIGS.len(), "review hardware expectations for new rigs");
        for (system, kind, behind, direction, back) in expected {
            let f = files_of(system, None).expect(system);
            let r = f.rig;
            assert_eq!(r.kind(), kind, "{system}: mechanism");
            assert_eq!(r.behind, behind, "{system}: slot at the back versus on the top/front");
            if system == "gba-sp" {
                let lid = r.clamshell.expect("SP screen must open before its cartridge enters");
                assert!(f.top.is_some() && f.under.is_some(), "SP needs both photographed faces of its screen panel");
                // Both panel PNGs share the lower shell's canvas. Through the whole opening,
                // the photographed hinge endpoints must remain attached to the lower shell.
                for opening in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let m = lid.map(opening);
                    for h in [lid.hinge.0, lid.hinge.1] {
                        let p = add(m.o, add(mul(m.u, h.0), mul(m.v, h.1)));
                        assert!(sub(p,h).0.hypot(sub(p,h).1) < 0.01, "SP screen detaches from its hinge at {opening}");
                    }
                }
            }
            if let Some((a, b)) = r.seat.slot {
                let base = crate::system_art::decode(&f.base).unwrap();
                let y = (a.1 + b.1) / 2.0 / base.h as f32;
                let range = match system {
                    "gb" | "gbc" | "gamegear" | "pokemini" => 0.0..0.12,
                    "gba" => 0.0..0.30,
                    "gba-sp" => 0.65..0.90, // lower front edge; label faces the underside
                    "nds" | "3ds" => 0.35..0.65, // rear of the lower half, beside the hinge
                    "wii" => 0.30..0.65, // vertical slot on the front face
                    "pc" => 0.55..0.75, // 3.5-inch floppy drive bay below the monitor
                    "fds" => 0.60..0.85, // the drive's front slot under the Famicom
                    "vectrex" => 0.70..0.90, // the side slot low on the right
                    "supergrafx" | "colecovision" => 0.45..0.70, // the front slot on a low box; the top slot by its front edge
                    "c64" => 0.40..0.70, // the 1541's slit, low in its front beside the C64
                    "intellivision" => 0.45..0.80, // in its right end, half way up its side
                    "psvita" => 0.0..0.12, // its top edge
                    "ps3" | "wiiu" => 0.55..0.80, // horizontal slot-in drive on the front face
                    _ => 0.10..0.55, // cartridge slot on the console's upper surface
                };
                assert!(range.contains(&y), "{system}: slot must stay on its physical side of the photographed console ({y})");
            }
            let mut previous = r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(kind, 900), 1.0).at;
            // A front-loader's cartridge slides in until it is pressed down (that part is checked in its own test).
            let last = if kind == Kind::Door { IN_AT_COZY.as_millis() as u64 - PRESS_MS as u64 } else { 1200 };
            for ms in (920..=last).step_by(20) {
                let m = r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(kind, ms), 1.0);
                let delta = sub(m.at, previous);
                for (d, sign) in [(delta.0, direction.0), (delta.1, direction.1)] {
                    assert!(if sign == 0 { d.abs() < 0.01 } else { d * sign as f32 > 0.0 }, "{system} at {ms}: travelling {delta:?}, expected {direction:?}");
                }
                assert_eq!(m.back, back, "{system} at {ms}: label must face away on a front-view rear-slot handheld");
                assert!(cross(m.u, m.v) > 0.0, "{system}: artwork must stay upright, without mirroring");
                previous = m.at;
            }
            if kind == Kind::Door {
                let travel = sub(sub(r.seat.at, r.seat.press), r.seat.hover);
                assert!(travel.0 * r.seat.v.0 + travel.1 * r.seat.v.1 > 0.0, "{system}: connector end must lead");
            }
            if matches!(system, "pcengine" | "tg16" | "pc" | "supergrafx" | "fds" | "amiga" | "ps3" | "wiiu") {
                // Front-entering flat media (HuCard, 3.5-inch floppy, Quick Disk, PS3 Blu-ray, Wii U disc): approach from the front (or side for Amiga), label up.
                let travel = sub(r.seat.at, r.seat.hover);
                assert!(travel.0 * r.seat.v.0 + travel.1 * r.seat.v.1 < 0.0, "{system}: front edge leads");
                let (a, b) = r.seat.slot.unwrap();
                assert!(cross(sub(b, a), travel) < 0.0, "{system}: from the front");
            } else if kind == Kind::Cart && system != "wii" {
                let travel = sub(r.seat.at, r.seat.hover);
                assert!(travel.0 * r.seat.v.0 + travel.1 * r.seat.v.1 > 0.0, "{system}: connector end must lead");
                let (a, b) = r.seat.slot.unwrap();
                let below = matches!(system, "gba-sp" | "virtualboy");
                assert_eq!(r.bottom_slot, below, "{system}: Nintendo's upper/bottom slot");
                assert!(cross(sub(b, a), travel) * if below { -1.0 } else { 1.0 } > 0.0, "{system}: enter from the physical slot side");
            }
        }
    }

    #[test]
    fn the_label_turns_only_after_leaving_the_case_and_is_away_before_insertion() {
        for (system, away) in [("gb", true), ("gbh", true), ("gbc", true), ("gbch", true), ("gba", true), ("gbah", true), ("gba-sp", true), ("nds", true), ("gamegear", true), ("3ds", true), ("ngp", true), ("ngpc", true), ("snes", false), ("n64", false), ("psx", false)] {
            assert_eq!(label_away(system), away, "{system}: plain animation has the same physical face");
            assert_eq!(face_at(away, 0.0), (1.0, false), "{system}: label beside the case");
            assert_eq!(face_at(away, 1.0), (1.0, away), "{system}: seated face");
        }
        let (edge, _) = face_at(true, 0.5);
        assert!(edge < 0.001, "the cartridge turns through its edge rather than changing pictures face-on");
        assert!(!label_away("gbasp"), "SP is a different bottom-slot console, never treated as the AGB-001");
    }

    #[test]
    fn the_cartridge_turns_its_label_away_exactly_where_the_rig_says_so() {
        // 15.11.: the Neo Geo Pocket's rig said `label_away`, the function the scene asks (`label_away`) did not know it: its cartridge
        // went in showing its label. Two lists said the same thing; now one says it and this test holds the other to it.
        for r in RIGS {
            let id = r.0[0];
            let f = files_of(id, None).expect(id);
            assert_eq!(label_away(id), f.rig.label_away, "{id}: the rig's flag and `label_away` agree");
        }
    }

    /// How far a rig's medium sits from the console's own middle, art pixels across (in its own axes): the console's outline
    /// runs from this much to that in the rows its picture has them.
    fn off_body_centre(system: &str) -> f32 {
        let f = files(system, Game::Disc).expect(system);
        let b = crate::system_art::decode(&f.base).expect("base");
        let s = f.rig.seat;
        let det = cross(s.u, s.v);
        let across = |p: V| cross(p, s.v) / det * s.u.0.hypot(s.u.1);
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for y in 0..b.h {
            for x in 0..b.w {
                if b.px[(y * b.w + x) as usize] >> 24 == 255 {
                    let a = across((x as f32, y as f32));
                    lo = lo.min(a);
                    hi = hi.max(a);
                }
            }
        }
        across(s.at) - (lo + hi) / 2.0
    }

    #[test]
    fn a_handheld_s_cartridge_is_on_the_console_s_middle() {
        // The GBA's stood 17.5 art pixels (35 on the screen) to the left of its console. Its slot is behind its screen's
        // middle (`console_deck`'s `every_handheld_rig_and_colour_…`): the Game Boy Color's photo is seen three-quarter,
        // its right side beside its face, so its screen's middle is a little left of its outline's.
        for (system, near) in [("gba", 2.0), ("gb", 2.0), ("gbc", 3.0)] {
            let off = off_body_centre(system);
            assert!(off.abs() <= near, "{system}: {off:.1} art pixels off the console's middle");
        }
        // The Game Gear's photo is turned and much nearer at its right: across its whole height its outline leans, so its
        // middle is measured where the slot is, over the top half of its outline.
        let f = files("gamegear", Game::GameGear).expect("gamegear");
        let b = crate::system_art::decode(&f.base).unwrap();
        let cols: Vec<u32> = (0..b.w).filter(|x| (0..b.h / 2).any(|y| b.px[(y * b.w + x) as usize] >> 24 == 255)).collect();
        let middle = (cols[0] + cols[cols.len() - 1] + 1) as f32 / 2.0;
        assert!((f.rig.seat.at.0 - middle).abs() <= 3.0, "gamegear: {} against its middle {middle}", f.rig.seat.at.0);
    }

    #[test]
    fn pixel_chassis_stays_locked_outside_the_moving_parts() {
        for &(id, (closed, half, open, led)) in PIXEL_FRAMES {
            // Moving lid, slot, screen and power light envelopes in the registered canvas.
            // A clamshell reveals its entire control surface. Its feet must stay planted.
            let fixed = |x: u32, y: u32| match id {
                "3ds" => y >= 196,
                "nds" => y >= 191,
                "gba-sp" => y >= 216,
                "psp" => y >= 151,
                "gamecube" => y >= 133,
                "dreamcast" => x < 97 || y >= 118,
                "saturn" => x < 99 || y >= 128,
                "psx" => y >= 112,
                "ps2" => x < 106 || x > 239 || y < 77,
                "xbox" => x < 48 || x > 128 || y < 62,
                "ps3" => x < 108 || y < 68,
                "wiiu" => x < 95 || y < 50,
                "wii" => x < 123 || y >= 147,
                "pcengine" => x < 97 || x > 184 || y >= 130,
                "nes" => x < 87 || x > 174 || y >= 87,
                "gb" | "gbc" => y >= 170,
                "gba" => y >= 120,
                "gamegear" => y >= 140,
                "famicom" | "mastersystem" | "megadrive" | "snes" | "snes-us" | "n64" => x < 100 || y >= 96,
                _ => panic!("missing mechanism for {id}"),
            };
            let base = crate::system_art::decode(closed).unwrap();
            for frame in [half, open].into_iter().chain(led) {
                let other = crate::system_art::decode(frame).unwrap();
                assert_eq!((base.w, base.h), (other.w, other.h), "{id}");
                let changed = base.px.iter().zip(&other.px).enumerate().filter(|(i, (a, b))| {
                    a != b && fixed(*i as u32 % base.w, *i as u32 / base.w)
                }).count();
                assert_eq!(changed, 0, "{id}: stationary pixels changed");
            }
        }
    }

    #[test]
    fn pixel_sources_have_clean_edges_before_decoding() {
        for &(id, (closed, half, open, led)) in PIXEL_FRAMES {
            for frame in [closed, half, open].into_iter().chain(led) {
                crate::system_art::check_pixel_source(id, frame);
            }
        }
    }

    /// All of a rig's pictures in memory at once, at the size they are held.
    fn bytes_held(f: &Files) -> usize {
        // Decode the selected path at twice native size. Pixel frames replace the
        // legacy layers and may also retain a display mask or a lit empty slot.
        let rig = crate::insert_scene::Rigged::of_files(f.clone(), 2.0).expect("decoded rig");
        if let Some(frames) = &f.pixel_frames {
            let frame = crate::system_art::decode(&frames.closed).unwrap();
            let minimum = (3 + usize::from(frames.led.is_some())) * (frame.w * frame.h) as usize * 16;
            assert!(rig.image_bytes(false) >= minimum, "missing pixel frame storage");
        }
        rig.image_bytes(false)
    }

    #[test]
    fn every_rig_reads_and_stays_small_and_real() {
        for r in RIGS {
            let f = files_of(r.0[0], None).expect(r.0[0]);
            let base = crate::system_art::decode(&f.base).expect("base");
            for over in f.over.iter() {
                let o = crate::system_art::decode(over).expect("over");
                assert_eq!((o.w, o.h), (base.w, base.h), "{}: over has the base's size", r.0[0]);
            }
            assert!(bytes_held(&f) <= 6 << 20, "{}: {} bytes", r.0[0], bytes_held(&f));
            match f.rig.mech() {
                Mech::Lid(_) | Mech::Door(_) => assert!(f.top.is_some() && f.under.is_some(), "{}", r.0[0]),
                Mech::Tray(_) => assert!(f.top.is_some(), "{}", r.0[0]),
                Mech::Fixed => {}
            }
            // A lid's underside is plastic: the photo's white backdrop showed as a pale blade when it stood open.
            if let Some(under) = f.under.as_ref().and_then(|d| crate::system_art::decode(d)) {
                let white = under.px.iter().filter(|p| **p >> 24 == 255 && (0..3).all(|k| (**p >> (8 * k) & 0xff) > 225)).count();
                assert!(white * 100 <= under.px.iter().filter(|p| **p >> 24 == 255).count(), "{}: {white} white pixels on its lid's underside", r.0[0]);
            }
            // It lies inside the picture (a tray's: all the way out).
            let s = f.rig.seat;
            assert!(s.at.0 > 0.0 && s.at.0 < base.w as f32 && s.at.1 > 0.0 && s.at.1 < base.h as f32 + 200.0, "{}", r.0[0]);
        }
    }

    /// The scenes made from photos on 2026-11-11 (the animation ideas, place 1): each has its own console and
    /// mechanism, never the plain animation's fallback.
    const PHOTO_SCENES_1111: [(&str, &str, Kind); 7] = [
        ("nes", "Super Mario Bros. 3 (USA).nes", Kind::Door),
        ("gbc", "Pokemon - Crystal Version (USA, Europe).gbc", Kind::Cart),
        ("psp", "Lumines (USA).iso", Kind::Lid),
        ("mastersystem", "Alex Kidd in Miracle World (USA, Europe).sms", Kind::Cart),
        ("gamegear", "Sonic The Hedgehog (World).gg", Kind::Cart),
        ("pcengine", "PC Genjin (Japan).pce", Kind::Cart),
        ("3ds", "Legend of Zelda, The - Ocarina of Time 3D (USA) (En,Fr,Es).3ds", Kind::Cart),
    ];

    #[test]
    fn every_new_scene_has_its_own_console_and_mechanism_not_the_plain_fallback() {
        for (system, rom, kind) in PHOTO_SCENES_1111 {
            let game = Game::of(system, rom);
            let f = files(system, game).unwrap_or_else(|| panic!("{system}: no rig, the plain animation would show"));
            assert_eq!(f.rig.kind(), kind, "{system}");
            let base = crate::system_art::decode(&f.base).expect(system);
            assert!(base.w >= 120 && base.h >= 80 && base.w <= 320 && base.h <= 300, "{system}: {}x{} art pixels (a PSP is wide and flat)", base.w, base.h);
            let opaque = base.px.iter().filter(|p| **p >> 24 == 255).count();
            assert!(opaque * 3 > (base.w * base.h) as usize, "{system}: a console, not an empty picture");
        }
    }

    #[test]
    fn the_psp_turns_round_calmly_to_its_back_and_its_umd_slides_into_the_open_cover_label_out() {
        let f = files("psp", Game::Umd).expect("psp: a rig, not the plain animation");
        let r = f.rig;
        let base = crate::system_art::decode(&f.base).unwrap();
        let front = crate::system_art::decode(f.front.as_deref().expect("its front, to turn from")).expect("front");
        // Seen straight from behind and from the front, as large as the GBA's and DS's consoles (290 art pixels across).
        assert!(base.w >= 270 && front.w >= 270 && (base.w as i32 - front.w as i32).abs() <= 4, "{}x{} / {}x{}", base.w, base.h, front.w, front.h);
        // It starts on its front and has turned round, calmly (at least the game box's 280 ms), before its UMD flies over.
        assert_eq!(at(Kind::Lid, 0).face, 0.0);
        assert!(TURN_MS.1 - TURN_MS.0 >= 280.0, "a calm turn");
        let mut last = 0.0;
        for ms in (0..=600).step_by(10) {
            let p = at(Kind::Lid, ms);
            assert!(p.face >= last, "turning one way only at {ms}");
            last = p.face;
        }
        assert_eq!(at(Kind::Lid, TURN_MS.1 as u64).face, 1.0);
        assert!(at(Kind::Lid, 900).fly >= 1.0 && at(Kind::Lid, 900).face == 1.0);
        // Eased at both ends: its first and last tenth turn less than a fortieth each.
        let t = |frac: f32| at(Kind::Lid, (TURN_MS.0 + frac * (TURN_MS.1 - TURN_MS.0)) as u64).face;
        assert!(t(0.1) < 0.04 && t(0.9) > 0.96, "{} {}", t(0.1), t(0.9));
        // The cover: open a little (the UMD slides in behind it), shut with the clunk; it stays attached to its hinge.
        let Mech::Lid(lid) = r.mech() else { panic!("psp: a cover") };
        assert!(lid.medium_behind && (20.0..=45.0).contains(&lid.open_deg), "{lid:?}");
        // The UMD comes from above and slides straight down, label to the player, as wide against the PSP as the real one.
        assert!(!r.label_away && r.seat.hover.1 < 0.0 && r.seat.hover.0 == r.seat.at.0);
        let share = 2.0 * r.seat.u.0.hypot(r.seat.u.1) / opaque_width(&f.base);
        assert!((share - 64.0 / 170.0).abs() < 0.03, "the UMD is {share:.2} of the PSP's width");
        // Shut, the cover hides the UMD: the UMD lies within the cover's picture.
        let top = crate::system_art::decode(f.top.as_deref().unwrap()).unwrap();
        let (x0, y0) = lid.at;
        assert!(r.seat.at.0 - r.seat.u.0 >= x0 - 1.0 && r.seat.at.0 + r.seat.u.0 <= x0 + top.w as f32 + 1.0, "the UMD fits under its cover across");
        assert!(r.seat.at.1 - r.seat.v.1 >= y0 - 1.0 && r.seat.at.1 + r.seat.v.1 <= y0 + top.h as f32 + 1.0, "and down");
    }

    #[test]
    fn the_umd_goes_into_the_psp_with_its_label_upright_all_the_way() {
        // 15.11. (Lead: the label must not be upside down; a real UMD's label reads upright, its rounded end down).
        let f = files("psp", Game::Umd).unwrap();
        let r = f.rig;
        let near = (60.0, 64.0);
        let (u1, v1) = (mul(r.seat.u, SCALE), mul(r.seat.v, SCALE));
        let close = |a: V, b: V| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        let end = r.medium_at((300.0, 300.0), |p| p, near, &at(Kind::Lid, IN_AT_COZY.as_millis() as u64), SCALE);
        assert!(close(end.u, u1) && close(end.v, v1), "in the cover it is not turned: {end:?} against {u1:?} {v1:?}");
        for ms in (0..=IN_AT_COZY.as_millis() as u64).step_by(10) {
            let m = r.medium_at((300.0, 300.0), |p| p, near, &at(Kind::Lid, ms), SCALE);
            assert!(m.u.0 > 0.0 && m.v.1 > 0.0 && m.u.1.abs() < 1e-3 && m.v.0.abs() < 1e-3, "{ms} ms: upright, not turned: {m:?}");
        }
    }

    #[test]
    fn a_cartridge_that_turns_its_label_away_has_a_rear_shell_to_show() {
        // 15.11.: the Neo Geo Pocket's cartridge went in showing its label, because it had no rear shell (`media::game_back`).
        for r in RIGS {
            let f = files_of(r.0[0], None).expect(r.0[0]);
            if f.rig.label_away {
                let game = Game::of(if r.0[0] == "gba-sp" { "gba" } else { r.0[0] }, "x.rom");
                assert!(crate::media::game_rear(game, 0x808080).is_some(), "{}: {game:?} turns its label away and has no rear shell", r.0[0]);
            }
        }
    }

    /// The front-loaders: the consoles whose cartridge slides in under a door.
    const FRONT_LOADERS: [&str; 1] = ["nes"];

    #[test]
    fn a_front_loader_s_cartridge_slides_in_under_its_open_door_is_pressed_down_and_the_door_shuts_over_it() {
        // The NES's manual: lift the door, push the Game Pak in label up all the way, press it down, close the door.
        let in_ms = IN_AT_COZY.as_millis() as u64;
        let slid_ms = in_ms - PRESS_MS as u64;
        for system in FRONT_LOADERS {
            let f = files(system, Game::of(system, "test.nes")).unwrap_or_else(|| panic!("{system}: a rig of its own, not the plain animation"));
            let r = f.rig;
            assert_eq!(r.kind(), Kind::Door, "{system}");
            assert!(f.top.is_some() && f.under.is_some() && f.over.is_some(), "{system}: the door's two sides and the console around the opening");
            assert!(r.mouth.is_some(), "{system}: where the front cuts the cartridge");
            let m = |ms: u64| r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(Kind::Door, ms), 1.0);
            let outside = |ms: u64| r.outside(&m(ms), &at(Kind::Door, ms), |p| p);
            // Hanging in front of the opening it is all outside; slid in it is all inside, and so it stays.
            assert!(outside(900) > 0.99, "{system}: in front of its opening before it goes in ({})", outside(900));
            assert!((0.2..0.8).contains(&outside((900 + slid_ms) / 2)), "{system}: half in on the way ({})", outside((900 + slid_ms) / 2));
            // Pressed down and bouncing after the click, it never comes out again (it showed as a red strip at the lip).
            for ms in (slid_ms..=in_ms + 300).step_by(10) {
                assert!(outside(ms) < 0.01, "{system}: all of it inside at {ms} ({})", outside(ms));
            }
            // The door is up all the while it goes in, and shut over it with the clunk.
            for ms in (900..=in_ms).step_by(20) {
                assert!(at(Kind::Door, ms).open > 0.95, "{system}: the door is up at {ms}");
            }
            assert!(at(Kind::Door, in_ms + SHUT_AFTER.as_millis() as u64).open.abs() < 0.01, "{system}: the door shut");
            // Pressed: straight down on the picture, the click at the moment it is down.
            assert!(r.seat.press.1 > 2.0 && r.seat.press.0.abs() < 0.5, "{system}: pressed down {:?}", r.seat.press);
            let (a, b) = (m(slid_ms).at, m(in_ms).at);
            assert!((b.0 - a.0).abs() < 0.1 && (b.1 - a.1 - r.seat.press.1).abs() < 0.1, "{system}: pressed from {a:?} to {b:?}");
            // Label up, its connector away from the player: the picture turned round, never mirrored.
            let seated = m(in_ms);
            assert!(seated.u.0 < 0.0 && seated.v.1 < 0.0 && cross(seated.u, seated.v) > 0.0, "{system}: label up, connector first");
            for ms in (420..=900).step_by(20) {
                let mm = m(ms);
                assert!(cross(mm.u, mm.v) > 0.0 && mm.u.0.hypot(mm.u.1) > 10.0, "{system} at {ms}: turned round on the way, never through nothing");
            }
            // The way back opens the door first: it starts with it shut.
            assert!(takes_disc(system, Game::of(system, "test.nes")), "{system}");
        }
        // A Famicom is a top-loader with its own cartridge rig, never the NES's front-loading door.
        assert_eq!(files("famicom", Game::Nes).expect("famicom rig").rig.kind(), Kind::Cart);
    }

    #[test]
    fn a_front_loader_s_cartridge_is_as_large_against_its_opening_as_the_real_one() {
        // The NES Game Pak is 120 mm across; its door is 154 mm wide (measured on the photo against the console's 256 mm).
        // Both lie along the console's front, so the picture shortens them alike.
        for (system, cart_mm, opening_mm) in [("nes", 120.0, 154.0)] {
            let r = files(system, Game::Nes).expect(system).rig;
            let (a, b) = r.mouth.expect(system);
            let share = 2.0 * r.seat.u.0.hypot(r.seat.u.1) / sub(b, a).0.hypot(sub(b, a).1);
            let real = cart_mm / opening_mm;
            assert!((share - real).abs() < 0.05, "{system}: the cartridge is {share:.2} of its opening, the real one {real:.2}");
        }
    }

    #[test]
    fn nes_door_pivots_rigidly_on_one_hinge_without_collapsing() {
        let f = files("nes", Game::Nes).expect("nes rig");
        let Mech::Door(door) = f.rig.mech() else { panic!("nes: a front-loader door") };
        let bend = door.bend.expect("nes door has a rigid front bend");
        let (ax, ay) = sub(door.hinge.1, door.hinge.0);
        let det0 = cross((ax, ay), mul(door.up, -1.0));
        let bx = bend.0 - door.at.0;
        let by = bend.1 - door.at.1;
        for step in 0..=20 {
            let open = step as f32 / 20.0;
            let top_m = door.map(open);
            let front_m = door.front_lip_map(open).expect("front lip map");
            assert!(!front_m.under, "at open={open}: rigid front face must never flip inside out");
            let front_area = cross(front_m.u, front_m.v) * det0.signum();
            assert!(front_area > 0.65, "at open={open}: front face must stay full-bodied instead of collapsing ({front_area})");
            let p_top = add(top_m.o, add(mul(top_m.u, bx), mul(top_m.v, by)));
            let p_front = add(front_m.o, add(mul(front_m.u, bx), mul(front_m.v, by)));
            let gap = (p_top.0 - p_front.0).hypot(p_top.1 - p_front.1);
            assert!(gap < 0.01, "at open={open}: top strip and front lip must meet at the rigid bend (gap {gap})");
        }
    }

    #[test]
    fn a_shut_lid_is_exactly_where_its_picture_is() {
        let lid = Lid { at: (10.0, 20.0), hinge: ((40.0, 20.0), (90.0, 50.0)), front: (-30.0, 40.0), up: (0.0, -55.0), open_deg: 80.0, tuck: 0.0, medium_behind: false, display: None, bend: None };
        let m = lid.map(0.0);
        for (a, b) in [(m.o, (10.0, 20.0)), (m.u, (1.0, 0.0)), (m.v, (0.0, 1.0))] {
            assert!((a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001, "{m:?}");
        }
        assert!(!m.under);
        // Standing past upright its underside shows and it is above the hinge.
        let m = lid.map(1.0);
        assert!(m.turned > 0.9);
    }

    /// The lid consoles and how wide their disc is against the console as the picture shows it (a 12 cm disc; the GameCube's is 8 cm).
    /// `neocd` includes its controller beside the console (~0.42 of console body, ~0.30 of the full picture width).
    const DISC_CONSOLES: [(&str, f32); 5] = [("psx", 0.46), ("saturn", 0.46), ("dreamcast", 0.62), ("gamecube", 0.365), ("neocd", 0.30)];

    #[test]
    fn a_disc_is_carried_flat_label_up_and_lowered_onto_its_spindle_never_held_upright() {
        // The consoles' manuals: lay the disc label side up on the spindle. Over its place it lies as it will lie in its
        // seat (a flat ellipse in the picture), not standing face-on to the player.
        for (system, _) in DISC_CONSOLES.into_iter().chain([("ps2", 0.0), ("xbox", 0.0), ("segacd", 0.0), ("3do", 0.0)]) {
            let r = files(system, Game::Disc).expect(system).rig;
            let kind = r.kind();
            let hover = r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(kind, 900), 1.0);
            let seated = r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(kind, 1200), 1.0);
            // Same shape over its place as in its seat (to the bounce's few percent): its short axis is the lying disc's.
            let (hv, sv) = (hover.v.0.hypot(hover.v.1), seated.v.0.hypot(seated.v.1));
            assert!((hv - sv).abs() < 0.08 * sv, "{system}: over its place the disc's depth is {hv}, lying it is {sv}");
            assert!(sv < 0.75 * seated.u.0.hypot(seated.u.1), "{system}: a lying disc is a flat ellipse");
            // And it comes down straight: no turning while it drops.
            let mid = r.medium_at((0.0, 0.0), |p| p, (90.0, 90.0), &at(kind, 1100), 1.0);
            let mv = mid.v.0.hypot(mid.v.1);
            assert!((mv - sv).abs() < 0.08 * sv, "{system}: tipping over while it drops ({mv} against {sv})");
        }
    }

    /// The width of the opaque part of a picture.
    fn opaque_width(png: &[u8]) -> f32 {
        let s = crate::system_art::decode(png).unwrap();
        let cols: Vec<u32> = (0..s.w).filter(|x| (0..s.h).any(|y| s.px[(y * s.w + x) as usize] >> 24 == 255)).collect();
        (cols.last().unwrap() - cols.first().unwrap() + 1) as f32
    }

    #[test]
    fn a_disc_is_as_large_beside_its_console_as_the_real_one() {
        // Real disc across over the console's width (a 12 cm disc, the GameCube's 8 cm one) as the pictures show them.
        for (system, real) in DISC_CONSOLES {
            let f = files(system, Game::Disc).expect(system);
            let across = 2.0 * f.rig.seat.u.0.hypot(f.rig.seat.u.1);
            let share = across / opaque_width(&f.base);
            assert!((share - real).abs() < 0.04, "{system}: its disc is {share:.2} of the console's width, the real one {real:.2}");
        }
    }

    /// The mean brightness (0-255) of a picture's opaque pixels.
    fn mean_luma(png: &[u8]) -> f32 {
        let s = crate::system_art::decode(png).unwrap();
        let l: Vec<f32> = s.px.iter().filter(|p| **p >> 24 == 255).map(|p| 0.299 * (p >> 16 & 255) as f32 + 0.587 * (p >> 8 & 255) as f32 + 0.114 * (p & 255) as f32).collect();
        l.iter().sum::<f32>() / l.len() as f32
    }

    #[test]
    fn a_lids_underside_is_its_own_plastic_never_far_lighter_than_its_console() {
        // The underside of a lid is the console's own moulding, in shadow: the Saturn's lid is black on both sides (it
        // stood open as a pale grey slab above a black console). The GameCube's carries its grey instruction sticker.
        for system in ["psx", "saturn", "dreamcast", "neocd"] {
            let f = files(system, Game::Disc).expect(system);
            let (body, under) = (mean_luma(&f.base), mean_luma(f.under.as_deref().unwrap()));
            assert!(under <= body * 1.15, "{system}: underside {under:.0} against the console's {body:.0}");
        }
    }

    #[test]
    fn an_open_lid_stands_up_out_of_the_consoles_rear_wall_it_does_not_float_above_it() {
        // Real lids (a PlayStation's, a Saturn's, a Dreamcast's) are hinged under their rear lip: open, the lid comes up out of
        // the console and its foot is hidden behind the wall. Across the middle third of the lid's width, the lowest point of
        // the open lid must be at or below the console's rear edge in the picture, never above it (a floating second disc).
        for system in ["psx", "saturn", "dreamcast", "neocd"] {
            let f = files(system, Game::Disc).expect(system);
            let Mech::Lid(lid) = f.rig.mech() else { panic!("{system}: a lid") };
            let (base, top) = (crate::system_art::decode(&f.base).unwrap(), crate::system_art::decode(f.top.as_deref().unwrap()).unwrap());
            let m = lid.map(1.0);
            let rim = |x: i32| (0..base.h as i32).find(|y| base.px[(*y as u32 * base.w + x as u32) as usize] >> 24 == 255);
            // The lowest mapped lid pixel in each column of the picture.
            let mut low = std::collections::BTreeMap::<i32, f32>::new();
            for y in 0..top.h {
                for x in 0..top.w {
                    if top.px[(y * top.w + x) as usize] >> 24 == 255 {
                        let (px, py) = (m.o.0 + m.u.0 * (x as f32 + 0.5) + m.v.0 * (y as f32 + 0.5), m.o.1 + m.u.1 * (x as f32 + 0.5) + m.v.1 * (y as f32 + 0.5));
                        let e = low.entry(px as i32).or_insert(f32::MIN);
                        *e = e.max(py);
                    }
                }
            }
            let (x0, x1) = (*low.keys().next().unwrap(), *low.keys().last().unwrap());
            let third = (x1 - x0) / 3;
            let mut compared = 0;
            for x in (x0 + third)..(x1 - third) {
                let (Some(&y), Some(r)) = (low.get(&x), rim(x)) else { continue };
                compared += 1;
                assert!(y >= r as f32 + 2.0, "{system}: at x {x} the open lid ends {y:.0} above the console's rear edge {r}");
            }
            assert!(compared > 10, "{system}: the lid and the console overlap in the picture ({compared} columns)");
        }
    }

    /// A picture warped past its photo's edge repeats that edge's pixels down to its outline: neighbouring columns in
    /// different colours make a comb of stripes along its rim (03.12., review: the GameCube's open lid showed one on its
    /// underside, 64 such columns; every other picture has at most 2). Every compiled-in picture of every rig.
    #[test]
    fn no_rig_picture_has_a_comb_of_repeated_edge_pixels_along_its_rim() {
        let comb = |png: &[u8]| -> usize {
            let s = crate::system_art::decode(png).unwrap();
            let (w, h) = (s.w as usize, s.h as usize);
            let px = |x: usize, y: usize| s.px[y * w + x];
            let solid = |x: usize, y: usize| px(x, y) >> 24 != 0;
            let near = |a: u32, b: u32, tol: i32| [16u32, 8, 0].iter().all(|sh| ((a >> sh & 255) as i32 - (b >> sh & 255) as i32).abs() <= tol);
            // Per column: the run of repeated pixels that ends at its lowest solid pixel, and that pixel.
            let runs: Vec<Option<u32>> = (0..w)
                .map(|x| {
                    let b = (0..h).rev().find(|&y| solid(x, y))?;
                    let run = (1..=b).take_while(|&k| solid(x, b - k) && near(px(x, b - k), px(x, b - k + 1), 3)).count() + 1;
                    (run >= 6).then_some(px(x, b))
                })
                .collect();
            runs.windows(2).filter(|p| matches!(p, [Some(a), Some(b)] if !near(*a, *b, 23))).count()
        };
        let mut wrong = Vec::new();
        for row in RIGS {
            let pictures = [Some(("base", row.2)), row.3.map(|p| ("over", p)), row.4.map(|p| ("top", p)), row.5.map(|p| ("under", p))];
            for (name, png) in pictures.into_iter().flatten() {
                let n = comb(png);
                if n >= 8 {
                    wrong.push(format!("{}/{name}: {n} columns of repeated edge pixels in a comb", row.0[0]));
                }
            }
        }
        for (system, png) in FRONTS {
            let n = comb(png);
            if n >= 8 {
                wrong.push(format!("{system}/front: {n} columns of repeated edge pixels in a comb"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn every_displays_glass_is_found_and_its_stored_light_is_what_the_picture_gives() {
        let mut wrong = Vec::new();
        for system in ["gb", "gbc", "gba", "gamegear", "nds", "3ds", "psvita"] {
            let f = files(system, Game::of(system, "x.rom")).unwrap();
            let d = f.rig.display.unwrap_or_else(|| panic!("{system}: no display in rig.json"));
            let s = crate::system_art::decode(&f.base).unwrap();
            let (w, h) = (s.w as usize, s.h as usize);
            let solid = s.px.iter().filter(|p| **p >> 24 == 255).count();
            let a = display_mask(&s.px, w, h, [d.a], d.fuzz).iter().filter(|m| **m).count();
            // The Vita's five-inch glass takes most of its front; every other handheld's well under a quarter.
            let most = if system == "psvita" { 2 } else { 4 };
            assert!(a > 400 && a * most < solid, "{system}: the glass is a part of the console ({a} of {solid})");
            if let Some(b) = d.b {
                let only_b = display_mask(&s.px, w, h, [b], d.fuzz).iter().filter(|m| **m).count();
                assert!(only_b > 400 && only_b * 4 < solid, "{system}: the second display ({only_b} of {solid})");
            }
            let mask = display_mask(&s.px, w, h, d.seeds_of(), d.fuzz);
            let light = display_light(&s.px, &mask);
            if light != d.lit {
                wrong.push(format!("{system}: rig.json lit {:#08x}, the picture gives {light:#08x}", d.lit));
            }
        }
        // A console that turns round has its display on its front (the PSP, 16.11.), dark while off (`glass_off`).
        for system in rig_ids() {
            let f = files_of(system, None).unwrap();
            let Some(d) = f.rig.front_display else { continue };
            let s = crate::system_art::decode(f.front.as_deref().unwrap_or_else(|| panic!("{system}: a front display needs front.png"))).unwrap();
            let solid = s.px.iter().filter(|p| **p >> 24 == 255).count();
            let mask = display_mask(&s.px, s.w as usize, s.h as usize, d.seeds_of(), d.fuzz);
            let n = mask.iter().filter(|m| **m).count();
            assert!(n > 400 && n * 2 < solid, "{system}: the front's glass is a part of it ({n} of {solid})");
            let off: Vec<u32> = s.px.iter().zip(&mask).map(|(&p, &m)| if m { glass_off(p) } else { p }).collect();
            let light = display_light(&off, &mask);
            if light != d.lit {
                wrong.push(format!("{system}: front display lit {:#08x}, the picture gives {light:#08x}", d.lit));
            }
        }
        // A clamshell's display is on its lid's underside (the GBA SP, 16.11.: it had none and stayed dark).
        for system in rig_ids() {
            let f = files_of(system, None).unwrap();
            let Some(d) = f.rig.clamshell.and_then(|l| l.display) else { continue };
            let s = crate::system_art::decode(f.under.as_deref().unwrap_or_else(|| panic!("{system}: a lid display needs under.png"))).unwrap();
            let solid = s.px.iter().filter(|p| **p >> 24 == 255).count();
            let mask = display_mask(&s.px, s.w as usize, s.h as usize, d.seeds_of(), d.fuzz);
            let n = mask.iter().filter(|m| **m).count();
            assert!(n > 400 && n * 2 < solid, "{system}: the lid's glass is a part of the lid ({n} of {solid})");
            let light = display_light(&s.px, &mask);
            if light != d.lit {
                wrong.push(format!("{system}: lid display lit {:#08x}, the picture gives {light:#08x}", d.lit));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_lit_display_is_a_muted_tone_never_white() {
        for system in ["gb", "gbc", "gba", "gamegear", "nds", "3ds", "psvita"] {
            let lit = files(system, Game::of(system, "x.rom")).unwrap().rig.display.unwrap().lit;
            assert!([16u32, 8, 0].iter().all(|s| (lit >> s & 0xff) <= MUTED_MAX), "{system}: {lit:06x} glares");
        }
        assert!(display_light(&[0xffff_ffff; 4], &[true; 4]) & 0xff <= MUTED_MAX, "a white glass is capped too");
    }

    #[test]
    fn a_lit_display_is_brighter_than_the_glass_was_and_nothing_else_is_touched() {
        // One row: glass, its edge pixel, a pixel two away, transparent.
        let px = vec![0xff30_3038u32, 0xff30_3038, 0xff80_0000, 0];
        let lit = lit_pixels(&px, &[true, false, false, false], 4, 0xe0e0e0);
        assert!(lit[0] >> 24 == 255 && (lit[0] & 0xff) > 0xb0, "{:08x}", lit[0]);
        assert!(lit[1] >> 24 == 255, "the edge ring is lit with it");
        assert_eq!(&lit[2..], &[0, 0], "past the ring and transparent: nothing");
    }
    #[test]
    fn famicom_tg16_pc_segacd_and_neocd_rigs_route_and_occlude_cleanly() {
        // Direct, regional, and alias routing to each rig
        {
            let _n = crate::region_pairs::for_this_thread(&[], false);
            assert_eq!(files("tg16", Game::HuCard).unwrap().base.as_ref(), files_of("pcengine", None).unwrap().base.as_ref(), "default region routes tg16 alias to PC Engine rig");
        }
        {
            let _n = crate::region_pairs::for_this_thread(&[], true);
            assert_eq!(files("tg16", Game::HuCard).unwrap().base.as_ref(), files_of("tg16", None).unwrap().base.as_ref(), "US default region routes tg16 alias to TG16 rig");
            assert_ne!(files("tg16", Game::HuCard).unwrap().base.as_ref(), files_of("pcengine", None).unwrap().base.as_ref());
        }
        {
            let _n = crate::region_pairs::for_this_thread(&[("nes", "famicom"), ("pcengine", "tg16")], false);
            assert_eq!(files("nes", Game::Nes).unwrap().rig.kind(), Kind::Cart, "NES named Famicom uses Famicom top-loader");
            assert_eq!(files("pcengine", Game::HuCard).unwrap().rig.kind(), Kind::Cart, "PC Engine named TG16 uses TG16 rig");
            assert_eq!(files("tg16", Game::HuCard).unwrap().base.as_ref(), files_of("tg16", None).unwrap().base.as_ref(), "selected TG16 region routes tg16 alias to TG16 rig");
            assert_ne!(files("pcengine", Game::HuCard).unwrap().base.as_ref(), files_of("pcengine", None).unwrap().base.as_ref());
        }
        assert_eq!(files("dos", Game::Floppy35).unwrap().base.as_ref(), files("pc", Game::Floppy35).unwrap().base.as_ref());
        assert_eq!(files("megacd", Game::Disc).unwrap().base.as_ref(), files("segacd", Game::Disc).unwrap().base.as_ref());
        assert_eq!(files("neocd", Game::Disc).unwrap().rig.kind(), Kind::Lid);

        // Every new rig ships a non-empty over.png matching its base canvas
        for id in ["famicom", "tg16", "pc", "segacd", "neocd"] {
            let f = files_of(id, None).unwrap_or_else(|| panic!("{id}: missing rig"));
            let base = crate::system_art::decode(&f.base).unwrap();
            let over = crate::system_art::decode(f.over.as_deref().unwrap_or_else(|| panic!("{id}: missing over.png"))).unwrap();
            assert_eq!((over.w, over.h), (base.w, base.h), "{id}: over matches base canvas");
            assert!(over.px.iter().any(|p| *p >> 24 == 255), "{id}: over has solid pixels");
            assert!(over.px.iter().any(|p| *p >> 24 == 0), "{id}: over leaves slot/opening transparent");
        }

        // Sega CD tray hides behind over.png above the drive bay when shut (open = 0)
        let scd = files_of("segacd", None).unwrap();
        let Mech::Tray(tray) = scd.rig.mech() else { panic!("segacd: expected Tray") };
        let over = crate::system_art::decode(scd.over.as_deref().unwrap()).unwrap();
        let tray_pic = crate::system_art::decode(scd.top.as_deref().unwrap()).unwrap();
        let shut = scd.rig.tray_at(tray, 0.0);
        let (mut hidden, mut above_bay) = (0usize, 0usize);
        for ty in 0..tray_pic.h {
            for tx in 0..tray_pic.w {
                if tray_pic.px[(ty * tray_pic.w + tx) as usize] >> 24 != 255 {
                    continue;
                }
                let bx = (shut.0 + tx as f32).round() as i32;
                let by = (shut.1 + ty as f32).round() as i32;
                if by < 115 && bx >= 0 && bx < over.w as i32 && by >= 0 && by < over.h as i32 {
                    above_bay += 1;
                    if over.px[(by as u32 * over.w + bx as u32) as usize] >> 24 == 255 {
                        hidden += 1;
                    }
                }
            }
        }
        assert!(above_bay > 200 && hidden == above_bay, "segacd: retracted tray deck hidden by over ({hidden}/{above_bay})");
    }

    /// 0.11, the third wave: the 3DO, Virtual Boy, Pokemon mini, Disk System, SuperGrafx, SG-1000, ColecoVision and Vectrex each
    /// take their own medium into their own console its own way, never the plain animation, and what goes in is hidden by
    /// the console where the console hides it.
    #[test]
    fn the_third_wave_of_consoles_takes_its_own_media_its_own_way() {
        let solid = |s: &crate::system_art::Sprite, p: V| {
            let (x, y) = (p.0.floor() as i32, p.1.floor() as i32);
            x >= 0 && y >= 0 && x < s.w as i32 && y < s.h as i32 && s.px[(y as u32 * s.w + x as u32) as usize] >> 24 == 255
        };
        for (system, game, kind) in [
            ("3do", Game::Disc, Kind::Tray),
            ("virtualboy", Game::Cart, Kind::Cart),
            ("pokemini", Game::Cart, Kind::Cart),
            ("fds", Game::QuickDisk, Kind::Cart),
            ("supergrafx", Game::HuCard, Kind::Cart),
            ("sg-1000", Game::MasterSystem, Kind::Cart),
            ("colecovision", Game::Cart, Kind::Cart),
            ("vectrex", Game::Cart, Kind::Cart),
        ] {
            assert_eq!(Game::of(system, "x.rom"), game, "{system}: its own medium");
            let f = files(system, game).unwrap_or_else(|| panic!("{system}: no rig, the plain animation would show"));
            assert_eq!(f.rig.kind(), kind, "{system}");
            let base = crate::system_art::decode(&f.base).unwrap();
            if f.rig.behind {
                assert!(f.over.is_none(), "{system}: a rear slot goes behind the whole console");
                continue;
            }
            let over = crate::system_art::decode(f.over.as_deref().unwrap_or_else(|| panic!("{system}: nothing in front of its medium"))).unwrap();
            assert_eq!((over.w, over.h), (base.w, base.h), "{system}");
            assert!(over.px.iter().any(|p| *p >> 24 == 255) && over.px.iter().any(|p| *p >> 24 == 0), "{system}: over the slot, clear in front");
            if kind == Kind::Cart {
                // Seated, the medium's leading part is in the console: some of it under the console's front, and its trailing
                // edge's middle never under it unless all of it goes in (the Quick Disk).
                let s = f.rig.seat;
                let lead = add(s.at, mul(s.v, if matches!(system, "supergrafx" | "fds") { -0.9 } else { 0.9 }));
                assert!(solid(&over, lead), "{system}: its leading end is hidden in the console when in ({lead:?})");
            }
        }
        // The Quick Disk goes all the way into its drive: every point of it seated lies under the drive's front.
        let f = files("fds", Game::QuickDisk).unwrap();
        let over = crate::system_art::decode(f.over.as_deref().unwrap()).unwrap();
        let s = f.rig.seat;
        for i in 0..=20 {
            for j in 0..=20 {
                let p = add(s.at, add(mul(s.u, i as f32 / 10.0 - 1.0), mul(s.v, j as f32 / 10.0 - 1.0)));
                assert!(solid(&over, p), "fds: the seated Quick Disk shows at {p:?}");
            }
        }
        // The 3DO's tray, shut, is all inside the console: under the layer in front of it.
        let f = files("3do", Game::Disc).unwrap();
        let Mech::Tray(tray) = f.rig.mech() else { panic!("3do: a tray") };
        let (over, pic) = (crate::system_art::decode(f.over.as_deref().unwrap()).unwrap(), crate::system_art::decode(f.top.as_deref().unwrap()).unwrap());
        let (shut, out) = (f.rig.tray_at(tray, 0.0), f.rig.tray_at(tray, 1.0));
        let (mut tray_px, mut shown_out) = (0, 0);
        for y in 0..pic.h {
            for x in 0..pic.w {
                if pic.px[(y * pic.w + x) as usize] >> 24 == 255 {
                    tray_px += 1;
                    let c = (x as f32 + 0.5, y as f32 + 0.5);
                    assert!(solid(&over, add(shut, c)), "3do: the shut tray shows at {:?}", add(shut, c));
                    shown_out += usize::from(!solid(&over, add(out, c)));
                }
            }
        }
        assert!(shown_out * 10 > tray_px * 8, "3do: all the way out, the tray is in front of the console ({shown_out} of {tray_px})");
        // The Virtual Boy stands on its own stand (not held up like the SP), its Game Pak hanging under the visor before it
        // goes up into it.
        let r = files("virtualboy", Game::Cart).unwrap().rig;
        assert!(r.bottom_slot && !r.held_up() && files("gba-sp", Game::Gba).unwrap().rig.held_up());
        assert!(r.seat.hover.1 - r.seat.v.1.abs() > r.seat.slot.unwrap().0 .1, "virtualboy: under its slot before it goes in");
    }

    /// The home computers, the Atari 5200, the Intellivision and the PS Vita (0.11): their games and the medium each
    /// slot takes, by a file of each kind.
    const OWN_SLOTS: [(&str, &str); 7] = [
        ("amiga", "Turrican (Europe).adf"),
        ("c64", "Impossible Mission.d64"),
        ("zxspectrum", "Manic Miner.tzx"),
        ("atari5200", "Pac-Man (USA).a52"),
        ("atari800", "Star Raiders (USA).car"),
        ("intellivision", "Astrosmash (USA).int"),
        ("psvita", "Gravity Rush.vpk"),
    ];

    #[test]
    fn a_home_computer_starts_its_game_in_its_own_drive_deck_or_slot_and_only_with_the_medium_it_takes() {
        // Each starts in its own machine's rig (not the plain animation), the Amiga 500 and 1200 folders in the Amiga's.
        for (system, rom) in OWN_SLOTS.into_iter().chain([("amiga500", "x.adf"), ("amiga1200", "x.adf")]) {
            let f = files(system, Game::of(system, rom)).unwrap_or_else(|| panic!("{system}: the plain animation, not its rig"));
            let own = crate::system_art::picture_id(system);
            assert_eq!(f.base.as_ref(), files_of(own, None).unwrap().base.as_ref(), "{system}: in its own machine");
            assert_eq!(is_behind(system, Game::of(system, rom)), Some(f.rig.behind), "{system}");
        }
        // A slot takes only its medium: the CD32 shares the Amiga's picture, not its disk drive; the Atari 800's disk
        // images and programs are no cartridge. They keep the plain start (Cozy), never a disc pushed into a drive.
        for (system, rom) in [("amigacd32", "Banshee (Europe).cue"), ("atari800", "Archon.atr"), ("atari800", "Archon.xex")] {
            let game = Game::of(system, rom);
            assert!(files(system, game).is_none(), "{system} {rom}: {game:?} into the wrong slot");
            assert_eq!(is_behind(system, game), None, "{system} {rom}");
        }
        assert_eq!(Game::of("atari800", "Star Raiders (USA).CAR"), Game::Cart, "a cartridge image by any case of its name");
    }

    #[test]
    fn a_medium_in_its_drive_or_slot_is_hidden_where_it_is_inside_and_whole_before_it_goes_in() {
        let solid = |p: &crate::system_art::Sprite, (x, y): V| x >= 0.0 && y >= 0.0 && (x as u32) < p.w && (y as u32) < p.h && p.px[(y as u32 * p.w + x as u32) as usize] >> 24 == 255;
        // The +2's tape shows through the window in its door, as the real one does; every other medium is wholly hidden.
        for (id, seen_through) in [("amiga", 0.0), ("c64", 0.0), ("zxspectrum", 0.4), ("atari5200", 0.0), ("atari800", 0.0), ("intellivision", 0.0), ("psvita", 0.0)] {
            let f = files_of(id, None).unwrap();
            let (r, s) = (f.rig, f.rig.seat);
            let base = crate::system_art::decode(&f.base).unwrap();
            let over = f.over.as_deref().map(|o| crate::system_art::decode(o).unwrap());
            // A slot at the back is hidden by the whole console; one in front by what of it is in front of the slot.
            let cover = if r.behind { &base } else { over.as_ref().unwrap_or_else(|| panic!("{id}: what is in front of its slot")) };
            let (a, b) = s.slot.unwrap();
            let way = cross(sub(b, a), sub(s.at, s.hover)).signum();
            let grid = |c: V| {
                (0..24).flat_map(move |i| (0..24).map(move |j| (-0.92 + 1.84 * i as f32 / 23.0, -0.92 + 1.84 * j as f32 / 23.0))).map(move |(k, l)| add(c, add(mul(s.u, k), mul(s.v, l))))
            };
            let inside: Vec<V> = grid(s.at).filter(|p| cross(sub(b, a), sub(*p, a)).signum() == way).collect();
            assert!(inside.len() >= 24 * 24 / 3, "{id}: in its seat it is in its slot ({} of {})", inside.len(), 24 * 24);
            let hidden = inside.iter().filter(|p| solid(cover, **p)).count() as f32 / inside.len() as f32;
            assert!(hidden >= 1.0 - seen_through, "{id}: {:.0} % of what is inside shows", 100.0 * (1.0 - hidden));
            if seen_through > 0.0 {
                assert!(hidden < 1.0, "{id}: seen through its window");
            }
            if let (false, Some(over)) = (r.behind, over.as_ref()) {
                // Over its slot it is wholly outside, in front of the console: nothing cuts it before it goes in.
                let cut = grid(s.hover).filter(|p| solid(over, *p)).count();
                assert_eq!(cut, 0, "{id}: {cut} points of it cut before it goes in");
                // And what is in front of it is the console's own picture, pixel for pixel.
                assert!(over.px.iter().zip(&base.px).all(|(o, b)| o >> 24 == 0 || o == b), "{id}: over is its console's picture");
            }
        }
    }

    /// Front slot-in optical rigs (PS3 and Wii U): both ship compiled-in with a horizontal front slot,
    /// an `over.png` upper-shell mask that completely hides the seated disc (even during the settle bounce),
    /// a hover position clear of the slot mouth, and dual status LEDs inside the solid console body.
    #[test]
    fn ps3_and_wiiu_slot_in_rigs_occlude_the_seated_disc_and_carry_dual_leds() {
        for system in ["ps3", "wiiu"] {
            let f = files(system, Game::Disc).unwrap_or_else(|| panic!("{system}: missing compiled-in rig"));
            let r = f.rig;
            assert_eq!(r.kind(), Kind::Cart, "{system}: slot-in disc uses Fixed/Cart timeline");
            assert!(!r.behind && r.seat.flat, "{system}: front flat slot-in drive");
            let base = crate::system_art::decode(&f.base).expect("base");
            let over = crate::system_art::decode(f.over.as_deref().unwrap_or_else(|| panic!("{system}: needs over.png"))).expect("over");
            assert_eq!((over.w, over.h), (base.w, base.h), "{system}: over canvas matches base");
            let (a, b) = r.seat.slot.unwrap_or_else(|| panic!("{system}: slot endpoints"));
            let axis = sub(b, a);
            let s = r.seat;
            // Hovering disc's leading edge stays strictly in front of the slot mouth (no pop when occlusion engages).
            let hover_lead = sub(s.hover, s.v);
            assert!(cross(axis, sub(hover_lead, a)) > 2.0, "{system}: hovering disc must sit clear in front of the slot");
            // Seated disc (including worst-case outward settle bounce) lies 100 % behind opaque `over.png` pixels.
            let travel = sub(s.at, s.hover);
            let tn = travel.0.hypot(travel.1).max(1.0);
            let out_bounce = mul(travel, -2.5 / tn);
            let centre = add(s.at, out_bounce);
            for deg in (0..360).step_by(10) {
                let (sn, cs) = (deg as f32).to_radians().sin_cos();
                let pt = add(centre, add(mul(s.u, cs * 0.96), mul(s.v, sn * 0.96)));
                let (ix, iy) = (pt.0.round() as i32, pt.1.round() as i32);
                assert!(ix >= 0 && iy >= 0 && ix < over.w as i32 && iy < over.h as i32, "{system}: seated disc out of canvas at {pt:?}");
                let px = over.px[(iy as u32 * over.w + ix as u32) as usize];
                assert_eq!(px >> 24, 255, "{system}: seated disc leaks out of over.png at {pt:?} (deg {deg})");
            }
            // Dual LEDs: both power and disc indicators sit on solid console pixels.
            let led1 = r.led.unwrap_or_else(|| panic!("{system}: missing power LED"));
            let led2 = r.led2.unwrap_or_else(|| panic!("{system}: missing disc LED"));
            assert_ne!(led1.color, led2.color, "{system}: distinct power and disc LED colours");
            for (tag, led) in [("led", led1), ("led2", led2)] {
                let (ix, iy) = (led.at.0.round() as u32, led.at.1.round() as u32);
                assert!(ix < base.w && iy < base.h, "{system} {tag}: out of bounds");
                assert_eq!(base.px[(iy * base.w + ix) as usize] >> 24, 255, "{system} {tag}: must sit on solid console pixels");
            }
        }
    }

    #[test]
    fn pixel_rigs_decode_across_all_25_consoles_and_exclude_photo_rigs() {
        for (system, game, want_mode, want_led_frame, want_desk_rig) in [
            ("psx", Game::Disc, PixelMode::Lid, false, true),
            ("gamecube", Game::MiniDisc, PixelMode::Lid, false, true),
            ("gba-sp", Game::Gba, PixelMode::Clamshell, false, true),
            ("saturn", Game::Disc, PixelMode::Lid, false, true),
            ("dreamcast", Game::Disc, PixelMode::Lid, false, true),
            ("ps2", Game::Disc, PixelMode::Lid, true, true),
            ("nds", Game::Card, PixelMode::Clamshell, false, true),
            ("3ds", Game::Card3ds, PixelMode::Clamshell, false, true),
            ("psp", Game::Umd, PixelMode::UmdFlip, false, true),
            ("nes", Game::Nes, PixelMode::Lid, true, true),
            ("n64", Game::Cart, PixelMode::CartSeat, true, true),
            ("snes", Game::Snes, PixelMode::CartSeat, true, true),
            ("megadrive", Game::Cart, PixelMode::CartSeat, true, true),
            ("gba", Game::Gba, PixelMode::SlotFeed, true, true),
            ("wii", Game::Disc, PixelMode::SlotFeed, true, true),
            ("ps3", Game::Disc, PixelMode::SlotFeed, true, true),
            ("wiiu", Game::Disc, PixelMode::SlotFeed, true, true),
            ("gb", Game::Gb, PixelMode::SlotFeed, true, true),
            ("gbc", Game::Gbc, PixelMode::SlotFeed, true, true),
            ("gamegear", Game::GameGear, PixelMode::SlotFeed, true, true),
            ("famicom", Game::Nes, PixelMode::CartSeat, true, true),
            ("snes", Game::SnesUs, PixelMode::CartSeat, true, true),
            ("mastersystem", Game::MasterSystem, PixelMode::CartSeat, true, true),
            ("pcengine", Game::HuCard, PixelMode::SlotFeed, true, true),
            ("xbox", Game::Disc, PixelMode::Lid, true, true),
        ] {
            assert!(is_pixel_rig(system, game), "{system}: must be a pixel-art rig");
            assert_eq!(is_desk_pixel_rig(system, game), want_desk_rig, "{system}: desk pixel rig flag");
            let f = files(system, game).expect(system);
            let spec = f.rig.pixel_rig.expect("pixel_rig metadata");
            let pf = f.pixel_frames.as_ref().expect("pixel_frames");
            assert_eq!(spec.effective_mode(), want_mode, "{system}");
            assert_eq!(pf.led.is_some(), want_led_frame, "{system}: led frame");
            let c = crate::system_art::decode(&pf.closed).expect("closed");
            let h = crate::system_art::decode(&pf.half).expect("half");
            let o = crate::system_art::decode(&pf.open).expect("open");
            assert_eq!((c.w, c.h), (h.w, h.h), "{system}: half canvas matches closed");
            assert_eq!((c.w, c.h), (o.w, o.h), "{system}: open canvas matches closed");
            for (tag, sp) in [("closed", &c), ("half", &h), ("open", &o)] {
                assert!(sp.px.iter().all(|p| *p >> 24 == 0 || *p >> 24 == 255), "{system}/{tag}: binary alpha only");
            }
            assert_ne!(c.px, h.px, "{system}: half differs from closed");
            assert_ne!(h.px, o.px, "{system}: open differs from half");
            if let Some(led_bytes) = pf.led.as_deref() {
                let l = crate::system_art::decode(led_bytes).expect("led");
                assert_eq!((c.w, c.h), (l.w, l.h), "{system}: led canvas matches closed");
                assert!(l.px.iter().all(|p| *p >> 24 == 0 || *p >> 24 == 255), "{system}/led: binary alpha only");
                assert_ne!(o.px, l.px, "{system}: led differs from open");
            }
            let led = spec.led.expect("pixel rig LED");
            assert!(led.at.0 >= 0.0 && led.at.0 < c.w as f32 && led.at.1 >= 0.0 && led.at.1 < c.h as f32, "{system}: LED in bounds");
            if let Some(d) = spec.display {
                let glass_src = if want_mode == PixelMode::UmdFlip || want_mode == PixelMode::SlotFeed { &c } else { &o };
                let mask = display_mask(&glass_src.px, glass_src.w as usize, glass_src.h as usize, d.seeds_of(), d.fuzz);
                assert!(mask.iter().filter(|&&on| on).count() > 500, "{system}: LCD display mask must cover screen");
            }
        }
        // Consoles without multi-frame pixel_frames must not pass is_pixel_rig (which tracks 3/4-frame rigs).
        for (system, game) in [("neogeo", Game::Cart), ("atari2600", Game::Cart), ("atari7800", Game::Cart), ("segacd", Game::Disc)] {
            assert!(!is_pixel_rig(system, game), "{system}: single-base rig must not pass is_pixel_rig");
        }
    }

    #[test]
    fn all_niche_console_rigs_use_desk_rig_while_handhelds_and_sprite_slots_stay_separate() {
        for (system, rom) in [
            ("3do", "Road Rash.chd"),
            ("atari5200", "Star Raiders.a52"),
            ("atari7800", "Food Fight.a78"),
            ("atari800", "Star Raiders.car"),
            ("atari800", "Star Raiders.rom"),
            ("atari800", "Star Raiders.bin"),
            ("atarijaguar", "Tempest 2000.j64"),
            ("c64", "Turrican.d64"),
            ("colecovision", "Donkey Kong.col"),
            ("fds", "Super Mario Bros 2.fds"),
            ("intellivision", "Astrosmash.int"),
            ("neocd", "King of Fighters 98.chd"),
            ("pc", "Commander Keen 4.dosz"),
            ("pcenginecd", "Rondo of Blood.chd"),
            ("sega32x", "Knuckles Chaotix.32x"),
            ("segacd", "Lunar.chd"),
            ("sg-1000", "Flicky.sg"),
            ("supergrafx", "Ghouls n Ghosts.sgx"),
            ("tg16", "Reflectron.pce"),
            ("vectrex", "Mine Storm.vec"),
            ("virtualboy", "Wario Land.vb"),
            ("zxspectrum", "Jet Set Willy.tzx"),
        ] {
            let game = Game::of(system, rom);
            assert!(is_desk_pixel_rig(system, game), "{system} ({rom}): must use its real rig on the dual-screen desk");
            let f = files(system, game).unwrap_or_else(|| panic!("{system}: missing rig files"));
            assert!(f.rig.any_display().is_none(), "{system}: non-handheld console rig");
            assert!(base_size(system, game).is_some(), "{system}: valid base PNG dimensions");
        }
        // Atari 800 disk/program images have no cartridge rig and must not claim desk rig mode.
        for rom in ["Archon.atr", "Archon.xex"] {
            assert!(!is_desk_pixel_rig("atari800", Game::of("atari800", rom)), "atari800 {rom}: no cartridge rig");
        }
        // Systems with upgraded desk sprite slots keep their system-sprite path on the desk.
        for (system, rom) in [("neogeo", "Metal Slug.zip"), ("atari2600", "River Raid.a26"), ("amiga", "Turrican.adf")] {
            assert!(!is_desk_pixel_rig(system, Game::of(system, rom)), "{system}: uses dedicated desk sprite slot");
        }
        // All 13 handhelds also share the single unified rig path on the deck and shelf.
        for (system, rom) in [
            ("gb", "Tetris.gb"),
            ("gbc", "Zelda.gbc"),
            ("gba", "Advance Wars.gba"),
            ("nds", "Mario Kart.nds"),
            ("3ds", "Zelda.3ds"),
            ("gamegear", "Sonic.gg"),
            ("psp", "Wipeout.iso"),
            ("atarilynx", "California Games.lnx"),
            ("ngpc", "Metal Slug.ngc"),
            ("wonderswan", "Gunpey.ws"),
            ("pokemini", "Pokemon Party.min"),
            ("psvita", "Gravity Rush.vpk"),
        ] {
            assert!(is_desk_pixel_rig(system, Game::of(system, rom)), "{system}: handheld uses unified desk rig path");
        }
        assert!(is_desk_pixel_rig("gba-sp", Game::Gba), "gba-sp keeps its clamshell desk rig");

        // Top-protruding layered rigs report non-zero headroom so the deck scales them without top clipping.
        assert!(headroom_art("sega32x", Game::Cart, true) > 80.0, "sega32x hover headroom");
        assert!(headroom_art("sega32x", Game::Cart, false) > 15.0, "sega32x seated pause headroom");
        assert!(headroom_art("atarijaguar", Game::Cart, true) > 75.0, "atarijaguar hover headroom");
        assert!(headroom_art("pcenginecd", Game::Disc, true) > 55.0, "pcenginecd open-lid headroom");
        assert_eq!(headroom_art("pcenginecd", Game::Disc, false), 0.0, "pcenginecd closed pause needs no headroom");
        assert_eq!(headroom_art("snes", Game::Snes, true), 0.0, "multi-frame pixel rigs bake headroom in canvas");
    }

    #[test]
    fn cleaned_niche_rig_assets_have_no_bright_cutout_halo() {
        let count_bright_outer_edge = |sp: &crate::system_art::Sprite| -> usize {
            let (w, h) = (sp.w as usize, sp.h as usize);
            let mut bad = 0usize;
            for y in 0..h {
                for x in 0..w {
                    let p = sp.px[y * w + x];
                    if p >> 24 < 128 {
                        continue;
                    }
                    let on_outer_edge = x == 0
                        || y == 0
                        || x + 1 == w
                        || y + 1 == h
                        || sp.px[y * w + x - 1] >> 24 < 128
                        || sp.px[y * w + x + 1] >> 24 < 128
                        || sp.px[(y - 1) * w + x] >> 24 < 128
                        || sp.px[(y + 1) * w + x] >> 24 < 128;
                    if !on_outer_edge {
                        continue;
                    }
                    let r = (p >> 16) & 0xff;
                    let g = (p >> 8) & 0xff;
                    let b = p & 0xff;
                    if r.max(g).max(b) > 100 {
                        bad += 1;
                    }
                }
            }
            bad
        };
        for id in ["atarijaguar", "pcenginecd", "sega32x"] {
            let f = files_of(id, None).unwrap_or_else(|| panic!("{id}: missing rig"));
            let base = crate::system_art::decode(&f.base).expect("decode base");
            let halo = count_bright_outer_edge(&base);
            assert_eq!(halo, 0, "{id}/base.png still has {halo} bright cutout-halo border pixels");
            assert!(
                !base.px.iter().any(|&p| p == 0xff8c_93a3),
                "{id}/base.png still contains #8C93A3 shelf-outline rim pixels"
            );
            if id != "pcenginecd" {
                let over = crate::system_art::decode(f.over.as_deref().unwrap()).expect("decode over");
                assert!(
                    !over.px.iter().any(|&p| p == 0xff8c_93a3),
                    "{id}/over.png still contains #8C93A3 shelf-outline rim pixels"
                );
                assert!(
                    over.px.iter().zip(&base.px).all(|(o, b)| o >> 24 == 0 || o == b),
                    "{id}/over.png must remain pixel-identical to base.png wherever opaque"
                );
            }
        }
    }
}
