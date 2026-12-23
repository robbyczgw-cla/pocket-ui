//! Frames around the game picture ("Screen frame" in the pause menu). A frame is an image with a
//! *hole*: the rectangle where the game goes. It is drawn behind the picture whenever the picture
//! doesn't fill the screen (Native and Aspect scaling), scaled so that the hole lands exactly on the
//! game rectangle, so it grows and shrinks with the integer scale.
//!
//! Two sources:
//! - **Built-in** frames are drawn here in code at the exact output size, so they are pixel-sharp at
//!   every scale: a recessed screen lens for handhelds, a quiet monitor surround for home consoles.
//!   Original designs, no logos or lettering. They never run off the screen: each side is as wide as
//!   the space beside the picture allows, keeping a strip of true black at the panel edge.
//! - **Frame packs** in `<data>/frames/<pack>/` (`pack.json` plus PNGs, see docs/FRAMES.md), for the
//!   store, or a Batocera-style bezel set a player copies there (`<system>.png` beside a `<system>.info` that names
//!   the screen's place, in the folder or its `systems/`, [`info_frame`]). Auto uses the first installed pack (by
//!   folder name) that has a frame for the console, otherwise the built-in one.

use std::path::{Path, PathBuf};

use glow::HasContext;

use crate::video::Rect;

/// An RGBA image (premultiplied alpha, rows top to bottom) and where the game goes in it.
#[derive(Clone)]
pub struct Bezel {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub hole: Rect,
    /// The power light, painted live over the cached frame (`frame_led`).
    pub led: Option<crate::frame_led::Led>,
    /// A strip inside the hole that is not game picture and that the frame draws over, after the
    /// picture: the gap between the Nintendo DS's two screens, where the Twin frame's hinge goes.
    pub inlay: Option<Rect>,
}

impl Bezel {
    pub fn new(w: u32, h: u32, rgba: Vec<u8>, hole: Rect) -> Self {
        Bezel { w, h, rgba, hole, led: None, inlay: None }
    }

    /// Puts a power light of `model` at `spot`: keeps the frame under it for live updates and paints it
    /// steady (what the light shows with a full battery, and always with Power lights off).
    pub fn with_led(mut self, spot: crate::frame_led::Spot, model: crate::frame_led::Model) -> Self {
        let led = crate::frame_led::capture(spot, &self.rgba, self.w, self.h);
        let patch = crate::frame_led::paint(&led, model.steady(), self.hole);
        crate::frame_led::blit(&mut self.rgba, self.w, led.rect, &patch);
        self.led = Some(led);
        self
    }

    /// Where the whole image goes, in viewport pixels, so that its hole covers `game` exactly. Each
    /// axis scales on its own, so the hole always matches; it may reach past the screen.
    pub fn placement(&self, game: Rect) -> (f32, f32, f32, f32) {
        let sx = game.w as f32 / self.hole.w.max(1) as f32;
        let sy = game.h as f32 / self.hole.h.max(1) as f32;
        (game.x as f32 - self.hole.x as f32 * sx, game.y as f32 - self.hole.y as f32 * sy, self.w as f32 * sx, self.h as f32 * sy)
    }
}

/// An installed pack's frame as the picture's place sees it: the size of its picture and the hole in it, in its own
/// pixels. A set made for a screen of the same shape fills that screen when the picture lies exactly on the hole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PackWindow {
    pub w: u32,
    pub h: u32,
    pub hole: Rect,
}

/// The pack frame `Layer::draw` uses for `system` on a `screen` (`find_pack_frame_in`), with the size of its picture
/// from the PNG's header. None without one, or when the header can't be read.
pub fn pack_window(dirs: &[PathBuf], system: &str, screen: (u32, u32)) -> Option<PackWindow> {
    pack_window_at(dirs, system, screen).map(|(_, w)| w)
}

/// `pack_window` with the resolved frame snapshot so callers (like `Layer`) reuse the exact
/// already-read PNG bytes without reopening the file on disk.
fn pack_window_resolved_at(dirs: &[PathBuf], system: &str, screen: (u32, u32)) -> Option<(ResolvedPackFrame, PackWindow)> {
    let frame = find_pack_frame_resolved_in(dirs, system, screen)?;
    let (w, h) = frame.dimensions()?;
    let hole = frame.hole;
    (hole.x + hole.w <= w && hole.y + hole.h <= h).then_some((frame, PackWindow { w, h, hole }))
}

/// `pack_window` with the path of the frame's picture.
fn pack_window_at(dirs: &[PathBuf], system: &str, screen: (u32, u32)) -> Option<(PathBuf, PackWindow)> {
    pack_window_resolved_at(dirs, system, screen).map(|(f, w)| (f.path, w))
}

/// Where the picture goes in a pack frame whose hole lies off the screen's centre, such as a set with the console's
/// name in a band below the screen (`gba-640x480`: the hole is the top 427 rows of 640x480). The frame is stretched to
/// the screen, and the hole with it; the picture goes into that window rather than the middle of the screen, so all of
/// the band stays on the screen. Aspect fills the window in the game's shape, Integer and Integer, smaller take the
/// largest whole step that fits it; the frame then stands centred on the screen. None when the hole is centred to within
/// a pixel of the set's picture: the picture stays where Screen scaling puts it and never shrinks for the frame.
pub fn pack_rect(pack: PackWindow, scaling: crate::video::Scaling, view_w: u32, view_h: u32, src_w: u32, src_h: u32, aspect: f32) -> Option<Rect> {
    use crate::video::Scaling;
    if !matches!(scaling, Scaling::Native | Scaling::IntegerSmaller | Scaling::Aspect) {
        return None;
    }
    let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
    let (sx, sy) = (vw / pack.w.max(1) as f32, vh / pack.h.max(1) as f32);
    let (x0, x1) = ((pack.hole.x as f32 * sx).round(), ((pack.hole.x + pack.hole.w) as f32 * sx).round().min(vw));
    let (y0, y1) = ((pack.hole.y as f32 * sy).round(), ((pack.hole.y + pack.hole.h) as f32 * sy).round().min(vh));
    let (ww, wh) = (x1 - x0, y1 - y0);
    // In the set's own pixels, so a set whose sides differ by a pixel counts as centred on every screen.
    let centre_off = |at: u32, len: u32, total: u32| (at as f32 + len as f32 / 2.0 - total as f32 / 2.0).abs();
    let off_centre = centre_off(pack.hole.x, pack.hole.w, pack.w).max(centre_off(pack.hole.y, pack.hole.h, pack.h));
    if ww < 1.0 || wh < 1.0 || off_centre <= 1.0 {
        return None;
    }
    let r = crate::video::dest_rect(scaling, ww as u32, wh as u32, src_w, src_h, aspect);
    let (mut pw, mut ph) = (r.w as f32, r.h as f32);
    // Aspect: a picture within a pixel of the window fills it, so the frame meets the screen's edges exactly.
    if scaling == Scaling::Aspect {
        if (ww - pw).abs() <= 1.0 {
            pw = ww;
        }
        if (wh - ph).abs() <= 1.0 {
            ph = wh;
        }
    }
    // The frame grows with the picture, its hole on it: stand it centred on the screen.
    let (fx, fy) = (pw / ww, ph / wh);
    let x = ((vw - vw * fx) / 2.0 + x0 * fx).round().clamp(0.0, vw - pw);
    let y = ((vh - vh * fy) / 2.0 + y0 * fy).round().clamp(0.0, vh - ph);
    Some(Rect { x: x as u32, y: y as u32, w: pw as u32, h: ph as u32 })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Style {
    /// A dark screen lens with the LCD set into it, and a small power light.
    Handheld,
    /// A monitor surround: a thin black gap, then a dark bezel lit faintly by the picture.
    Monitor,
    /// The handheld lens inside a wider body of moulded plastic in a colourway.
    Shell(Colourway),
    /// A curved-screen TV: dark tube glass in a rounded opening, an inner bezel and a cabinet.
    Crt(Cabinet),
    /// An arcade cabinet's glossy black bezel with soft coloured light strips at the sides.
    Arcade,
    /// A thin rounded outline glowing softly in a colour (0xRRGGBB, the console's stripe colour).
    Glow(u32),
    /// A brick-shaped handheld: darker screen glass with one large rounded corner bottom right, two
    /// thin coloured lines above the picture, a power light left of it.
    Brick(BrickColour),
    /// A slimmer handheld in brushed metal (or clear plastic), with tighter glass.
    PocketSlim(SlimFinish),
    /// An opened clamshell's lid, with the hinge along the bottom.
    Clamshell(ClamFinish),
    /// A landscape body with rounded wings, shoulder bumps and a speaker grille.
    Wide,
    /// Two screens stacked, with a hinge between them (the Nintendo DS picture stacked).
    Twin,
    /// A piano-black wide body with oval ends and a diagonal sheen.
    Gloss,
    /// A minimal body in pastel or see-through plastic.
    Swan(SwanFinish),
    /// A brushed metal faceplate around a small screen window.
    Watch(WatchFinish),
    /// A red and black visor around the picture.
    Goggles,
    /// A grey professional monitor: flat-ish tube, crisp glass and a row of controls below.
    Studio,
    /// A small portable TV with a telescopic antenna and a tuning dial.
    PortableTv,
    /// A faux-wood panel with a ribbed black band on top.
    Woodgrain,
    /// The Console frame (`frames_v2.rs`): a look-alike of the console with its name, filling the screen.
    V2(crate::frames_v2::Design),
    /// The upper lid of a dual-screen handheld (DS, GBA DS, 3DS) around a single split screen, with no centre hinge.
    TopLid(TopLid),
}

/// Finish for a dual-screen top-lid frame (`Style::TopLid`), calibrated for dark OLED panels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum TopLidFinish {
    #[default]
    Onyx,
    Titanium,
    Graphite,
    Indigo,
    Platinum,
    Cobalt,
    FlameRed,
    Cosmo,
}

/// Console design for a dual-screen top-lid frame (`Style::TopLid`), drawn on the main display while a game splits
/// across two displays.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum TopLid {
    Ds(TopLidFinish),
    GbaDs(TopLidFinish),
    N3ds(TopLidFinish),
}

/// The top-lid frame style for `system` while a dual-screen split is active, respecting the chosen `mode` and
/// Clamshell finish.
pub fn top_lid_style(system: &str, mode: crate::video::FrameMode, clam: ClamFinish) -> Style {
    use crate::video::FrameMode;
    match system {
        "gba" | "gbah" | "gbav" => {
            let finish = match mode {
                FrameMode::Clamshell => match clam {
                    ClamFinish::Platinum => TopLidFinish::Platinum,
                    ClamFinish::Cobalt => TopLidFinish::Cobalt,
                    ClamFinish::FlameRed => TopLidFinish::FlameRed,
                    ClamFinish::Graphite => TopLidFinish::Graphite,
                },
                FrameMode::Console | FrameMode::Wide => TopLidFinish::Indigo,
                _ => TopLidFinish::Graphite,
            };
            Style::TopLid(TopLid::GbaDs(finish))
        }
        "3ds" | "n3ds" => {
            let finish = match mode {
                FrameMode::Console => TopLidFinish::Titanium,
                _ => TopLidFinish::Cosmo,
            };
            Style::TopLid(TopLid::N3ds(finish))
        }
        _ => {
            let finish = match mode {
                FrameMode::Console => TopLidFinish::Titanium,
                _ => TopLidFinish::Onyx,
            };
            Style::TopLid(TopLid::Ds(finish))
        }
    }
}

/// A finish of one of the frames: parsed from its setting's value, unknown values are the first.
macro_rules! finish {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
        pub enum $name {
            #[default]
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn parse(s: &str) -> Self {
                Self::ALL.iter().copied().find(|f| f.value() == s).unwrap_or_default()
            }

            /// The setting's value for this finish.
            pub fn value(self) -> &'static str {
                match self {
                    $($name::$variant => $value),+
                }
            }
        }
    };
}

finish!(
    /// Colourways of the Brick frame.
    BrickColour { Grey = "grey", Clear = "clear", Red = "red", Yellow = "yellow", Green = "green", Black = "black" }
);
finish!(
    /// Finishes of the Pocket slim frame.
    SlimFinish { Silver = "silver", Clear = "clear" }
);
finish!(
    /// Finishes of the Clamshell frame.
    ClamFinish { Platinum = "platinum", Cobalt = "cobalt", FlameRed = "flame", Graphite = "graphite" }
);
finish!(
    /// Finishes of the Swan frame.
    SwanFinish { Pastel = "pastel", Skeleton = "skeleton" }
);
finish!(
    /// Finishes of the Watch frame.
    WatchFinish { Gold = "gold", Silver = "silver" }
);

/// Colourways of the Shell frame. Generic plastics, named by colour only.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Colourway {
    #[default]
    Grey,
    Indigo,
    ClearPurple,
    AtomicPurple,
    Black,
    White,
    GlacierBlue,
}

impl Colourway {
    pub fn parse(s: &str) -> Self {
        match s {
            "indigo" => Self::Indigo,
            "clear-purple" => Self::ClearPurple,
            "atomic-purple" => Self::AtomicPurple,
            "black" => Self::Black,
            "white" => Self::White,
            "glacier" => Self::GlacierBlue,
            _ => Self::Grey,
        }
    }
}

/// The CRT frame's cabinet.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Cabinet {
    #[default]
    Plastic,
    Wood,
}

impl Cabinet {
    pub fn parse(s: &str) -> Self {
        if s == "wood" {
            Self::Wood
        } else {
            Self::Plastic
        }
    }
}

/// The colour of a console's edge stripe on the shelf (0xRRGGBB); unknown systems get a muted
/// colour derived from the name. The Glow frame lights up in it.
pub fn system_colour(system: &str) -> u32 {
    match system {
        "nes" | "famicom" => 0xc8102e,
        "gb" => 0x8a9a3b,
        "gbc" => 0x2e8c9a,
        "gba" => 0x5b4aa6,
        "snes" | "sfc" => 0x7a6cb0,
        "megadrive" | "genesis" => 0xd4af37,
        "psx" => 0x9aa3ad,
        "n64" => 0x2e7d32,
        "psp" => 0x6b6f76,
        "nds" => 0xb0b6bd,
        "dreamcast" => 0xe2711d,
        "gamecube" => 0x6a5acd,
        "wii" | "wiiware" => 0x5aa9d6,
        "3ds" | "n3ds" => 0x6b7f8c,
        "ps2" => 0x2b46a8,
        "xbox" => 0x107c10,
        "saturn" => 0x5b5f7a,
        "settings" => 0x8a8f96,
        "favorites" => 0xd39a2c,
        "streaming" => 0x3f8f7a,
        // The PC-98's ivory case.
        "pc-9800" | "pc98" => 0xb5aa8f,
        _ => {
            let h = system.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
            let base = [0x8c6d5a, 0x5a7d8c, 0x7d8c5a, 0x8c5a7a, 0x5a8c7a, 0x7a5a8c];
            base[(h as usize) % base.len()]
        }
    }
}

/// How wide each style may get, as a share of the picture height.
fn reach(style: Style) -> f32 {
    match style {
        Style::Handheld => 0.085,
        Style::Monitor => 0.07,
        Style::Shell(_) => 0.26,
        Style::Crt(_) => 0.16,
        Style::Arcade => 0.13,
        Style::Glow(_) => 0.06,
        Style::Brick(_) => 0.26,
        Style::PocketSlim(_) => 0.2,
        Style::Clamshell(_) => 0.24,
        Style::Wide => 0.3,
        Style::Twin => 0.25,
        Style::Gloss => 0.27,
        Style::Swan(_) => 0.2,
        Style::Watch(_) => 0.24,
        Style::Goggles => 0.26,
        Style::Studio => 0.16,
        Style::PortableTv => 0.24,
        Style::Woodgrain => 0.2,
        // Fills the screen; its own window decides where the picture goes (`frames_v2::console_rect`).
        Style::V2(_) => 1.0,
        Style::TopLid(_) => 0.26,
    }
}

/// The frame's width on each side of `game`, [left, right, top, bottom] in output pixels: as wide
/// as the style wants, but never to the panel edge, where a strip of black stays.
pub fn bands(style: Style, view_w: u32, view_h: u32, game: Rect) -> [f32; 4] {
    let want = game.h as f32 * reach(style);
    let side = |m: f32| (m - (m * 0.15).clamp(4.0, 16.0)).min(want).max(0.0);
    let (gx1, gy1) = ((game.x + game.w) as f32, (game.y + game.h) as f32);
    [side(game.x as f32), side(view_w as f32 - gx1), side(game.y as f32), side(view_h as f32 - gy1)]
}

const HANDHELDS: &[&str] = &["gamegear", "ngp", "ngpc", "atarilynx", "lynx", "pokemini"];

/// Auto's built-in frame for a console (an installed pack's frame still comes first): the handheld
/// it ran on, in spirit; the lens for other handhelds; the monitor surround for everything else.
pub fn style_for(system: &str) -> Style {
    match system {
        "gb" | "gbh" => Style::Brick(BrickColour::Grey),
        "gbc" | "gbch" => Style::PocketSlim(SlimFinish::Clear),
        "gba" | "gbah" | "gbav" => Style::Wide,
        // Falls back to the lens when the screens aren't stacked (`frames_more::twin`).
        "nds" => Style::Twin,
        "psp" => Style::Gloss,
        "wonderswan" => Style::Swan(SwanFinish::Pastel),
        "wonderswancolor" => Style::Swan(SwanFinish::Skeleton),
        "gameandwatch" => Style::Watch(WatchFinish::Gold),
        "virtualboy" => Style::Goggles,
        "atari2600" | "atari7800" => Style::Woodgrain,
        _ if HANDHELDS.contains(&system) => Style::Handheld,
        _ => Style::Monitor,
    }
}

pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Signed distance to a rounded rectangle (negative inside).
pub(crate) fn sd_round_rect(x: f32, y: f32, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy, hw, hh) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    let qx = (x - cx).abs() - (hw - r);
    let qy = (y - cy).abs() - (hh - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Cheap per-pixel noise in -0.5..0.5, used as dither: dark gradients would band visibly on OLED.
pub(crate) fn noise(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ 0x9e37_79b9;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h & 0xffff) as f32 / 65535.0 - 0.5
}

/// Draws a built-in frame at the viewport's size around `game`. `px` is output pixels per game
/// pixel (the integer scale at Native). None when there is no room for a frame.
pub fn generate(style: Style, view_w: u32, view_h: u32, game: Rect, px: f32) -> Option<Bezel> {
    if let Style::V2(d) = style {
        return crate::frames_v2::generate(d, view_w, view_h, game, px);
    }
    let b = bands(style, view_w, view_h, game);
    if b.iter().cloned().fold(0.0, f32::max) < 6.0 {
        return None;
    }
    match style {
        Style::Handheld | Style::Monitor => classic(style, view_w, view_h, game, px, b),
        Style::Shell(c) => crate::frames::shell(c, view_w, view_h, game, px, b),
        Style::Crt(c) => Some(crate::frames::crt(c, view_w, view_h, game, px, b)),
        Style::Arcade => Some(crate::frames::arcade(view_w, view_h, game, px, b)),
        Style::Glow(rgb) => Some(crate::frames::glow(rgb, view_w, view_h, game, px, b)),
        Style::Brick(c) => Some(crate::frames_more::brick(c, view_w, view_h, game, px, b)),
        Style::PocketSlim(f) => Some(crate::frames_more::pocket(f, view_w, view_h, game, px, b)),
        Style::Clamshell(f) => Some(crate::frames_more::clamshell(f, view_w, view_h, game, px, b)),
        Style::Wide => Some(crate::frames_more::wide(view_w, view_h, game, px, b)),
        Style::Twin => crate::frames_more::twin(view_w, view_h, game, px, b),
        Style::Gloss => Some(crate::frames_more::gloss(view_w, view_h, game, px, b)),
        Style::Swan(f) => Some(crate::frames_more::swan(f, view_w, view_h, game, px, b)),
        Style::Watch(f) => Some(crate::frames_more::watch(f, view_w, view_h, game, px, b)),
        Style::Goggles => Some(crate::frames_more::goggles(view_w, view_h, game, px, b)),
        Style::Studio => Some(crate::frames_tv::studio(view_w, view_h, game, px, b)),
        Style::PortableTv => Some(crate::frames_tv::portable(view_w, view_h, game, px, b)),
        Style::Woodgrain => Some(crate::frames_tv::woodgrain(view_w, view_h, game, px, b)),
        Style::V2(_) => None,
        Style::TopLid(lid) => Some(crate::frames_more::top_lid(lid, view_w, view_h, game, px, b)),
    }
}

/// The two original styles, with each side `[left, right, top, bottom]` wide. The Shell frame uses
/// the handheld lens of this with narrower bands, inside its body.
pub(crate) fn classic(style: Style, view_w: u32, view_h: u32, game: Rect, px: f32, [bl, br, bt, bb]: [f32; 4]) -> Option<Bezel> {
    let (gx0, gy0, gx1, gy1) = (game.x as f32, game.y as f32, (game.x + game.w) as f32, (game.y + game.h) as f32);
    if bl.max(br).max(bt).max(bb) < 2.0 {
        return None;
    }
    let plate = (gx0 - bl, gy0 - bt, gx1 + br, gy1 + bb);
    // Corner radius from the picture size; small enough that every corner of the hole stays inside.
    let mut radius = game.h as f32 * if style == Style::Handheld { 0.03 } else { 0.045 };
    for (a, b) in [(bl, bt), (br, bt), (bl, bb), (br, bb)] {
        if a < radius && b < radius {
            radius = a.max(b);
        }
    }
    let px = px.max(1.0);

    // Palette, sRGB 0..1. Handheld: warm charcoal plastic. Monitor: neutral graphite.
    let (top, bottom) = match style {
        Style::Handheld => ([0.112, 0.110, 0.122], [0.062, 0.061, 0.068]),
        _ => ([0.085, 0.085, 0.088], [0.047, 0.047, 0.049]),
    };
    // Power light: on the wider of the left and top bands, if one has room.
    let led = (style == Style::Handheld)
        .then(|| {
            if bl >= 34.0 {
                Some((gx0 - bl / 2.0, gy0 + game.h as f32 * 0.24))
            } else if bt >= 34.0 {
                Some((gx0 + game.w as f32 * 0.045, gy0 - bt / 2.0))
            } else {
                None
            }
        })
        .flatten();
    let led_r = (px * 0.75).clamp(3.5, 5.5);

    let recess = (px * 0.7).clamp(2.0, 6.0);
    let gap = (px * 0.5).clamp(2.0, 4.0);
    // Shaded on all cores (`frames::Canvas::paint`, the same arithmetic as when this was one loop here, pixel for
    // pixel): the Monitor frame of a home console covers most of the screen.
    let mut canvas = crate::frames::Canvas::new(view_w, view_h);
    canvas.paint(plate, game, |fx, fy| {
        let d = sd_round_rect(fx, fy, plate, radius);
        let cover = (0.5 - d).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return None;
        }
        // Plate: vertical gradient over its height.
        let t = ((fy - plate.1) / (plate.3 - plate.1)).clamp(0.0, 1.0);
        let mut c = [0f32; 3];
        for i in 0..3 {
            c[i] = top[i] + (bottom[i] - top[i]) * t;
        }
        let mut add = 0.0;
        // Bevel along the outer edge, lit from above: the top edge catches light, the bottom one
        // falls into shadow.
        if d > -4.0 {
            let ny = (sd_round_rect(fx, fy + 1.0, plate, radius) - sd_round_rect(fx, fy - 1.0, plate, radius)) / 2.0;
            let edge = smoothstep(-4.0, -1.0, d) * (1.0 - smoothstep(-0.5, 0.5, d));
            add += edge * (0.07 * (-ny).max(0.0) + 0.018 - 0.03 * ny.max(0.0));
        }
        // Distance to the picture, and which side of it this pixel is on.
        let dx = (gx0 - fx).max(fx - gx1).max(0.0);
        let dy = (gy0 - fy).max(fy - gy1).max(0.0);
        let dh = (dx * dx + dy * dy).sqrt();
        let below = if fy > gy1 { 1.0 } else if fy < gy0 { 0.0 } else { 0.5 };
        match style {
            Style::Handheld => {
                // A faint diagonal sheen across the upper left of the lens.
                let u = (fx - plate.0) / (plate.2 - plate.0) + 0.55 * (fy - plate.1) / (plate.3 - plate.1);
                add += 0.016 * smoothstep(0.05, 0.3, u) * (1.0 - smoothstep(0.3, 0.62, u));
                // The LCD sits in a well: dark walls, the lower one lit, and a fine lip around it.
                if dh < recess {
                    let wall = 0.010 + 0.034 * below;
                    c = [wall, wall, wall * 1.08];
                    add = 0.0;
                } else if dh < recess + 1.5 {
                    add += 0.035 * below - 0.012 * (1.0 - below) + 0.01;
                }
            }
            _ => {
                if dh < gap {
                    c = [0.0, 0.0, 0.0];
                    add = 0.0;
                } else {
                    // Light from the picture falling on the bezel.
                    add += 0.03 * (-(dh - gap) / (px * 5.0)).exp();
                }
            }
        }
        Some(([c[0] + add, c[1] + add, c[2] + add], cover))
    });
    // The lens's light is live (`frame_led`): a Game Gear's red light, flashing on a low battery.
    let b = canvas.done(game);
    Some(match led {
        Some((x, y)) => b.with_led(crate::frame_led::Spot { x, y, r: led_r }, crate::frame_led::Model::RedFlashes),
        None => b,
    })
}

/// One frame of a pack: the systems it is for, its image and the hole in image pixels.
#[derive(serde::Deserialize, serde::Serialize, Clone, Debug, PartialEq)]
pub struct PackFrame {
    pub systems: Vec<String>,
    pub image: String,
    pub hole: [u32; 4],
}

/// `pack.json`. Name, author and licence are shown by the store; the frames are what we draw.
#[derive(serde::Deserialize, serde::Serialize, Clone, Debug, PartialEq)]
pub struct Pack {
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    pub frames: Vec<PackFrame>,
}

/// The folders frame packs and bezel sets are read from, in this order: `frames` in pocket-ui's data folder (the store
/// installs there, and pocket-ui makes it on start, `make_frames_dir`), then `frames` in the games folder beside `bios`,
/// which a computer shows without hidden folders. A frame in the first folder wins over one in the second.
pub fn frame_dirs(data_dir: &Path, bios_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.join("frames")];
    if let Some(games) = bios_dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        let beside_bios = games.join("frames");
        if !dirs.contains(&beside_bios) {
            dirs.push(beside_bios);
        }
    }
    dirs
}

/// Makes `<data>/frames`, so a player who opens the card on a computer sees where bezel sets go. A card that can't be
/// written (read only, full) just has no folder: nothing else depends on it.
pub fn make_frames_dir(data_dir: &Path) {
    let _ = std::fs::create_dir_all(data_dir.join("frames"));
}

/// Hard cap for a community bezel PNG on disk or over HTTP (8 MiB).
pub const MAX_CUSTOM_BEZEL_BYTES: u64 = 8 << 20;
/// Maximum community bezel dimensions in pixels (2560x1600 = 4.096M pixels).
pub const MAX_CUSTOM_BEZEL_W: u32 = 2560;
pub const MAX_CUSTOM_BEZEL_H: u32 = 1600;
pub const MAX_CUSTOM_BEZEL_PIXELS: u64 = 2560 * 1600;
/// Maximum internal allocation allowed to the PNG decoder for a bezel (24 MiB).
pub const BEZEL_DECODER_BYTES: usize = 24 << 20;
/// Alpha value below which a bezel pixel counts as transparent gameplay window.
pub const ALPHA_HOLE_THRESHOLD: u8 = 16;
/// Minimum width and height fraction of the image that a valid transparent game window must cover.
pub const MIN_HOLE_FRACTION: f64 = 0.20;

/// A validated, re-encoded community bezel PNG with its detected transparent gameplay window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedBezel {
    pub w: u32,
    pub h: u32,
    pub hole: Rect,
    pub png: Vec<u8>,
}

/// Whether `system` is a recognised console ID allowed for community bezel uploads and lookups.
pub fn valid_system_id(system: &str) -> bool {
    if !crate::custom_theme::valid_slug(system) {
        return false;
    }
    if crate::systems::catalog(system).is_some() {
        return true;
    }
    matches!(
        system,
        "gbh" | "gbch" | "gbah" | "gbav" | "ggh" | "famicom" | "nesh" | "sfc" | "snesh"
            | "genesis" | "genh" | "megadriveh" | "megadrive-japan" | "tg16" | "tg16cd"
            | "megacd" | "megacdjp" | "lynx" | "wswan" | "wswanc" | "sg1000" | "pico8" | "tic80"
    )
}

/// Detects the largest contiguous transparent axis-aligned gameplay window (`alpha < ALPHA_HOLE_THRESHOLD`) inside an
/// RGBA8 bezel image using an O(w * h) histogram stack pass.
///
/// Rejects images with no opaque bezel art (all-transparent), images with no transparent cutout (all-opaque), or
/// cutouts smaller than 20% of width or 20% of height.
pub fn detect_alpha_hole(w: u32, h: u32, rgba: &[u8]) -> Option<Rect> {
    if w == 0 || h == 0 || (w as u64).saturating_mul(h as u64) > MAX_CUSTOM_BEZEL_PIXELS {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    let (wi, hi) = (w as usize, h as usize);
    let mut opaque_count: usize = 0;
    let mut heights = vec![0u32; wi];
    let mut stack: Vec<(usize, u32)> = Vec::with_capacity(wi + 1);
    let mut best_area: u64 = 0;
    let mut best_rect = Rect { x: 0, y: 0, w: 0, h: 0 };

    for y in 0..hi {
        let row = &rgba[y * wi * 4..(y + 1) * wi * 4];
        for x in 0..wi {
            let a = row[x * 4 + 3];
            if a >= 128 {
                opaque_count += 1;
            }
            if a < ALPHA_HOLE_THRESHOLD {
                heights[x] += 1;
            } else {
                heights[x] = 0;
            }
        }
        stack.clear();
        for x in 0..=wi {
            let cur_h = if x < wi { heights[x] } else { 0 };
            let mut start = x;
            while let Some(&(sx, sh)) = stack.last() {
                if sh <= cur_h {
                    break;
                }
                stack.pop();
                let rw = (x - sx) as u32;
                let area = rw as u64 * sh as u64;
                if area > best_area {
                    best_area = area;
                    best_rect = Rect {
                        x: sx as u32,
                        y: (y as u32 + 1) - sh,
                        w: rw,
                        h: sh,
                    };
                }
                start = sx;
            }
            if stack.last().is_none_or(|&(_, sh)| sh < cur_h) {
                stack.push((start, cur_h));
            }
        }
    }

    // Reject completely blank/transparent images (must have at least 1% opaque bezel artwork).
    if opaque_count * 100 < wi * hi {
        return None;
    }
    let min_w = (w as f64 * MIN_HOLE_FRACTION).ceil() as u32;
    let min_h = (h as f64 * MIN_HOLE_FRACTION).ceil() as u32;
    if best_rect.w < min_w.max(1) || best_rect.h < min_h.max(1) {
        return None;
    }
    if best_rect.x == 0 && best_rect.y == 0 && best_rect.w == w && best_rect.h == h {
        return None;
    }
    if best_rect.x.saturating_add(best_rect.w) > w || best_rect.y.saturating_add(best_rect.h) > h {
        return None;
    }
    Some(best_rect)
}

/// Validates raw community bezel PNG bytes (byte cap, IHDR size cap, bounded PNG decoding, automatic transparent
/// window detection) and re-encodes clean straight-RGBA8 PNG bytes without ancillary metadata chunks.
pub fn validate_and_decode_bezel_png(bytes: &[u8]) -> Result<ValidatedBezel, String> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_CUSTOM_BEZEL_BYTES {
        return Err("Bezel PNG must be under 8 MB.".into());
    }
    let (w, h) = crate::custom_theme::png_header_size(bytes)
        .ok_or_else(|| "File is not a valid PNG.".to_string())?;
    if w == 0 || h == 0 || w > MAX_CUSTOM_BEZEL_W || h > MAX_CUSTOM_BEZEL_H || (w as u64) * (h as u64) > MAX_CUSTOM_BEZEL_PIXELS {
        return Err(format!("Bezel PNG dimensions {w}x{h} exceed the limit ({MAX_CUSTOM_BEZEL_W}x{MAX_CUSTOM_BEZEL_H})."));
    }
    let rgba = decode_straight_rgba_bounded(bytes, w, h)
        .ok_or_else(|| "Could not decode bezel PNG.".to_string())?;
    let hole = detect_alpha_hole(w, h, &rgba)
        .ok_or_else(|| "No transparent game window found in this PNG.".to_string())?;
    let mut clean = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut clean, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|_| "Could not encode bezel PNG.".to_string())?;
        writer.write_image_data(&rgba).map_err(|_| "Could not write bezel PNG data.".to_string())?;
    }
    if clean.len() as u64 > MAX_CUSTOM_BEZEL_BYTES {
        return Err("Re-encoded bezel PNG exceeds 8 MB.".into());
    }
    Ok(ValidatedBezel { w, h, hole, png: clean })
}

fn decode_straight_rgba_bounded(bytes: &[u8], expect_w: u32, expect_h: u32) -> Option<Vec<u8>> {
    std::panic::catch_unwind(|| {
        let mut reader = crate::image::png_reader_with_limits(std::io::Cursor::new(bytes), BEZEL_DECODER_BYTES)?;
        let info = reader.info();
        if info.width != expect_w || info.height != expect_h {
            return None;
        }
        let max_buf = (MAX_CUSTOM_BEZEL_PIXELS as usize).saturating_mul(4);
        if reader.output_buffer_size() > max_buf {
            return None;
        }
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut buf).ok()?;
        let data = &buf[..frame.buffer_size()];
        let rgba: Vec<u8> = match frame.color_type {
            png::ColorType::Rgba => data.to_vec(),
            png::ColorType::Rgb => data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            png::ColorType::GrayscaleAlpha => data.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => return None,
        };
        (rgba.len() == (expect_w as usize) * (expect_h as usize) * 4).then_some(rgba)
    })
    .ok()
    .flatten()
}

/// Serializes in-process bezel pair reads (`info_frame`) against atomic PNG + `.info` publication
/// (`web::customize::commit_bezel_pair`) so readers never observe a half-swapped pair.
static BEZEL_PAIR_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// Acquires a shared read lock around bezel PNG + `.info` pair resolution.
pub fn pair_read_lock() -> std::sync::RwLockReadGuard<'static, ()> {
    BEZEL_PAIR_LOCK.read().unwrap_or_else(|e| e.into_inner())
}

/// Acquires an exclusive write lock around bezel PNG + `.info` pair publication and rollback.
pub fn pair_write_lock() -> std::sync::RwLockWriteGuard<'static, ()> {
    BEZEL_PAIR_LOCK.write().unwrap_or_else(|e| e.into_inner())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Formats a standard `.info` JSON sidecar describing `hole` within a `w` x `h` bezel image.
pub fn info_json_for_hole(w: u32, h: u32, hole: Rect) -> Vec<u8> {
    let right = w.saturating_sub(hole.x.saturating_add(hole.w));
    let bottom = h.saturating_sub(hole.y.saturating_add(hole.h));
    serde_json::json!({
        "width": w,
        "height": h,
        "top": hole.y,
        "left": hole.x,
        "bottom": bottom,
        "right": right
    })
    .to_string()
    .into_bytes()
}

/// Formats a `.info` JSON sidecar bound to `png_bytes` via `png_sha256` so readers never pair a
/// stale `.info` with a newer PNG image even across processes or after a failed rollback.
pub fn info_json_for_bezel(w: u32, h: u32, hole: Rect, png_bytes: &[u8]) -> Vec<u8> {
    let right = w.saturating_sub(hole.x.saturating_add(hole.w));
    let bottom = h.saturating_sub(hole.y.saturating_add(hole.h));
    serde_json::json!({
        "width": w,
        "height": h,
        "top": hole.y,
        "left": hole.x,
        "bottom": bottom,
        "right": right,
        "png_sha256": sha256_hex(png_bytes),
    })
    .to_string()
    .into_bytes()
}

/// A resolved pack or community bezel frame carrying the exact PNG bytes read during resolution
/// (under `pair_read_lock()` for `.info` and standalone bezels) so decoding and cache keying never
/// reopen the file on disk.
#[derive(Clone, Debug)]
pub struct ResolvedPackFrame {
    pub path: PathBuf,
    pub hole: Rect,
    /// SHA-256 hex digest of the PNG bytes read during resolution.
    pub digest: Option<String>,
    /// Exact PNG bytes read during resolution, kept in memory until decoded and uploaded.
    pub png: Option<std::sync::Arc<[u8]>>,
}

impl ResolvedPackFrame {
    /// Image dimensions parsed from the in-memory PNG bytes when available, avoiding a second open.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        match &self.png {
            Some(bytes) => crate::custom_theme::png_header_size(bytes)
                .filter(|&(w, h)| w > 0 && h > 0 && crate::image::size_ok(w, h)),
            None => crate::image::png_size(&self.path),
        }
    }

    /// Builds a [`crate::frame_cache::Recipe::Pack`] bound to this frame's in-memory PNG snapshot.
    pub fn to_recipe(&self) -> crate::frame_cache::Recipe {
        crate::frame_cache::Recipe::Pack {
            path: self.path.clone(),
            hole: self.hole,
            png: self.png.clone().zip(self.digest.clone()),
        }
    }
}

/// Reads a regular non-symlink file bounded to `max_bytes`.
fn read_bounded_regular(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    #[cfg(unix)]
    {
        let dir = path.parent()?;
        let name = path.file_name()?;
        let dir_fd = crate::fsutil::dirfd::DirFd::open_root_no_follow(dir).ok()?;
        let (file, _) = dir_fd.open_file_read(name).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
            return None;
        }
        let mut out = Vec::with_capacity(meta.len() as usize);
        let n = file.take(max_bytes + 1).read_to_end(&mut out).ok()?;
        if n as u64 > max_bytes {
            return None;
        }
        Some(out)
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        let mut out = Vec::with_capacity(meta.len() as usize);
        let n = file.take(max_bytes + 1).read_to_end(&mut out).ok()?;
        if n as u64 > max_bytes {
            return None;
        }
        Some(out)
    }
}

/// Reads a regular non-symlink PNG file bounded to `MAX_CUSTOM_BEZEL_BYTES`.
fn read_bounded_png(png: &Path) -> Option<Vec<u8>> {
    read_bounded_regular(png, MAX_CUSTOM_BEZEL_BYTES)
}

/// Detects the transparent gameplay cutout from already-read PNG bytes in RAM.
fn detect_alpha_hole_from_png_bytes(bytes: &[u8]) -> Option<Rect> {
    let (w, h) = crate::custom_theme::png_header_size(bytes)?;
    if w == 0 || h == 0 || w > MAX_CUSTOM_BEZEL_W || h > MAX_CUSTOM_BEZEL_H || (w as u64) * (h as u64) > MAX_CUSTOM_BEZEL_PIXELS {
        return None;
    }
    let rgba = decode_straight_rgba_bounded(bytes, w, h)?;
    detect_alpha_hole(w, h, &rgba)
}

/// The resolved pack frame (with its verified in-RAM PNG bytes) for `system` on a `screen` from
/// the first of `dirs` (`frame_dirs`) that has one.
pub fn find_pack_frame_resolved_in(dirs: &[PathBuf], system: &str, screen: (u32, u32)) -> Option<ResolvedPackFrame> {
    dirs.iter().find_map(|d| find_pack_frame_resolved(d, system, screen))
}

/// The pack frame for `system` on a `screen` from the first of `dirs` (`frame_dirs`) that has one.
pub fn find_pack_frame_in(dirs: &[PathBuf], system: &str, screen: (u32, u32)) -> Option<(PathBuf, Rect)> {
    find_pack_frame_resolved_in(dirs, system, screen).map(|f| (f.path, f.hole))
}

/// The resolved pack frame (with its verified in-RAM PNG bytes) for `system` on a `screen` from
/// the first pack (by folder name) in `frames_dir` that has one.
pub fn find_pack_frame_resolved(frames_dir: &Path, system: &str, screen: (u32, u32)) -> Option<ResolvedPackFrame> {
    let mut packs: Vec<PathBuf> = std::fs::read_dir(frames_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
        .collect();
    packs.sort();
    packs
        .into_iter()
        .find_map(|dir| match std::fs::read(dir.join("pack.json")) {
            Ok(bytes) => {
                let pack: Pack = serde_json::from_slice(&bytes).ok()?;
                let f = pack.frames.into_iter().find(|f| f.systems.iter().any(|s| s == system))?;
                let [x, y, w, h] = f.hole;
                // Only plain file names: a pack can't point outside its own folder.
                (w > 0 && h > 0 && !f.image.contains('/') && !f.image.contains("..")).then(|| {
                    let path = dir.join(&f.image);
                    let (digest, png) = match read_bounded_png(&path) {
                        Some(b) => {
                            let d = sha256_hex(&b);
                            (Some(d), Some(std::sync::Arc::from(b)))
                        }
                        None => (None, None),
                    };
                    ResolvedPackFrame { path, hole: Rect { x, y, w, h }, digest, png }
                })
            }
            Err(_) => info_frame_resolved(&dir, system, screen),
        })
        .or_else(|| info_frame_resolved(frames_dir, system, screen))
}

/// The pack frame for `system` on a `screen` (width, height) from the first pack (by folder name) in `frames_dir` that
/// has one: (image path, hole). A folder with a `pack.json` is one of ours; any other is read as a sidecar or
/// standalone transparent-hole PNG set, and standalone `<system>.png` files directly inside `frames_dir` work too.
pub fn find_pack_frame(frames_dir: &Path, system: &str, screen: (u32, u32)) -> Option<(PathBuf, Rect)> {
    find_pack_frame_resolved(frames_dir, system, screen).map(|f| (f.path, f.hole))
}

/// The screen shapes a sidecar bezel set may have a frame for, by the suffix of its file names (`gba-4_3.png`).
const INFO_SHAPES: [(&str, f32); 4] = [("4_3", 4.0 / 3.0), ("3_2", 1.5), ("1_1", 1.0), ("16_9", 16.0 / 9.0)];

/// The names a community bezel set may give our console: ours first, then common aliases where they differ.
fn info_names(system: &str) -> Vec<&str> {
    let other = match system {
        "gbh" => "gb",
        "gbch" => "gbc",
        "gbah" | "gbav" => "gba",
        "ggh" => "gamegear",
        "famicom" | "nesh" => "nes",
        "sfc" | "snesh" => "snes",
        "genesis" | "genh" | "megadriveh" | "megadrive-japan" => "megadrive",
        "tg16" => "pcengine",
        "tg16cd" => "pcenginecd",
        "megacd" | "megacdjp" => "segacd",
        "atarilynx" => "lynx",
        "wonderswan" => "wswan",
        "wonderswancolor" => "wswanc",
        "sg-1000" => "sg1000",
        "pico-8" => "pico8",
        "tic-80" => "tic80",
        _ => system,
    };
    if other == system { vec![system] } else { vec![system, other] }
}

/// Resolves a bezel for `system` in `dir` or its `systems/` folder under `pair_read_lock()`,
/// reading the PNG bytes exactly once and keeping those verified bytes in memory so callers
/// decode the exact image that was checked against `.info` (or `detect_alpha_hole`).
pub fn info_frame_resolved(dir: &Path, system: &str, screen: (u32, u32)) -> Option<ResolvedPackFrame> {
    let _pair_guard = pair_read_lock();
    let nearest = info_shape(screen);
    let (w, h) = screen;
    let names = info_names(system);
    let dirs = [dir.join("systems"), dir.to_path_buf()];
    // The screen's exact size in either folder first, then its shape, then the plain one.
    let exact = names.iter().map(|n| format!("{n}-{w}x{h}"));
    let shaped = names.iter().map(|n| format!("{n}-{nearest}"));
    let plain = names.iter().map(|n| n.to_string());
    exact.chain(shaped).chain(plain).find_map(|stem| {
        dirs.iter().find_map(|d| {
            let png = d.join(format!("{stem}.png"));
            let info = d.join(format!("{stem}.info"));
            resolve_info_pair(&png, &info)
        })
    })
}

/// A bezel for `system` in `dir` or its `systems/` folder: `<name>-<w>x<h>.png` made for exactly this
/// screen (`gba-640x480.png`), else `<name>-<shape>.png` for the shape nearest the screen's, else `<name>.png`, each with
/// its `.info` beside it (or, when no `.info` exists, automatic transparent window detection). Names are made here from
/// our console ids, never taken from the folder, so nothing outside it is read.
pub fn info_frame(dir: &Path, system: &str, screen: (u32, u32)) -> Option<(PathBuf, Rect)> {
    info_frame_resolved(dir, system, screen).map(|f| (f.path, f.hole))
}

/// The shape suffix nearest a screen's (`4_3` for 640x480 and 1024x768, `1_1` for 720x720, `16_9` for a TV).
pub fn info_shape((w, h): (u32, u32)) -> &'static str {
    let shape = w.max(1) as f32 / h.max(1) as f32;
    INFO_SHAPES.iter().min_by(|a, b| (a.1 - shape).abs().total_cmp(&(b.1 - shape).abs())).map_or("4_3", |s| s.0)
}

/// An `.info` is a few lines of JSON: anything larger is not one, and isn't read.
pub const INFO_MAX: u64 = 16 << 10;

fn resolve_info_pair(png: &Path, info: &Path) -> Option<ResolvedPackFrame> {
    #[derive(serde::Deserialize)]
    struct Info {
        width: f64,
        height: f64,
        #[serde(default)]
        top: f64,
        #[serde(default)]
        left: f64,
        #[serde(default)]
        bottom: f64,
        #[serde(default)]
        right: f64,
        #[serde(default)]
        png_sha256: Option<String>,
    }

    // Read the PNG bytes once (non-symlink, bounded to MAX_CUSTOM_BEZEL_BYTES).
    let png_bytes = read_bounded_png(png)?;
    let (w, h) = crate::custom_theme::png_header_size(&png_bytes)
        .filter(|&(w, h)| w > 0 && h > 0 && crate::image::size_ok(w, h))?;
    let digest = sha256_hex(&png_bytes);

    let hole = match std::fs::symlink_metadata(info) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => detect_alpha_hole_from_png_bytes(&png_bytes)?,
        Err(_) => return None,
        Ok(meta) => {
            if !meta.is_file() || meta.len() > INFO_MAX {
                return None;
            }
            let raw = read_bounded_regular(info, INFO_MAX)?;
            let i: Info = serde_json::from_slice(&raw).ok()?;
            let parse_info_rect = || -> Option<Rect> {
                let ok = |v: f64| v.is_finite() && v >= 0.0;
                if !(i.width > 0.0
                    && i.height > 0.0
                    && [i.width, i.height, i.top, i.left, i.bottom, i.right].into_iter().all(ok))
                {
                    return None;
                }
                // Both edges rounded, the size their difference: a scaled edge never pushes the hole past the picture.
                let (sx, sy) = (w as f64 / i.width, h as f64 / i.height);
                let (x0, x1) = ((i.left * sx).round(), (w as f64 - i.right * sx).round());
                let (y0, y1) = ((i.top * sy).round(), (h as f64 - i.bottom * sy).round());
                (x1 - x0 >= 1.0 && y1 - y0 >= 1.0 && x1 <= w as f64 && y1 <= h as f64).then_some(Rect {
                    x: x0 as u32,
                    y: y0 as u32,
                    w: (x1 - x0) as u32,
                    h: (y1 - y0) as u32,
                })
            };
            match i.png_sha256.as_deref() {
                Some(expected) if digest.eq_ignore_ascii_case(expected) => parse_info_rect()?,
                // Digest mismatch: never mix stale `.info` coordinates with a different PNG;
                // derive the hole directly from these exact already-read PNG bytes.
                Some(_) => detect_alpha_hole_from_png_bytes(&png_bytes)?,
                // Legacy `.info` without `png_sha256`: validate `.info`, then derive the cutout
                // directly from these exact in-RAM PNG bytes whenever the image has a transparent
                // window (falling back to `.info` only for overlay PNGs with no alpha cutout).
                None => {
                    let info_rect = parse_info_rect()?;
                    detect_alpha_hole_from_png_bytes(&png_bytes).unwrap_or(info_rect)
                }
            }
        }
    };

    Some(ResolvedPackFrame {
        path: png.to_path_buf(),
        hole,
        digest: Some(digest),
        png: Some(std::sync::Arc::from(png_bytes)),
    })
}

/// Decodes PNG bytes already in memory as premultiplied RGBA (grey, RGB, palette and 16-bit are
/// converted), enforcing the bezel size and decoder-memory limits without touching disk.
pub fn decode_png_rgba_bytes(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_CUSTOM_BEZEL_BYTES {
        return None;
    }
    std::panic::catch_unwind(|| {
        // Bounded like every PNG (`image::png_reader_with_limits`).
        let mut reader = crate::image::png_reader_with_limits(std::io::Cursor::new(bytes), BEZEL_DECODER_BYTES)?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).ok()?;
        let data = &buf[..info.buffer_size()];
        let pm = |r: u8, g: u8, b: u8, a: u8| {
            let s = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            [s(r), s(g), s(b), a]
        };
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => data.chunks_exact(4).flat_map(|p| pm(p[0], p[1], p[2], p[3])).collect(),
            png::ColorType::Rgb => data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            png::ColorType::GrayscaleAlpha => data.chunks_exact(2).flat_map(|p| pm(p[0], p[0], p[0], p[1])).collect(),
            png::ColorType::Grayscale => data.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
            png::ColorType::Indexed => return None,
        };
        Some((info.width, info.height, rgba))
    })
    .ok()
    .flatten()
}

/// A PNG as premultiplied RGBA (grey, RGB, palette and 16-bit are converted), refusing symlinks on Unix.
pub fn load_png_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let bytes = read_bounded_png(path)?;
    decode_png_rgba_bytes(&bytes)
}

/// Writes `bezel` as a one-frame pack (`pack.json` and `<system>.png`): a template for frame
/// designers and a test pack for the loader. The PNG is straight (not premultiplied) alpha.
pub fn write_pack(dir: &Path, name: &str, system: &str, bezel: &Bezel) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let file = format!("{system}.png");
    let straight: Vec<u8> = bezel
        .rgba
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            let s = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
            [s(p[0]), s(p[1]), s(p[2]), p[3]]
        })
        .collect();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(dir.join(&file))?), bezel.w, bezel.h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&straight)).map_err(std::io::Error::other)?;
    let h = bezel.hole;
    let pack = Pack {
        name: name.to_string(),
        author: "pocket-ui".into(),
        license: "MIT".into(),
        frames: vec![PackFrame { systems: vec![system.to_string()], image: file, hole: [h.x, h.y, h.w, h.h] }],
    };
    std::fs::write(dir.join("pack.json"), serde_json::to_vec_pretty(&pack).map_err(std::io::Error::other)?)
}

/// CPU stand-in for the GPU path, for previews on the desktop: black screen, the frame placed on
/// `game`, the picture scaled nearest-neighbour into it (no sharpness or effect). RGBA, opaque.
pub fn compose(view_w: u32, view_h: u32, game: Rect, bezel: Option<&Bezel>, pic_w: u32, pic_h: u32, pic: &[u32]) -> Vec<u8> {
    let mut out = vec![0u8; (view_w * view_h * 4) as usize];
    for p in out.chunks_exact_mut(4) {
        p[3] = 255;
    }
    if let Some(b) = bezel {
        let (px, py, pw, ph) = b.placement(game);
        for y in 0..view_h {
            let sy = ((y as f32 + 0.5 - py) / ph * b.h as f32).floor();
            if sy < 0.0 || sy >= b.h as f32 {
                continue;
            }
            for x in 0..view_w {
                let sx = ((x as f32 + 0.5 - px) / pw * b.w as f32).floor();
                if sx < 0.0 || sx >= b.w as f32 {
                    continue;
                }
                let s = ((sy as u32 * b.w + sx as u32) * 4) as usize;
                let o = ((y * view_w + x) * 4) as usize;
                out[o..o + 3].copy_from_slice(&b.rgba[s..s + 3]);
            }
        }
    }
    if pic_w > 0 && pic_h > 0 {
        for y in game.y..(game.y + game.h).min(view_h) {
            let sy = ((y - game.y) as u64 * pic_h as u64 / game.h as u64) as u32;
            for x in game.x..(game.x + game.w).min(view_w) {
                let sx = ((x - game.x) as u64 * pic_w as u64 / game.w as u64) as u32;
                let p = pic[(sy * pic_w + sx) as usize];
                let o = ((y * view_w + x) * 4) as usize;
                out[o..o + 3].copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
            }
        }
    }
    // The inlay goes over the picture (built-in frames only, drawn 1:1).
    if let Some((b, r)) = bezel.and_then(|b| b.inlay.map(|r| (b, r))).filter(|(b, _)| (b.w, b.h) == (view_w, view_h)) {
        for y in r.y..(r.y + r.h).min(view_h) {
            let o = ((y * view_w + r.x) * 4) as usize;
            let n = (r.w.min(view_w - r.x) * 4) as usize;
            for (d, s) in out[o..o + n].chunks_exact_mut(4).zip(b.rgba[o..o + n].chunks_exact(4)) {
                d[..3].copy_from_slice(&s[..3]);
            }
        }
    }
    out
}

const VS: &str = include_str!("shaders/video.vert");
pub(crate) const FS: &str = include_str!("shaders/bezel.frag");

/// Compiles and links a vertex and a fragment shader (GLSL ES 3.00, see `video::glsl_for`),
/// reusing the persistent `glProgramBinary` cache when supported by the driver.
pub(crate) fn compile(gl: &glow::Context, vs: &str, fs: &str) -> Result<glow::Program, String> {
    crate::video_program::ProgramCache::for_context(gl).compile_or_load(gl, vs, fs)
}

/// The four bands around `game` (top-left origin), as screen rectangles x, y, w, h; empty ones left out.
pub fn bands_around(view_w: u32, view_h: u32, game: Rect) -> Vec<(u32, u32, u32, u32)> {
    let (x1, y1) = ((game.x + game.w).min(view_w), (game.y + game.h).min(view_h));
    [(0, 0, view_w, game.y), (0, y1, view_w, view_h - y1), (0, game.y, game.x, y1 - game.y), (x1, game.y, view_w - x1, y1 - game.y)]
        .into_iter()
        .filter(|r| r.2 > 0 && r.3 > 0)
        .collect()
}

/// Draws the bound program's quad on the bands around `game` only (scissored): whatever is drawn
/// behind the picture costs nothing where the picture covers it.
pub(crate) fn draw_around(gl: &glow::Context, view_w: u32, view_h: u32, game: Rect) {
    draw_around_at(gl, view_w, view_h, game, (0, 0));
}

/// `draw_around` for a view that does not start at the framebuffer's bottom-left corner: `origin` is where the view's
/// bottom-left corner is (the scissor box counts in framebuffer pixels, the viewport only moves what is drawn).
pub(crate) fn draw_around_at(gl: &glow::Context, view_w: u32, view_h: u32, game: Rect, origin: (i32, i32)) {
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        for (x, y, w, h) in bands_around(view_w, view_h, game) {
            gl.scissor(origin.0 + x as i32, origin.1 + (view_h - y - h) as i32, w as i32, h as i32);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
        gl.disable(glow::SCISSOR_TEST);
    }
}

/// A frame for a part of the screen: Android's player draws the frame in the room its touch controls leave, around a
/// picture it placed itself (`Layer::draw` is given the room's size and the picture's hole in it).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placed {
    pub style: Style,
    /// The room in the viewport, in pixels from its bottom-left corner: x, y, width, height.
    pub room: (i32, i32, u32, u32),
    /// The picture in the room, origin top-left, exactly the rectangle the picture is drawn on.
    pub hole: Rect,
    /// Output pixels per game pixel.
    pub px: f32,
}

/// What the texture holds.
#[derive(Clone, PartialEq, Debug)]
enum Source {
    Builtin { style: Style, view: (u32, u32), game: Rect, px_milli: u32 },
    Pack { path: PathBuf, hole: Rect, digest: Option<String> },
}

/// A frame being prepared on a thread (`Layer::set_async`): what it is for, where it arrives, when it was asked for.
type Job = (Source, std::sync::mpsc::Receiver<Option<std::sync::Arc<Bezel>>>, std::time::Instant);

/// The frame on the GPU: one program, one texture, rebuilt only when the picture's geometry, the
/// console or the chosen frame changes. A frame is read from the RAM cache (`frame_cache`) when it was
/// drawn before, else drawn and kept there.
pub struct Layer {
    system: String,
    /// Where frame packs and bezel sets are read from, in order (`frame_dirs`).
    frames_dirs: Vec<PathBuf>,
    program: Option<(glow::Program, Option<glow::UniformLocation>, Option<glow::UniformLocation>, Option<glow::UniformLocation>)>,
    /// RGB multiplier applied in `bezel.frag` (`u_tint`), matching `video.frag` for Night Light / Extra Dim.
    tint: [f32; 3],
    tint_set: std::cell::Cell<Option<[u32; 3]>>,
    rect_set: std::cell::Cell<Option<[u32; 4]>>,
    texture: Option<glow::Texture>,
    loaded: Option<Source>,
    /// Size and hole of what is in the texture; None when the source has nothing to draw.
    bezel: Option<(u32, u32, Rect)>,
    /// The pack frame for this console, looked up once per screen size (a set may have a frame for the exact size, so a
    /// TV switched on, or another size of the same shape, asks again); None inside when there is none or its picture
    /// couldn't be read.
    pack: Option<((u32, u32), Option<ResolvedPackFrame>)>,
    /// The frame's power light, what it shows now, and the clock that decides (made on first use).
    led: Option<(crate::frame_led::Led, Option<crate::frame_led::Look>)>,
    clock: Option<crate::frame_led::Clock>,
    /// Drawn after the picture (`Bezel::inlay`).
    inlay: Option<Rect>,
    /// Prepare a new frame on a thread and draw none until it is there (`set_async`).
    asynchronous: bool,
    job: Option<Job>,
    /// The cache's folder (`frame_cache::dir`), looked up once; None inside: no cache.
    cache: Option<Option<PathBuf>>,
    /// Where the view's bottom-left corner is in the framebuffer (`set_origin`).
    origin: (i32, i32),
    /// Why the frame shader did not compile (the GL log), for a caller that has no stderr (Android's player logs it).
    pub shader_error: Option<String>,
    /// The pack frames the picture's place was asked about (`pack_window`), by screen size, holding the
    /// resolved snapshot until `pack_frame` consumes its PNG bytes so disk is read only once.
    windows: std::cell::RefCell<Vec<((u32, u32), Option<(ResolvedPackFrame, PackWindow)>)>>,
    /// A pack picture that turned out unreadable when it was loaded: the built-in frame is drawn instead, and the
    /// picture stays where Screen scaling puts it.
    unreadable: Option<PathBuf>,
}

impl Layer {
    pub fn new() -> Self {
        Layer {
            system: String::new(),
            frames_dirs: Vec::new(),
            program: None,
            tint: [1.0; 3],
            tint_set: std::cell::Cell::new(None),
            rect_set: std::cell::Cell::new(None),
            texture: None,
            loaded: None,
            bezel: None,
            pack: None,
            led: None,
            clock: None,
            inlay: None,
            asynchronous: false,
            job: None,
            cache: None,
            origin: (0, 0),
            shader_error: None,
            windows: std::cell::RefCell::new(Vec::new()),
            unreadable: None,
        }
    }

    /// For a view that is a part of the framebuffer (Android's player draws the frame in the room the touch controls
    /// leave; its viewport is set by the caller): the framebuffer pixel of the view's bottom-left corner, which the
    /// scissor boxes count from. The default (0, 0) is the whole framebuffer, as on Linux.
    pub fn set_origin(&mut self, x: i32, y_from_bottom: i32) {
        self.origin = (x, y_from_bottom);
    }

    /// Sets the Soft look / Night Light RGB multiplier (`[1.0; 3]` neutral) applied in `bezel.frag`.
    pub fn set_tint(&mut self, tint: [f32; 3]) {
        self.tint = tint;
    }

    /// On: a frame that isn't ready is prepared (read from the cache or drawn) on a thread, and `draw` draws no frame
    /// until it is there, a frame or two later, instead of holding the picture up for it. pocket-core turns this on
    /// for a game's first moments, when the frame is still under the veil it fades in from (`Overlay::draw_veil`, which
    /// starts once the frame is there), and off again after: a frame asked for later (the pause menu's preview, a new
    /// picture size) is waited for, as before. Returns the previous setting.
    pub fn set_async(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.asynchronous, on)
    }

    /// The console being played and the folders frame packs are read from, in order (`frame_dirs`).
    pub fn set_source(&mut self, system: &str, frames_dirs: &[PathBuf]) {
        self.system = system.to_string();
        self.frames_dirs = frames_dirs.to_vec();
        self.pack = None;
        self.loaded = None;
        self.windows.borrow_mut().clear();
        self.unreadable = None;
    }

    /// The pack frame Auto draws for this console on a `screen` (`bezel::pack_window`), so the picture can be placed in
    /// its hole (`pack_rect`). Looked up once per screen size. None when there is none, or when its picture couldn't be
    /// read: the built-in frame is drawn then, around a picture placed as without a pack.
    pub fn pack_window(&self, screen: (u32, u32)) -> Option<PackWindow> {
        let mut seen = self.windows.borrow_mut();
        let found = match seen.iter().find(|(s, _)| *s == screen) {
            Some((_, found)) => found.as_ref().map(|(f, w)| (f.path.clone(), *w)),
            None => {
                let resolved = pack_window_resolved_at(&self.frames_dirs, &self.system, screen);
                let out = resolved.as_ref().map(|(f, w)| (f.path.clone(), *w));
                // The screen and a preview or two: a handful of sizes at most.
                if seen.len() >= 4 {
                    seen.remove(0);
                }
                seen.push((screen, resolved));
                out
            }
        };
        found.filter(|(path, _)| self.unreadable.as_ref() != Some(path)).map(|(_, w)| w)
    }

    /// The console being played.
    pub fn system(&self) -> &str {
        &self.system
    }

    /// Draws the frame for a picture at `game` (viewport pixels). `px` is output pixels per game
    /// pixel. `fixed` is a built-in style chosen in the menu; None is Auto: the installed pack's
    /// frame for the console, else its own built-in style. False while the frame is being prepared
    /// on a thread (`set_async`): nothing was drawn, the bands stay black.
    pub fn draw(&mut self, gl: &glow::Context, view_w: u32, view_h: u32, game: Rect, px: f32, fixed: Option<Style>) -> bool {
        if self.program.is_none() {
            match compile(gl, VS, FS) {
                Ok(p) => unsafe {
                    let rect = gl.get_uniform_location(p, "rect");
                    let tex = gl.get_uniform_location(p, "tex");
                    let u_tint = gl.get_uniform_location(p, "u_tint");
                    gl.use_program(Some(p));
                    gl.uniform_1_i32(tex.as_ref(), 0);
                    self.tint_set.set(None);
                    self.rect_set.set(None);
                    self.program = Some((p, rect, tex, u_tint));
                },
                Err(log) => {
                    eprintln!("bezel: shader failed: {log}");
                    self.shader_error = Some(log);
                    return true;
                }
            }
        }
        // Packs only for Auto.
        let screen = (view_w, view_h);
        if fixed.is_none() {
            self.pack_frame(screen);
        }
        let builtin = |style| Source::Builtin { style, view: (view_w, view_h), game, px_milli: (px * 1000.0) as u32 };
        let source_for = |pack: &Option<((u32, u32), Option<ResolvedPackFrame>)>, sys: &str| match (fixed, pack.as_ref().and_then(|(_, p)| p.as_ref())) {
            (Some(style), _) => builtin(style),
            (None, Some(frame)) => Source::Pack {
                path: frame.path.clone(),
                hole: frame.hole,
                digest: frame.digest.clone(),
            },
            (None, None) => builtin(style_for(sys)),
        };
        let mut source = source_for(&self.pack, &self.system);
        if self.loaded.as_ref() != Some(&source) {
            // If raw PNG bytes were freed after a previous upload (e.g. toggling Auto -> Builtin -> Auto),
            // re-resolve once under `pair_read_lock()` before building the decode recipe.
            if matches!(source, Source::Pack { .. })
                && self.pack.as_ref().and_then(|(_, p)| p.as_ref()).is_some_and(|f| f.digest.is_some() && f.png.is_none())
            {
                self.pack = None;
                self.pack_frame(screen);
                source = source_for(&self.pack, &self.system);
            }
            let recipe = match &source {
                Source::Pack { .. } => self.pack.as_ref().and_then(|(_, p)| p.as_ref()).unwrap().to_recipe(),
                Source::Builtin { style, .. } => crate::frame_cache::Recipe::Builtin { style: *style, view: (view_w, view_h), game, px },
            };
            let Some(image) = self.prepare(&source, recipe) else { return false };
            // A pack picture that couldn't be read (a damaged PNG): the console's built-in frame instead, not black bands.
            if image.is_none() && matches!(source, Source::Pack { .. }) {
                self.unreadable = if let Source::Pack { path, .. } = &source { Some(path.clone()) } else { None };
                eprintln!("bezel: the pack's picture can't be read, the built-in frame instead");
                self.pack = Some((screen, None));
                return self.draw(gl, view_w, view_h, game, px, fixed);
            }
            let t0 = std::time::Instant::now();
            self.upload(gl, image.as_deref(), matches!(source, Source::Pack { .. }));
            self.led = image.as_ref().and_then(|b| b.led.clone()).map(|l| (l, None));
            self.inlay = image.as_ref().and_then(|b| b.inlay);
            self.bezel = image.map(|b| (b.w, b.h, b.hole));
            self.loaded = Some(source);
            if let Some((_, Some(frame))) = self.pack.as_mut() {
                frame.png = None;
            }
            eprintln!("bezel: uploaded in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
        }
        self.update_light(gl);
        if self.bind(gl, view_w, view_h, game) {
            // The picture covers its own rectangle, so only the bands around it are drawn.
            draw_around_at(gl, view_w, view_h, game, self.origin);
        }
        true
    }

    /// The installed pack's frame for this console on a `screen` of that many pixels, looked up again only when the
    /// size changes. Reuses the snapshot already read by `pack_window` when available so the PNG is opened once.
    fn pack_frame(&mut self, screen: (u32, u32)) -> Option<&ResolvedPackFrame> {
        if self.pack.as_ref().is_none_or(|(s, _)| *s != screen) {
            let from_window = {
                let mut seen = self.windows.borrow_mut();
                seen.iter_mut().find(|(s, _)| *s == screen).map(|(_, entry)| {
                    entry.as_mut().map(|(frame, _)| {
                        let taken = frame.clone();
                        frame.png = None;
                        taken
                    })
                })
            };
            let resolved = match from_window {
                Some(Some(frame)) if frame.png.is_some() => Some(frame),
                Some(None) => None,
                _ => find_pack_frame_resolved_in(&self.frames_dirs, &self.system, screen),
            };
            self.pack = Some((screen, resolved));
        }
        self.pack.as_ref().and_then(|(_, p)| p.as_ref())
    }

    /// The frame for `source`: from the cache or drawn, here or on a thread (`set_async`). None while a thread is
    /// still on it; Some(None) when there is nothing to draw (no room, an unreadable pack).
    fn prepare(&mut self, source: &Source, recipe: crate::frame_cache::Recipe) -> Option<Option<std::sync::Arc<Bezel>>> {
        use std::sync::{mpsc, Arc};
        if let Some((for_source, rx, asked)) = self.job.take() {
            if for_source == *source {
                let got = if self.asynchronous {
                    match rx.try_recv() {
                        Ok(b) => b,
                        Err(mpsc::TryRecvError::Empty) => {
                            self.job = Some((for_source, rx, asked));
                            return None;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => None,
                    }
                } else {
                    rx.recv().ok().flatten()
                };
                eprintln!("bezel: ready {:.1} ms after it was asked for", asked.elapsed().as_secs_f32() * 1000.0);
                return Some(got);
            }
            // For an earlier picture (sway's resize to the full screen came in): not wanted any more; it still lands in
            // the cache.
        }
        let cache = self.cache.get_or_insert_with(crate::frame_cache::dir).clone();
        if self.asynchronous {
            let (tx, rx) = mpsc::channel();
            let recipe2 = recipe.clone();
            let cache2 = cache.clone();
            let spawned = std::thread::Builder::new().name("frame".into()).spawn(move || {
                // Behind the game's own threads while it starts (the drawing threads inherit this).
                #[cfg(target_os = "linux")]
                unsafe {
                    libc::setpriority(libc::PRIO_PROCESS, libc::syscall(libc::SYS_gettid) as libc::id_t, 10);
                }
                let (b, keep) = crate::frame_cache::fetch(&recipe2, cache2.as_deref());
                let b = b.map(Arc::new);
                let _ = tx.send(b.clone());
                if let (Some(b), Some(key), Some(dir)) = (b, keep, cache2) {
                    crate::frame_cache::store(&dir, &key, &b);
                }
            });
            if spawned.is_ok() {
                self.job = Some((source.clone(), rx, std::time::Instant::now()));
                return None;
            }
        }
        let (b, keep) = crate::frame_cache::fetch(&recipe, cache.as_deref());
        let b = b.map(Arc::new);
        // Writing it down is no reason to wait.
        if let (Some(b), Some(key), Some(dir)) = (b.clone(), keep, cache) {
            let _ = std::thread::Builder::new().name("frame-keep".into()).spawn(move || crate::frame_cache::store(&dir, &key, &b));
        }
        Some(b)
    }

    /// Binds the program and texture with the frame placed on `game`; false when there is no frame.
    fn bind(&self, gl: &glow::Context, view_w: u32, view_h: u32, game: Rect) -> bool {
        let (Some((w, h, hole)), Some(texture), Some((program, rect, _tex, u_tint))) = (self.bezel, self.texture, self.program.as_ref()) else { return false };
        let (x, y, pw, ph) = Bezel::new(w, h, Vec::new(), hole).placement(game);
        let (vw, vh) = (view_w as f32, view_h as f32);
        let ndc = |p: f32, total: f32| p / total * 2.0 - 1.0;
        let r = [ndc(x, vw), -ndc(y + ph, vh), ndc(x + pw, vw), -ndc(y, vh)];
        let r_bits = r.map(f32::to_bits);
        let t_bits = self.tint.map(f32::to_bits);
        unsafe {
            gl.use_program(Some(*program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            if self.rect_set.get() != Some(r_bits) {
                gl.uniform_4_f32(rect.as_ref(), r[0], r[1], r[2], r[3]);
                self.rect_set.set(Some(r_bits));
            }
            if self.tint_set.get() != Some(t_bits) {
                gl.uniform_3_f32(u_tint.as_ref(), self.tint[0], self.tint[1], self.tint[2]);
                self.tint_set.set(Some(t_bits));
            }
        }
        true
    }

    /// Draws the frame's inlay over the picture (after it), if it has one: a few rows per frame.
    pub fn draw_inlay(&self, gl: &glow::Context, view_w: u32, view_h: u32, game: Rect) {
        let Some(r) = self.inlay else { return };
        // Only where the frame was drawn for this very picture (a built-in frame, 1:1).
        if self.bezel.map(|b| b.2) != Some(game) || !self.bind(gl, view_w, view_h, game) {
            return;
        }
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(self.origin.0 + r.x as i32, self.origin.1 + (view_h - r.y - r.h) as i32, r.w as i32, r.h as i32);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    /// The light of the frame now loaded (`frame_led::Model::of` its style).
    fn light_model(&self) -> crate::frame_led::Model {
        match &self.loaded {
            Some(Source::Builtin { style, .. }) => crate::frame_led::Model::of(*style),
            _ => crate::frame_led::Model::default(),
        }
    }

    /// A state was saved: the power light blinks (frames without one ignore it; Power lights off: steady).
    pub fn flash_light(&mut self) {
        let model = self.light_model();
        self.clock.get_or_insert_with(|| crate::frame_led::Clock::new(crate::battery::dir(), model)).flash();
    }

    /// Repaints the power light's square when what it shows changed (battery level, blink, flash):
    /// one small `glTexSubImage2D`, the rest of the frame stays as it is.
    fn update_light(&mut self, gl: &glow::Context) {
        let model = self.light_model();
        let (Some((led, shown)), Some(texture), Some((_, _, hole))) = (self.led.as_mut(), self.texture, self.bezel) else { return };
        // Power lights off (Settings → Look → Cozy extras): the light steadily on in its colour, whatever the battery.
        let look = if crate::frame_led::live() {
            let clock = self.clock.get_or_insert_with(|| crate::frame_led::Clock::new(crate::battery::dir(), model));
            clock.set_model(model);
            clock.look(std::time::Instant::now())
        } else {
            model.steady()
        };
        if *shown == Some(look) {
            return;
        }
        let patch = crate::frame_led::paint(led, look, hole);
        let r = led.rect;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, r.x as i32, r.y as i32, r.w as i32, r.h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(&patch));
        }
        *shown = Some(look);
    }

    fn upload(&mut self, gl: &glow::Context, image: Option<&Bezel>, smooth: bool) {
        let Some(b) = image else { return };
        unsafe {
            if self.texture.is_none() {
                self.texture = gl.create_texture().ok();
            }
            gl.bind_texture(glow::TEXTURE_2D, self.texture);
            // The game frame upload leaves its own row length set.
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, b.w as i32, b.h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&b.rgba));
            // Built-in frames are drawn 1:1; packs are scaled.
            let filter = if smooth { glow::LINEAR } else { glow::NEAREST } as i32;
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        }
    }
}

impl Default for Layer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// A Console frame takes tens of milliseconds to draw (more on a handheld's slower cores). At a game's start the layer
    /// draws on a thread (`set_async`, which pocket-core turns on before the first frame): asking for the frame returns at
    /// once without one, so the game's first frame never waits for it; the frame arrives from the thread a moment later.
    #[test]
    fn a_console_frame_never_holds_up_the_first_frame() {
        use std::time::{Duration, Instant};
        let mut layer = Layer::new();
        layer.cache = Some(None); // no cache: the frame is drawn, the slow case
        layer.set_async(true);
        let d = crate::frames_v2::design(crate::frames_v2::Variant::Console, "gba", Default::default());
        let game = crate::frames_v2::console_rect(d, crate::video::Scaling::Native, 1920, 1080, 240, 160, 1.5);
        let (style, px) = (Style::V2(d), game.h as f32 / 160.0);
        let source = Source::Builtin { style, view: (1920, 1080), game, px_milli: (px * 1000.0) as u32 };
        let recipe = || crate::frame_cache::Recipe::Builtin { style, view: (1920, 1080), game, px };
        let asked = Instant::now();
        assert!(layer.prepare(&source, recipe()).is_none(), "the first ask hands the drawing to a thread");
        assert!(asked.elapsed() < Duration::from_millis(50), "asking took {:?}", asked.elapsed());
        let deadline = Instant::now() + Duration::from_secs(60);
        let frame = loop {
            if let Some(got) = layer.prepare(&source, recipe()) {
                break got;
            }
            assert!(Instant::now() < deadline, "the frame never came from the thread");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(frame.is_some_and(|b| b.hole == game), "the thread's frame is the one asked for");
    }

    const GBA_5X: Rect = Rect { x: 20, y: 140, w: 1200, h: 800 };
    const GB_7X: Rect = Rect { x: 60, y: 36, w: 1120, h: 1008 };
    const SNES_4X: Rect = Rect { x: 22, y: 92, w: 1195, h: 896 };

    fn alpha(b: &Bezel, x: u32, y: u32) -> u8 {
        b.rgba[((y * b.w + x) * 4 + 3) as usize]
    }

    #[test]
    fn built_in_frames_surround_the_picture_and_leave_the_edge_black() {
        for (style, game, px) in [(Style::Handheld, GBA_5X, 5.0), (Style::Handheld, GB_7X, 7.0), (Style::Monitor, SNES_4X, 4.0)] {
            let b = generate(style, 1240, 1080, game, px).expect("room for a frame");
            assert_eq!((b.w, b.h, b.hole), (1240, 1080, game));
            // The pixel right above and right left of the picture belong to the frame.
            assert!(alpha(&b, game.x + game.w / 2, game.y - 1) == 255, "{style:?} above");
            assert!(alpha(&b, game.x - 1, game.y + game.h / 2) == 255, "{style:?} left");
            // The panel edge stays black on every side.
            for (x, y) in [(0, 540), (1239, 540), (620, 0), (620, 1079)] {
                assert_eq!(alpha(&b, x, y), 0, "{style:?} edge {x},{y}");
            }
            // Nothing is drawn where the picture goes.
            assert_eq!(alpha(&b, game.x + 5, game.y + 5), 0);
        }
    }

    const GBA_4X: Rect = Rect { x: 140, y: 220, w: 960, h: 640 };
    const NES_3X: Rect = Rect { x: 140, y: 180, w: 960, h: 720 };
    const SNES_3X: Rect = Rect { x: 172, y: 204, w: 896, h: 672 };

    fn all_styles() -> Vec<Style> {
        use Colourway::*;
        let mut v = vec![Style::Handheld, Style::Monitor, Style::Arcade, Style::Glow(0x5b4aa6), Style::Crt(Cabinet::Plastic), Style::Crt(Cabinet::Wood)];
        v.extend([Grey, Indigo, ClearPurple, AtomicPurple, Black, White, GlacierBlue].map(Style::Shell));
        v.extend(new_styles());
        v
    }

    /// The frames of `frames_more.rs` and `frames_tv.rs`, every finish.
    fn new_styles() -> Vec<Style> {
        let mut v: Vec<Style> = BrickColour::ALL.iter().map(|&c| Style::Brick(c)).collect();
        v.extend(SlimFinish::ALL.iter().map(|&f| Style::PocketSlim(f)));
        v.extend(ClamFinish::ALL.iter().map(|&f| Style::Clamshell(f)));
        v.extend(SwanFinish::ALL.iter().map(|&f| Style::Swan(f)));
        v.extend(WatchFinish::ALL.iter().map(|&f| Style::Watch(f)));
        v.extend([Style::Wide, Style::Twin, Style::Gloss, Style::Goggles, Style::Studio, Style::PortableTv, Style::Woodgrain]);
        v
    }

    fn in_rect(r: Rect, x: u32, y: u32) -> bool {
        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }

    /// Frames at the experimental siblings' sizes (docs/DEVICES.md): none where the picture fills the Mini V1's
    /// 1280x960 (320x240 at 4x), and around a GBA at 6x or a Game Boy at 7x on the Pocket 5's 1920x1080 they keep off
    /// the picture.
    #[test]
    fn frames_at_the_pocket_5s_and_the_mini_v1s_sizes() {
        let full = Rect { x: 0, y: 0, w: 1280, h: 960 };
        for style in new_styles() {
            assert!(generate(style, 1280, 960, full, 4.0).is_none(), "{style:?}: no room around a full screen");
        }
        let gba = Rect { x: 240, y: 60, w: 1440, h: 960 };
        let gb = Rect { x: 400, y: 36, w: 1120, h: 1008 };
        for style in new_styles() {
            for (game, px) in [(gba, 6.0), (gb, 7.0)] {
                let Some(b) = generate(style, 1920, 1080, game, px) else { continue };
                assert_eq!((b.w, b.h, b.hole), (1920, 1080, game), "{style:?}");
                for (x, y) in [(game.x, game.y), (game.x + game.w - 1, game.y + game.h - 1), (game.x + game.w / 2, game.y + game.h / 2)] {
                    assert_eq!(alpha(&b, x, y), 0, "{style:?} {game:?} drew on the picture at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn new_frames_never_draw_on_the_picture_and_keep_the_panel_edge_black() {
        // Native and one step smaller for GB, GBA, SNES; a PSP at Aspect (no room at the sides) and
        // at 2x; a WonderSwan, a Virtual Boy, a tall Atari picture and a small one.
        let cases = [
            (GB_7X, 7.0),
            (Rect { x: 140, y: 108, w: 960, h: 864 }, 6.0),
            (GBA_5X, 5.0),
            (GBA_4X, 4.0),
            (SNES_4X, 4.0),
            (SNES_3X, 3.0),
            (NES_3X, 3.0),
            (Rect { x: 0, y: 188, w: 1240, h: 703 }, 703.0 / 272.0),
            (Rect { x: 140, y: 268, w: 960, h: 544 }, 2.0),
            (Rect { x: 60, y: 180, w: 1120, h: 720 }, 5.0),
            (Rect { x: 44, y: 204, w: 1152, h: 672 }, 3.0),
            (Rect { x: 220, y: 15, w: 800, h: 1050 }, 5.0),
            (Rect { x: 300, y: 320, w: 640, h: 440 }, 2.0),
        ];
        let styles = new_styles();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&style) = styles.get(i) else { break };
                    for (game, px) in cases {
                        let b = generate(style, 1240, 1080, game, px).unwrap_or_else(|| panic!("{style:?} has room at {game:?}"));
                        assert_eq!((b.w, b.h, b.hole), (1240, 1080, game), "{style:?}: the hole is the picture");
                        assert!(b.inlay.is_none(), "{style:?} {game:?}: only stacked DS screens have an inlay");
                        for y in game.y..game.y + game.h {
                            for x in game.x..game.x + game.w {
                                assert_eq!(alpha(&b, x, y), 0, "{style:?} {game:?} drew on the picture at {x},{y}");
                            }
                        }
                        // The panel's edge stays black beside the picture's middle wherever the picture leaves room.
                        let (cx, cy) = (game.x + game.w / 2, game.y + game.h / 2);
                        for (x, y, room) in [(0, cy, game.x), (1239, cy, 1240 - game.x - game.w), (cx, 0, game.y), (cx, 1079, 1080 - game.y - game.h)] {
                            if room > 0 {
                                assert_eq!(alpha(&b, x, y), 0, "{style:?} {game:?} edge {x},{y}");
                            }
                        }
                        for (x, y) in [(0, 0), (1239, 0), (0, 1079), (1239, 1079)] {
                            assert_eq!(alpha(&b, x, y), 0, "{style:?} {game:?} corner {x},{y}");
                        }
                        // Reuse this render for the band and power-light contracts instead of regenerating the same
                        // style/geometry in two further tests.
                        if [GBA_5X, GB_7X, SNES_4X, GBA_4X, NES_3X, SNES_3X].contains(&game) {
                            assert_bands_drawn(style, game, &b);
                        }
                        if [Rect { x: 140, y: 108, w: 960, h: 864 }, GBA_4X, Rect { x: 140, y: 268, w: 960, h: 544 }].contains(&game) {
                            // The Twin falls back to the lens (and its light) where the screens aren't stacked.
                            let lit = matches!(style, Style::Brick(_) | Style::PocketSlim(_) | Style::Clamshell(_) | Style::Wide | Style::Gloss | Style::Swan(_) | Style::Handheld)
                                || (style == Style::Twin && b.inlay.is_none());
                            assert_eq!(b.led.is_some(), lit, "{style:?} {game:?}");
                        }
                        if game == GB_7X && matches!(style, Style::Brick(BrickColour::Grey) | Style::PocketSlim(SlimFinish::Clear)) {
                            assert!(b.led.is_some(), "{style:?}");
                        }
                        if game == GB_7X && style == Style::Brick(BrickColour::Grey) {
                            let led = b.led.as_ref().unwrap();
                            let i = (((led.spot.y as u32) * b.w + led.spot.x as u32) * 4) as usize;
                            // The Game Boy's light is red (`frame_led::Model::RedDims`), drawn in for a full battery.
                            assert!(b.rgba[i] > 200 && b.rgba[i] > b.rgba[i + 1] + 60, "red: {:?}", &b.rgba[i..i + 4]);
                            let j = (((led.spot.y as u32 - led.rect.y) * led.rect.w + (led.spot.x as u32 - led.rect.x)) * 4) as usize;
                            assert!(led.base[j] < 150, "the frame under the light is not red: {:?}", &led.base[j..j + 4]);
                        }
                        if let Some(led) = &b.led {
                            // The light is in the frame, clear of the picture, and its square inside the image.
                            let (lx, ly) = (led.spot.x as u32, led.spot.y as u32);
                            assert!(!in_rect(game, lx, ly) && alpha(&b, lx, ly) == 255, "{style:?} {game:?} light at {lx},{ly}");
                            assert!(led.rect.x + led.rect.w <= 1240 && led.rect.y + led.rect.h <= 1080);
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn twin_puts_its_hinge_exactly_in_the_gap_between_stacked_screens() {
        // 256x384 at Aspect: 720x1080, no gap. The hinge is beside the picture only.
        let px = 1080.0 / 384.0;
        let game = Rect { x: 260, y: 0, w: 720, h: 1080 };
        let b = generate(Style::Twin, 1240, 1080, game, px).unwrap();
        assert!(b.inlay.is_none());
        assert!(alpha(&b, game.x - 2, 540) == 255 && alpha(&b, game.x + game.w + 2, 540) == 255, "the hinge beside the seam");
        assert!((game.y..game.y + game.h).all(|y| (game.x..game.x + game.w).all(|x| alpha(&b, x, y) == 0)));
        // A 64-line gap (256x448): the inlay is the gap's rows, the picture outside them untouched.
        let px = 1080.0 / 448.0;
        let w = (256.0 * px) as u32;
        let game = Rect { x: (1240 - w) / 2, y: 0, w, h: 1080 };
        let b = generate(Style::Twin, 1240, 1080, game, px).unwrap();
        let inlay = b.inlay.expect("an inlay in the gap");
        let (top, bottom) = (192.0 * px, (192.0 + 64.0) * px);
        assert_eq!((inlay.x, inlay.w), (game.x, game.w));
        assert!(inlay.y as f32 >= top && (inlay.y + inlay.h) as f32 <= bottom && inlay.h as f32 >= bottom - top - 2.0, "{inlay:?}");
        for y in game.y..game.y + game.h {
            for x in (game.x..game.x + game.w).step_by(7) {
                let a = alpha(&b, x, y);
                if in_rect(inlay, x, y) {
                    assert_eq!(a, 255, "the inlay is opaque at {x},{y}");
                } else {
                    assert_eq!(a, 0, "drew on a screen at {x},{y}");
                }
            }
        }
        // Side by side or one screen: the plain lens.
        let side = Rect { x: 0, y: 307, w: 1240, h: 465 };
        let b = generate(Style::Twin, 1240, 1080, side, 465.0 / 192.0).unwrap();
        // The lens keeps its live power light (`frame_led`): the DS had one too.
        assert!(b.inlay.is_none());
        assert_eq!(alpha(&b, 620, 306), 255);
        // The CPU preview puts the inlay over the picture too.
        let game = Rect { x: (1240 - w) / 2, y: 0, w, h: 1080 };
        let b = generate(Style::Twin, 1240, 1080, game, px).unwrap();
        let pic = vec![0x00ff_ffffu32; 256 * 448];
        let out = compose(1240, 1080, game, Some(&b), 256, 448, &pic);
        let at = |x: u32, y: u32| out[((y * 1240 + x) * 4) as usize];
        let inlay = b.inlay.unwrap();
        assert_ne!(at(620, inlay.y + inlay.h / 2), 255, "the hinge over the gap");
        assert_eq!(at(620, 100), 255, "the screen");
    }

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

    #[test]
    fn border_sizes_per_style_and_scale() {
        // The documented table: Handheld at GBA 5x and GB 7x.
        assert!(near(bands(Style::Handheld, 1240, 1080, GBA_5X), [16.0, 16.0, 68.0, 68.0]));
        assert!(near(bands(Style::Handheld, 1240, 1080, GB_7X), [51.0, 51.0, 30.6, 30.6]));
        // One step smaller (GBA 4x) gives every side room: the lens reaches its full width.
        assert!(near(bands(Style::Handheld, 1240, 1080, GBA_4X), [54.4; 4]));
        // A shell's body is wider: as far as the panel allows at the sides, 26 % of the height above and below.
        assert!(near(bands(Style::Shell(Colourway::Grey), 1240, 1080, GBA_4X), [124.0, 124.0, 166.4, 166.4]));
        assert!(near(bands(Style::Crt(Cabinet::Wood), 1240, 1080, SNES_3X), [107.52, 107.52, 107.52, 107.52]));
        assert!(near(bands(Style::Arcade, 1240, 1080, NES_3X), [93.6; 4]));
        // Glow stays close to the picture.
        assert!(near(bands(Style::Glow(0xffffff), 1240, 1080, GBA_4X), [38.4; 4]));
    }

    fn assert_bands_drawn(style: Style, game: Rect, b: &Bezel) {
        // Each side has something drawn within its band, close to the picture.
        let [l, r, t, bt] = bands(style, 1240, 1080, game);
        let (cx, cy) = (game.x + game.w / 2, game.y + game.h / 2);
        let lit = |pts: Vec<(u32, u32)>| pts.into_iter().any(|(x, y)| alpha(b, x, y) > 0);
        assert!(lit((1..=l as u32).map(|d| (game.x - d, cy)).collect()), "{style:?} {game:?} left");
        assert!(lit((0..r as u32).map(|d| (game.x + game.w + d, cy)).collect()), "{style:?} {game:?} right");
        assert!(lit((1..=t as u32).map(|d| (cx, game.y - d)).collect()), "{style:?} {game:?} top");
        assert!(lit((0..bt as u32).map(|d| (cx, game.y + game.h + d)).collect()), "{style:?} {game:?} bottom");
    }

    #[test]
    fn classic_styles_surround_the_picture_at_every_scale() {
        for style in all_styles().into_iter().filter(|s| !new_styles().contains(s)) {
            for (game, px) in [(GBA_5X, 5.0), (GB_7X, 7.0), (SNES_4X, 4.0), (GBA_4X, 4.0), (NES_3X, 3.0), (SNES_3X, 3.0)] {
                let b = generate(style, 1240, 1080, game, px).unwrap_or_else(|| panic!("{style:?} has room at {game:?}"));
                assert_eq!((b.w, b.h, b.hole), (1240, 1080, game), "the hole is the picture");
                // Nothing is drawn where the picture goes, and the panel edge stays black.
                assert_eq!(alpha(&b, game.x + 5, game.y + 5), 0);
                assert_eq!(alpha(&b, game.x + game.w / 2, game.y + game.h - 1), 0);
                for (x, y) in [(0, 540), (1239, 540), (620, 0), (620, 1079), (0, 0), (1239, 1079)] {
                    assert_eq!(alpha(&b, x, y), 0, "{style:?} {game:?} edge {x},{y}");
                }
                assert_bands_drawn(style, game, &b);
            }
        }
    }

    #[test]
    fn colourways_differ_and_translucent_ones_show_their_insides() {
        // Middle of the band below the picture at GBA 4x: plastic, away from the lens.
        let at = |c: Colourway| {
            let b = generate(Style::Shell(c), 1240, 1080, GBA_4X, 4.0).unwrap();
            let i = (((GBA_4X.y + GBA_4X.h + 120) * b.w + 620) * 4) as usize;
            [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2]]
        };
        use Colourway::*;
        let all = [Grey, Indigo, ClearPurple, AtomicPurple, Black, White, GlacierBlue].map(at);
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j], "{i} {j}");
            }
        }
        let luma = |p: [u8; 3]| p[0] as u32 + p[1] as u32 + p[2] as u32;
        assert!(luma(all[5]) > luma(all[0]) && luma(all[0]) > luma(all[4]), "white > grey > black");
        assert!(all[1][2] > all[1][0] && all[3][2] > all[3][1], "indigo and purple lean blue/violet");
    }

    #[test]
    fn glow_takes_the_console_colour_and_stays_dark_at_a_distance() {
        let b = generate(Style::Glow(0xc8102e), 1240, 1080, GBA_4X, 4.0).unwrap();
        // The brightest pixel left of the picture is red.
        let row = GBA_4X.y + GBA_4X.h / 2;
        let best = (GBA_4X.x - 40..GBA_4X.x).map(|x| ((row * b.w + x) * 4) as usize).max_by_key(|&i| b.rgba[i]).unwrap();
        assert!(b.rgba[best] > 120 && b.rgba[best] > 2 * b.rgba[best + 1], "{:?}", &b.rgba[best..best + 4]);
        // Far from the picture it is black.
        assert_eq!(alpha(&b, GBA_4X.x - 60, row), 0);
    }

    #[test]
    fn frames_are_drawn_on_the_four_bands_around_the_picture_only() {
        for game in [GBA_5X, GB_7X, GBA_4X, NES_3X, Rect { x: 0, y: 191, w: 1240, h: 698 }] {
            let bands = bands_around(1240, 1080, game);
            let area: u32 = bands.iter().map(|r| r.2 * r.3).sum();
            assert_eq!(area, 1240 * 1080 - game.w * game.h, "{game:?}");
            for (x, y, w, h) in &bands {
                let overlaps = *x < game.x + game.w && game.x < x + w && *y < game.y + game.h && game.y < y + h;
                assert!(!overlaps, "{game:?}: band {x},{y} {w}x{h} covers the picture");
            }
        }
        // A picture that fills the screen leaves nothing to draw.
        assert!(bands_around(1240, 1080, Rect { x: 0, y: 0, w: 1240, h: 1080 }).is_empty());
    }

    #[test]
    fn the_shelf_stripe_colours_are_the_glow_colours() {
        assert_eq!(system_colour("gba"), 0x5b4aa6);
        assert_eq!(system_colour("nes"), 0xc8102e);
        assert_eq!(system_colour("famicom"), system_colour("nes"));
        assert_eq!(system_colour("unknownsys"), system_colour("unknownsys"));
    }

    #[test]
    fn no_frame_when_the_picture_fills_the_screen() {
        assert!(generate(Style::Handheld, 1240, 1080, Rect { x: 0, y: 0, w: 1240, h: 1080 }, 7.0).is_none());
        assert!(generate(Style::Monitor, 1240, 1080, Rect { x: 2, y: 3, w: 1236, h: 1074 }, 4.0).is_none());
    }

    #[test]
    fn placement_maps_the_hole_onto_the_picture() {
        let b = Bezel::new(300, 200, Vec::new(), Rect { x: 30, y: 20, w: 240, h: 160 });
        let (x, y, w, h) = b.placement(GBA_5X);
        assert_eq!((x, y, w, h), (20.0 - 150.0, 140.0 - 100.0, 1500.0, 1000.0));
    }

    #[test]
    fn styles_by_console() {
        for (system, style) in [
            ("gb", Style::Brick(BrickColour::Grey)),
            ("gbc", Style::PocketSlim(SlimFinish::Clear)),
            ("gba", Style::Wide),
            ("nds", Style::Twin),
            ("psp", Style::Gloss),
            ("wonderswan", Style::Swan(SwanFinish::Pastel)),
            ("wonderswancolor", Style::Swan(SwanFinish::Skeleton)),
            ("gameandwatch", Style::Watch(WatchFinish::Gold)),
            ("virtualboy", Style::Goggles),
            ("atari2600", Style::Woodgrain),
            ("atari7800", Style::Woodgrain),
            // Other handhelds keep the lens, home consoles the monitor surround.
            ("gamegear", Style::Handheld),
            ("ngpc", Style::Handheld),
            ("atarilynx", Style::Handheld),
            ("pokemini", Style::Handheld),
            ("snes", Style::Monitor),
            ("nes", Style::Monitor),
            ("megadrive", Style::Monitor),
            ("psx", Style::Monitor),
        ] {
            assert_eq!(style_for(system), style, "{system}");
        }
    }

    /// An RG Rotate (01.12.2026): a GBA at exactly 3x spans the 720x720 screen's whole width (the CubeXX's too), so a
    /// handheld frame has room only above and below it, and its dark glass showed there as a strip of leftover border ("lassen
    /// oben unten bissl was übrig"). The DS's stacked screens at the full height had the same strips beside them. The body
    /// now meets the picture (a TV's tube keeps only its thin edge): just outside it the frame is about as bright as further
    /// out in the band, and the power light stays (on the body).
    #[test]
    fn a_picture_across_the_whole_screen_gets_no_strip_of_glass_beside_it() {
        let luma = |b: &Bezel, x: u32, y: u32| {
            let i = ((y * b.w + x) * 4) as usize;
            assert_eq!(b.rgba[i + 3], 255, "opaque body at {x},{y}");
            0.3 * b.rgba[i] as f32 + 0.59 * b.rgba[i + 1] as f32 + 0.11 * b.rgba[i + 2] as f32
        };
        let gba = Rect { x: 0, y: 120, w: 720, h: 480 };
        let ds = Rect { x: 120, y: 0, w: 480, h: 720 };
        let mut styles: Vec<Style> = BrickColour::ALL.iter().map(|&c| Style::Brick(c)).collect();
        styles.extend(SlimFinish::ALL.iter().map(|&f| Style::PocketSlim(f)));
        styles.extend(ClamFinish::ALL.iter().map(|&f| Style::Clamshell(f)));
        styles.extend(SwanFinish::ALL.iter().map(|&f| Style::Swan(f)));
        styles.push(Style::Wide);
        styles.extend([Colourway::Grey, Colourway::Indigo, Colourway::AtomicPurple, Colourway::White].map(Style::Shell));
        styles.extend([Style::Crt(Cabinet::Plastic), Style::Crt(Cabinet::Wood)]);
        for style in styles {
            let b = generate(style, 720, 720, gba, 3.0).unwrap_or_else(|| panic!("{style:?} has room above and below"));
            // The power light that sat on the glass moves onto the body.
            // (The Shell's light is painted steady, as on its lens; a TV has none.)
            assert!(b.led.is_some() || matches!(style, Style::Shell(_) | Style::Crt(_)), "{style:?}: its power light");
            if let Style::Shell(_) = style {
                let i = ((((gba.y as f32 - bands(style, 720, 720, gba)[2] / 2.0) as u32) * 720 + (gba.w as f32 * 0.045) as u32) * 4) as usize;
                assert!(b.rgba[i] > b.rgba[i + 1] + 60, "{style:?}: its red light on the body");
            }
            let [_, _, top, bottom] = bands(style, 720, 720, gba);
            for (near, far) in [(gba.y - 8, gba.y - (top * 0.6) as u32), (gba.y + gba.h + 7, gba.y + gba.h + (bottom * 0.3) as u32)] {
                let (n, f) = (luma(&b, 360, near), luma(&b, 360, far));
                assert!(n >= f * 0.6, "{style:?}: dark glass right at the picture ({n:.0} at y {near}, body {f:.0} at y {far})");
            }
        }
        // The PSP across the width: the piano black body is darker than its glass was, so the glass strip shows as a step
        // to near black at the picture.
        let psp = Rect { x: 0, y: 155, w: 720, h: 409 };
        let b = generate(Style::Gloss, 720, 720, psp, 720.0 / 480.0).unwrap();
        let [_, _, top, _] = bands(Style::Gloss, 720, 720, psp);
        let (n, f) = (luma(&b, 360, psp.y - 15), luma(&b, 360, psp.y - (top * 0.6) as u32));
        assert!(n >= f * 0.5, "Gloss: dark glass right at the picture ({n:.1}, body {f:.1})");
        // A Game Boy at 5x on the Smart Pro's 1280x720 meets the top and bottom: the light moves into the band beside it.
        let gb = Rect { x: 240, y: 0, w: 800, h: 720 };
        for style in [Style::Brick(BrickColour::Grey), Style::PocketSlim(SlimFinish::Clear), Style::Swan(SwanFinish::Pastel), Style::Clamshell(ClamFinish::Cobalt)] {
            let b = generate(style, 1280, 720, gb, 5.0).unwrap();
            let led = b.led.unwrap_or_else(|| panic!("{style:?}: its power light beside the picture"));
            let (x0, x1) = (gb.x as f32, (gb.x + gb.w) as f32);
            assert!(led.spot.x + led.spot.r < x0 || led.spot.x - led.spot.r > x1, "{style:?}: the light is off the picture");
        }
        let b = generate(Style::Twin, 720, 720, ds, 720.0 / 384.0).expect("room beside the stacked screens");
        let [left, right, _, _] = bands(Style::Twin, 720, 720, ds);
        for (near, far) in [(ds.x - 8, ds.x - (left * 0.6) as u32), (ds.x + ds.w + 7, ds.x + ds.w + (right * 0.6) as u32)] {
            let (n, f) = (luma(&b, near, 180), luma(&b, far, 180));
            assert!(n >= f * 0.6, "Twin: dark glass right beside the screens ({n:.0} at x {near}, body {f:.0} at x {far})");
        }
    }

    /// Every style at the Native and one-smaller geometries of GB, GBA and SNES, with a fingerprint of
    /// everything a frame holds (pixels, hole, light, inlay) and how long it took. Not run by default:
    /// `cargo test --release --lib frame_fingerprints -- --ignored --nocapture` before and after a
    /// change to the frame code proves the pictures stayed the same pixel for pixel (FRAMES.md).
    #[test]
    fn top_lid_frames_render_ds_gba_ds_and_3ds_pillarboxes_without_covering_the_picture() {
        let cases: &[(&str, Style, u32, u32, Rect, u32, bool)] = &[
            ("ds-1080p-aspect-onyx", Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)), 1920, 1080, Rect { x: 240, y: 0, w: 1440, h: 1080 }, 256, true),
            ("ds-1080p-aspect-titanium", Style::TopLid(TopLid::Ds(TopLidFinish::Titanium)), 1920, 1080, Rect { x: 240, y: 0, w: 1440, h: 1080 }, 256, true),
            ("ds-1080p-integer", Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)), 1920, 1080, Rect { x: 320, y: 60, w: 1280, h: 960 }, 256, true),
            ("ds-720p-aspect", Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)), 1280, 720, Rect { x: 160, y: 0, w: 960, h: 720 }, 256, true),
            ("ds-1600p-aspect", Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)), 2560, 1600, Rect { x: 213, y: 0, w: 2134, h: 1600 }, 256, true),
            ("gbads-1080p-graphite", Style::TopLid(TopLid::GbaDs(TopLidFinish::Graphite)), 1920, 1080, Rect { x: 150, y: 0, w: 1620, h: 1080 }, 480, true),
            ("gbads-1080p-indigo", Style::TopLid(TopLid::GbaDs(TopLidFinish::Indigo)), 1920, 1080, Rect { x: 150, y: 0, w: 1620, h: 1080 }, 480, true),
            ("gbads-1080p-cobalt", Style::TopLid(TopLid::GbaDs(TopLidFinish::Cobalt)), 1920, 1080, Rect { x: 150, y: 0, w: 1620, h: 1080 }, 480, true),
            ("gbads-1080p-integer", Style::TopLid(TopLid::GbaDs(TopLidFinish::Platinum)), 1920, 1080, Rect { x: 240, y: 60, w: 1440, h: 960 }, 480, true),
            ("3ds-1080p-aspect", Style::TopLid(TopLid::N3ds(TopLidFinish::Cosmo)), 1920, 1080, Rect { x: 60, y: 0, w: 1800, h: 1080 }, 400, true),
            ("3ds-1080p-integer", Style::TopLid(TopLid::N3ds(TopLidFinish::Titanium)), 1920, 1080, Rect { x: 160, y: 60, w: 1600, h: 960 }, 400, true),
            ("3ds-720p-aspect", Style::TopLid(TopLid::N3ds(TopLidFinish::Cosmo)), 1280, 720, Rect { x: 40, y: 0, w: 1200, h: 720 }, 400, false),
        ];

        for &(label, style, vw, vh, game, native_w, expect_led) in cases {
            let b = generate(style, vw, vh, game, game.w as f32 / native_w as f32)
                .unwrap_or_else(|| panic!("{label}: expected a TopLid bezel"));
            assert_eq!((b.w, b.h, b.hole), (vw, vh, game), "{label}: native size and exact hole");
            assert!(b.inlay.is_none(), "{label}: TopLid must never draw a stacked centre hinge");

            // Zero pixels painted anywhere inside the active game rectangle.
            for y in game.y..game.y + game.h {
                for x in game.x..game.x + game.w {
                    assert_eq!(alpha(&b, x, y), 0, "{label}: painted on game pixel ({x},{y})");
                }
            }

            // Both left and right pillarboxes contain visible non-black opaque Top-Lid pixels.
            let mid_y = game.y + game.h / 2;
            let left_lit = (0..game.x).any(|x| {
                let i = ((mid_y * vw + x) * 4) as usize;
                b.rgba[i + 3] == 255 && (b.rgba[i] > 10 || b.rgba[i + 1] > 10 || b.rgba[i + 2] > 10)
            });
            let right_lit = (game.x + game.w..vw).any(|x| {
                let i = ((mid_y * vw + x) * 4) as usize;
                b.rgba[i + 3] == 255 && (b.rgba[i] > 10 || b.rgba[i + 1] > 10 || b.rgba[i + 2] > 10)
            });
            assert!(left_lit && right_lit, "{label}: both pillarboxes must show Top-Lid pixels");

            // Outer OLED panel edge remains pure black/transparent where the picture leaves room.
            assert_eq!(alpha(&b, 0, mid_y), 0, "{label}: left panel edge stays black");
            assert_eq!(alpha(&b, vw - 1, mid_y), 0, "{label}: right panel edge stays black");

            if expect_led {
                let led = b.led.as_ref().unwrap_or_else(|| panic!("{label}: expected live power LED"));
                let (lx, ly) = (led.spot.x as u32, led.spot.y as u32);
                assert!(!in_rect(game, lx, ly), "{label}: LED landed inside game rect");
                assert_eq!(alpha(&b, lx, ly), 255, "{label}: LED must sit on opaque lid");
                assert!(led.rect.x + led.rect.w <= vw && led.rect.y + led.rect.h <= vh, "{label}: LED rect clipped");
            }
        }

        // top_lid_style maps every Screen frame mode and GBA SP finish cleanly.
        use crate::video::FrameMode;
        assert_eq!(top_lid_style("nds", FrameMode::Auto, ClamFinish::Platinum), Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)));
        assert_eq!(top_lid_style("nds", FrameMode::Twin, ClamFinish::Platinum), Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)));
        assert_eq!(top_lid_style("nds", FrameMode::Console, ClamFinish::Platinum), Style::TopLid(TopLid::Ds(TopLidFinish::Titanium)));
        assert_eq!(top_lid_style("gba", FrameMode::Auto, ClamFinish::Platinum), Style::TopLid(TopLid::GbaDs(TopLidFinish::Graphite)));
        assert_eq!(top_lid_style("gba", FrameMode::Console, ClamFinish::Platinum), Style::TopLid(TopLid::GbaDs(TopLidFinish::Indigo)));
        assert_eq!(top_lid_style("gba", FrameMode::Clamshell, ClamFinish::Cobalt), Style::TopLid(TopLid::GbaDs(TopLidFinish::Cobalt)));
        assert_eq!(top_lid_style("gba", FrameMode::Clamshell, ClamFinish::FlameRed), Style::TopLid(TopLid::GbaDs(TopLidFinish::FlameRed)));
        assert_eq!(top_lid_style("3ds", FrameMode::Auto, ClamFinish::Platinum), Style::TopLid(TopLid::N3ds(TopLidFinish::Cosmo)));
        assert_eq!(top_lid_style("3ds", FrameMode::Console, ClamFinish::Platinum), Style::TopLid(TopLid::N3ds(TopLidFinish::Titanium)));
    }

    #[test]
    #[ignore]
    fn frame_fingerprints() {
        let cases = [(GB_7X, 7.0), (GBA_5X, 5.0), (SNES_4X, 4.0), (GBA_4X, 4.0), (SNES_3X, 3.0), (Rect { x: 260, y: 0, w: 720, h: 1080 }, 1080.0 / 384.0)];
        let mut total = 0.0;
        for style in all_styles() {
            let mut line = format!("{style:?}");
            for (game, px) in cases {
                let t0 = std::time::Instant::now();
                let b = generate(style, 1240, 1080, game, px);
                let ms = t0.elapsed().as_secs_f32() * 1000.0;
                total += ms;
                let fp = b.as_ref().map_or(0, |b| {
                    let mut h = 0xcbf2_9ce4_8422_2325u64;
                    let meta = format!("{} {} {:?} {:?} {:?}", b.w, b.h, b.hole, b.led, b.inlay);
                    for byte in b.rgba.iter().chain(meta.as_bytes()) {
                        h = (h ^ *byte as u64).wrapping_mul(0x100_0000_01b3);
                    }
                    h
                });
                line.push_str(&format!(" {fp:016x}/{ms:.1}"));
            }
            println!("{line}");
        }
        println!("total {total:.0} ms");
    }

    #[test]
    fn finishes_parse_their_values_and_default_to_the_first() {
        for f in BrickColour::ALL {
            assert_eq!(BrickColour::parse(f.value()), *f);
        }
        assert_eq!((BrickColour::parse(""), SlimFinish::parse("x"), ClamFinish::parse("flame"), SwanFinish::parse("skeleton"), WatchFinish::parse("silver")), (BrickColour::Grey, SlimFinish::Silver, ClamFinish::FlameRed, SwanFinish::Skeleton, WatchFinish::Silver));
    }

    /// A blank RGBA PNG of `w` x `h` at `path`.
    fn blank_png(path: &Path, w: u32, h: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![0u8; (w * h * 4) as usize]).unwrap();
    }

    /// A Batocera-style set copied into the frames folder: Auto finds the frame for the console and the screen's shape
    /// (`gba-4_3` on a 640x480 screen, `-1_1` on 720x720), else the plain one, under our name or Batocera's (`lynx`), and
    /// its hole comes from the `.info` in the PNG's own pixels. A broken or impossible `.info` gives no frame.
    #[test]
    fn batocera_style_sets_are_found_by_console_and_screen_shape() {
        let dir = TestDir::new("frames-info");
        let set = dir.join("knulli/systems");
        blank_png(&set.join("gba-4_3.png"), 1024, 768);
        std::fs::write(set.join("gba-4_3.info"), r#"{"width":1024,"height":768,"top":0,"left":0,"bottom":84,"right":0,"opacity":1,"messagex":0.22,"messagey":0.12}"#).unwrap();
        blank_png(&set.join("gba-1_1.png"), 720, 720);
        std::fs::write(set.join("gba-1_1.info"), r#"{"width":1440,"height":1440,"top":240,"left":0,"bottom":240,"right":0}"#).unwrap();
        blank_png(&set.join("lynx.png"), 640, 480);
        std::fs::write(set.join("lynx.info"), r#"{"width":640,"height":480,"top":36,"left":0,"bottom":36,"right":0}"#).unwrap();
        let found = |sys: &str, screen| find_pack_frame(&dir, sys, screen);
        assert_eq!(found("gba", (640, 480)), Some((set.join("gba-4_3.png"), Rect { x: 0, y: 0, w: 1024, h: 684 })));
        assert_eq!(found("gbah", (1024, 768)).map(|f| f.0), Some(set.join("gba-4_3.png")), "our variant ids read Batocera's");
        // Made for 1440x1440, saved at 720x720: the hole in the PNG's pixels.
        assert_eq!(found("gba", (720, 720)), Some((set.join("gba-1_1.png"), Rect { x: 0, y: 120, w: 720, h: 480 })));
        assert_eq!(found("gba", (1920, 1080)), None, "no 16:9 frame and no plain one");
        assert_eq!(found("atarilynx", (1240, 1080)), Some((set.join("lynx.png"), Rect { x: 0, y: 36, w: 640, h: 408 })));
        assert_eq!(found("snes", (640, 480)), None);
        // Broken: not JSON, an edge larger than the picture, a missing PNG.
        std::fs::write(set.join("lynx.info"), "width=640").unwrap();
        assert_eq!(found("atarilynx", (640, 480)), None);
        std::fs::write(set.join("lynx.info"), r#"{"width":640,"height":480,"top":300,"bottom":300}"#).unwrap();
        assert_eq!(found("atarilynx", (640, 480)), None);
        std::fs::remove_file(set.join("gba-4_3.png")).unwrap();
        assert_eq!(found("gba", (640, 480)), None);
        // The shape's own file in the folder itself beats a plain one in systems/.
        blank_png(&set.join("snes.png"), 640, 480);
        std::fs::write(set.join("snes.info"), r#"{"width":640,"height":480}"#).unwrap();
        blank_png(&dir.join("knulli/snes-4_3.png"), 640, 480);
        std::fs::write(dir.join("knulli/snes-4_3.info"), r#"{"width":640,"height":480,"left":32,"right":32}"#).unwrap();
        assert_eq!(found("snes", (640, 480)).map(|f| f.0), Some(dir.join("knulli/snes-4_3.png")));
        assert_eq!(found("snes", (720, 720)), Some((set.join("snes.png"), Rect { x: 0, y: 0, w: 640, h: 480 })), "no 1:1 file: the plain one");
        // Edges scaled to a smaller PNG: rounded each, the hole never past the picture (1280 wide made, 640 saved).
        blank_png(&set.join("gb.png"), 640, 480);
        std::fs::write(set.join("gb.info"), r#"{"width":1280,"height":960,"left":1,"right":0,"top":3,"bottom":0}"#).unwrap();
        assert_eq!(found("gb", (640, 480)), Some((set.join("gb.png"), Rect { x: 1, y: 2, w: 639, h: 478 })));
        // A file far too big to be an .info is not read.
        std::fs::write(set.join("gb.info"), vec![b' '; 20 << 10]).unwrap();
        assert_eq!(found("gb", (640, 480)), None);
        // A folder where the .info should be is no .info.
        std::fs::remove_file(set.join("gb.info")).unwrap();
        std::fs::create_dir(set.join("gb.info")).unwrap();
        assert_eq!(found("gb", (640, 480)), None);
        assert_eq!((info_shape((640, 480)), info_shape((1024, 768)), info_shape((720, 480)), info_shape((720, 720)), info_shape((1920, 1080)), info_shape((1240, 1080))), ("4_3", "4_3", "3_2", "1_1", "16_9", "1_1"));
        // A pack of ours (pack.json) earlier by name still comes first.
        std::fs::create_dir_all(dir.join("a-ours")).unwrap();
        std::fs::write(dir.join("a-ours/pack.json"), r#"{"name":"Ours","frames":[{"systems":["gba"],"image":"gba.png","hole":[1,2,3,4]}]}"#).unwrap();
        assert_eq!(found("gba", (720, 720)).map(|f| f.1), Some(Rect { x: 1, y: 2, w: 3, h: 4 }));
    }

    /// A bezel set copied on a computer into `roms/frames/`, right beside `roms/bios/` (the data folder is hidden there),
    /// gives the console its bezel; a set in the data folder's `frames` for the same console wins, and one there for
    /// another console doesn't hide the games folder's. The data folder's `frames` is made on start, and a card that
    /// can't take it is no error.
    #[test]
    fn bezel_sets_beside_bios_are_found_and_the_data_folder_wins() {
        let root = TestDir::new("frames-dirs");
        let (data, bios) = (root.join("config/pocket-ui"), root.join("roms/bios"));
        std::fs::create_dir_all(&bios).unwrap();
        make_frames_dir(&data);
        assert!(data.join("frames").is_dir(), "the data folder's frames folder is made");
        let dirs = frame_dirs(&data, &bios);
        let found = |sys: &str| find_pack_frame_in(&dirs, sys, (640, 480)).map(|f| f.0);
        assert_eq!(found("gba"), None, "nothing copied yet: the built-in frame");
        let card = root.join("roms/frames/my-bezels/systems");
        blank_png(&card.join("gba-4_3.png"), 640, 480);
        std::fs::write(card.join("gba-4_3.info"), r#"{"width":640,"height":480,"top":40,"bottom":40}"#).unwrap();
        blank_png(&card.join("snes.png"), 640, 480);
        std::fs::write(card.join("snes.info"), r#"{"width":640,"height":480,"left":64,"right":64}"#).unwrap();
        assert_eq!(found("gba"), Some(card.join("gba-4_3.png")), "a set beside bios is read");
        let ours = data.join("frames/night/systems");
        blank_png(&ours.join("gba.png"), 640, 480);
        std::fs::write(ours.join("gba.info"), r#"{"width":640,"height":480,"top":10,"bottom":10}"#).unwrap();
        assert_eq!(found("gba"), Some(ours.join("gba.png")), "the data folder's set wins for its console");
        assert_eq!(found("snes"), Some(card.join("snes.png")), "and doesn't hide the games folder's other consoles");
        // A file where the folder would go (a card that can't take it): no folder, no panic, the games folder still read.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        make_frames_dir(&blocked);
        assert_eq!(find_pack_frame_in(&frame_dirs(&blocked, &bios), "snes", (640, 480)).map(|f| f.0), Some(card.join("snes.png")));
    }

    /// Sets made for one handheld name their files by its exact screen size (`gba-640x480`, `gba-720x720`): that file
    /// beats the shape's and the plain one on that screen, and a screen of another size falls back to the shape's.
    /// The `.info` such sets ship carries extra fields (`opacity`, `messagex`) and zero edges.
    #[test]
    fn bezel_sets_with_exact_screen_sizes_in_the_name_are_found() {
        let dir = TestDir::new("frames-res");
        let set = dir.join("noninteger-grids/systems");
        blank_png(&set.join("gba-640x480.png"), 640, 480);
        std::fs::write(set.join("gba-640x480.info"), r#"{"width":640,"height":480,"top":0,"left":0,"bottom":53,"right":0,"opacity":1,"messagex":0.220000,"messagey":0.120000}"#).unwrap();
        blank_png(&set.join("gba-720x720.png"), 720, 720);
        std::fs::write(set.join("gba-720x720.info"), r#"{"width":720,"height":720,"top":120,"left":0,"bottom":120,"right":0,"opacity":1,"messagex":0.22,"messagey":0.12}"#).unwrap();
        blank_png(&set.join("gba-4_3.png"), 1024, 768);
        std::fs::write(set.join("gba-4_3.info"), r#"{"width":1024,"height":768,"top":0,"left":0,"bottom":0,"right":0}"#).unwrap();
        blank_png(&set.join("gba.png"), 640, 480);
        std::fs::write(set.join("gba.info"), r#"{"width":640,"height":480}"#).unwrap();
        blank_png(&set.join("gbc-640x480.png"), 640, 480);
        std::fs::write(set.join("gbc-640x480.info"), r#"{"width":640,"height":480,"top":0,"left":53,"bottom":0,"right":54,"opacity":1,"messagex":0.22,"messagey":0.12}"#).unwrap();
        let found = |sys: &str, screen| find_pack_frame(&dir, sys, screen);
        assert_eq!(found("gba", (640, 480)), Some((set.join("gba-640x480.png"), Rect { x: 0, y: 0, w: 640, h: 427 })), "the exact size beats gba-4_3 and gba");
        assert_eq!(found("gbah", (640, 480)).map(|f| f.0), Some(set.join("gba-640x480.png")), "our variant ids read the set's name");
        assert_eq!(found("gba", (720, 720)), Some((set.join("gba-720x720.png"), Rect { x: 0, y: 120, w: 720, h: 480 })));
        assert_eq!(found("gba", (1024, 768)).map(|f| f.0), Some(set.join("gba-4_3.png")), "another 4:3 size: the shape's file");
        assert_eq!(found("gbc", (640, 480)), Some((set.join("gbc-640x480.png"), Rect { x: 53, y: 0, w: 533, h: 480 })));
        assert_eq!(found("gbc", (720, 720)), None, "only a 640x480 file: nothing for another screen");
        std::fs::remove_file(set.join("gba-4_3.png")).unwrap();
        assert_eq!(found("gba", (1024, 768)).map(|f| f.0), Some(set.join("gba.png")), "no shape file: the plain one");
        // The exact size in the folder itself still beats the shape's in systems/.
        blank_png(&set.join("snes-4_3.png"), 640, 480);
        std::fs::write(set.join("snes-4_3.info"), r#"{"width":640,"height":480}"#).unwrap();
        blank_png(&dir.join("noninteger-grids/snes-640x480.png"), 640, 480);
        std::fs::write(dir.join("noninteger-grids/snes-640x480.info"), r#"{"width":640,"height":480,"left":32,"right":32}"#).unwrap();
        assert_eq!(found("snes", (640, 480)).map(|f| f.0), Some(dir.join("noninteger-grids/snes-640x480.png")));
    }

    /// A game on a 640x480 screen, then on 1024x768 (the same 4:3 shape, another size: an external screen): the frame
    /// made for the new size is used, not the one kept from the first.
    #[test]
    fn a_new_screen_size_of_the_same_shape_looks_for_its_own_frame() {
        let dir = TestDir::new("frames-layer");
        let set = dir.join("grids/systems");
        for (w, h) in [(640, 480), (1024, 768)] {
            blank_png(&set.join(format!("gba-{w}x{h}.png")), w, h);
            std::fs::write(set.join(format!("gba-{w}x{h}.info")), format!(r#"{{"width":{w},"height":{h},"bottom":53}}"#)).unwrap();
        }
        let mut layer = Layer::new();
        layer.set_source("gba", &[dir.to_path_buf()]);
        let mut frame = |screen| layer.pack_frame(screen).map(|f| f.path.clone());
        assert_eq!(frame((640, 480)), Some(set.join("gba-640x480.png")));
        assert_eq!(frame((1024, 768)), Some(set.join("gba-1024x768.png")));
        assert_eq!(frame((640, 480)), Some(set.join("gba-640x480.png")));
    }

    #[test]
    fn packs_round_trip_and_are_found_by_console() {
        let dir = TestDir::new("frames");
        let b = generate(Style::Handheld, 1240, 1080, GB_7X, 7.0).unwrap();
        write_pack(&dir.join("b-test"), "Test", "gbc", &b).unwrap();
        // An earlier pack (by name) without a gbc frame does not hide it.
        std::fs::create_dir_all(dir.join("a-other")).unwrap();
        std::fs::write(dir.join("a-other/pack.json"), r#"{"name":"Other","frames":[{"systems":["nes"],"image":"nes.png","hole":[1,2,3,4]}]}"#).unwrap();
        let (path, hole) = find_pack_frame(&dir, "gbc", (1240, 1080)).expect("found");
        assert_eq!((path, hole), (dir.join("b-test/gbc.png"), GB_7X));
        assert_eq!(find_pack_frame(&dir, "nes", (1240, 1080)).map(|f| f.1), Some(Rect { x: 1, y: 2, w: 3, h: 4 }));
        assert!(find_pack_frame(&dir, "snes", (1240, 1080)).is_none());
        // Premultiplied → straight → premultiplied comes back within rounding.
        let (w, h, rgba) = load_png_rgba(&dir.join("b-test/gbc.png")).unwrap();
        assert_eq!((w, h), (1240, 1080));
        let max_err = rgba.iter().zip(&b.rgba).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
        assert!(max_err <= 1, "{max_err}");
        // Image names can't leave the pack's folder.
        std::fs::write(dir.join("a-other/pack.json"), r#"{"name":"Bad","frames":[{"systems":["snes"],"image":"../x.png","hole":[0,0,1,1]}]}"#).unwrap();
        assert!(find_pack_frame(&dir, "snes", (1240, 1080)).is_none());
    }

    /// A bezel set with `<system>.png` (`w`x`h`, the frame red and opaque, the hole clear) and its `.info`, in the set's
    /// `systems/` folder.
    fn info_set(dir: &Path, system: &str, (w, h): (u32, u32), info: &str) {
        blank_png(&dir.join(format!("grids/systems/{system}.png")), w, h);
        std::fs::write(dir.join(format!("grids/systems/{system}.info")), info).unwrap();
    }

    const SCREENS: [(u32, u32); 6] = [(640, 480), (1280, 960), (1024, 768), (720, 720), (1240, 1080), (1920, 1080)];

    /// Where Auto puts a GBA picture with these Picture settings (`scaling`, Screen frame) on a `screen`, and where the
    /// frame goes around it (`Bezel::placement` of the set's 640x480 picture with `hole`).
    fn gba_on(dirs: &[PathBuf], pairs: &[(&str, &str)], screen: (u32, u32), hole: Rect) -> (Rect, (f32, f32, f32, f32)) {
        let mut v = crate::video::VideoSettings::default();
        for (k, val) in pairs {
            assert!(v.set(k, val));
        }
        let r = v.placing_on("gba", dirs, screen).rect(screen.0, screen.1, 240, 160, 1.5);
        (r, Bezel::new(640, 480, Vec::new(), hole).placement(r))
    }

    /// A set whose screen sits off the middle (made for 640x480 handhelds: the name "GAME BOY ADVANCE" in a 53-row band
    /// below the game, `"bottom":53`): Auto puts the picture in the frame's window instead of the middle of the screen,
    /// so the whole band stays on the screen and no black strip opens above the game. On every screen and with every
    /// Screen scaling that shows a frame; the picture keeps its shape, and Integer its whole step.
    #[test]
    fn a_frame_with_its_screen_off_the_middle_stays_whole_on_the_screen() {
        let dir = TestDir::new("frames-offcentre");
        info_set(&dir, "gba", (640, 480), r#"{"width":640,"height":480,"top":0,"left":0,"bottom":53,"right":0}"#);
        let dirs = [dir.to_path_buf()];
        let hole = Rect { x: 0, y: 0, w: 640, h: 427 };
        let aspect = [("frame", "auto"), ("scaling", "aspect")];
        assert_eq!(gba_on(&dirs, &aspect, (640, 480), hole), (hole, (0.0, 0.0, 640.0, 480.0)), "the game on top, the band below it, all on the screen");
        assert_eq!(gba_on(&dirs, &aspect, (1280, 960), hole), (Rect { x: 0, y: 0, w: 1280, h: 854 }, (0.0, 0.0, 1280.0, 960.0)));
        // Integer: GBA 2x, as without the set, and the frame (picture and band) centred on the screen.
        let (r, (_, fy, _, fh)) = gba_on(&dirs, &[("frame", "auto"), ("scaling", "native")], (640, 480), hole);
        assert_eq!(r, Rect { x: 80, y: 60, w: 480, h: 320 });
        assert!((fy - (480.0 - (fy + fh))).abs() <= 1.0, "as much black above the frame as below: {fy} {fh}");
        for screen in SCREENS {
            let (vw, vh) = (screen.0 as f32, screen.1 as f32);
            for scaling in ["native", "integer-smaller", "aspect"] {
                let (r, (fx, fy, fw, fh)) = gba_on(&dirs, &[("frame", "auto"), ("scaling", scaling)], screen, hole);
                let at = format!("{scaling} on {}x{}: picture {r:?}, frame {fx},{fy} {fw}x{fh}", screen.0, screen.1);
                assert!(fx >= -0.5 && fy >= -0.5 && fx + fw <= vw + 0.5 && fy + fh <= vh + 0.5, "the whole frame on the screen, {at}");
                assert!(r.x + r.w <= screen.0 && r.y + r.h <= screen.1, "{at}");
                assert!((r.w as f32 / r.h as f32 - 1.5).abs() < 0.01, "the game's shape, {at}");
                if scaling != "aspect" {
                    assert_eq!(r.h % 160, 0, "a whole step, {at}");
                }
            }
        }
    }

    /// The picture stays exactly where Screen scaling puts it, never smaller: with a set whose screen is centred (within
    /// a pixel, as the Game Boy Color's 53 and 54 columns at the sides; or a frame round all four sides), with no set,
    /// with Screen frame off or a built-in frame, with Fullscreen, and when the set's picture can't be read.
    #[test]
    fn a_centred_frame_or_none_leaves_the_picture_where_screen_scaling_puts_it() {
        let dir = TestDir::new("frames-centred");
        info_set(&dir, "gbc", (640, 480), r#"{"width":640,"height":480,"top":0,"left":53,"bottom":0,"right":54}"#);
        info_set(&dir, "snes", (640, 480), r#"{"width":640,"height":480,"top":40,"left":40,"bottom":40,"right":40}"#);
        info_set(&dir, "gba", (640, 480), r#"{"width":640,"height":480,"bottom":53}"#);
        // Not a PNG at all, beside a good .info: no frame from it.
        info_set(&dir, "nes", (640, 480), r#"{"width":640,"height":480,"bottom":53}"#);
        std::fs::write(dir.join("grids/systems/nes.png"), b"not a picture").unwrap();
        let dirs = [dir.to_path_buf()];
        let empty = TestDir::new("frames-none");
        let games = [("gbc", 160, 144, 160.0 / 144.0), ("snes", 256, 224, 4.0 / 3.0), ("nes", 256, 240, 4.0 / 3.0), ("gb", 160, 144, 160.0 / 144.0), ("gba", 240, 160, 1.5)];
        for screen in SCREENS {
            for scaling in ["native", "integer-smaller", "aspect", "fullscreen"] {
                for frame in ["auto", "none", "shell", "console"] {
                    for (system, w, h, aspect) in games {
                        let mut v = crate::video::VideoSettings::default();
                        assert!(v.set("scaling", scaling) && v.set("frame", frame));
                        let plain = v.picture_rect(system, screen.0, screen.1, w, h, aspect);
                        let at = format!("{system} {scaling} frame {frame} on {}x{}", screen.0, screen.1);
                        assert_eq!(v.placing_on(system, &[empty.to_path_buf()], screen).rect(screen.0, screen.1, w, h, aspect), plain, "no set: {at}");
                        // Only an Auto frame off the middle moves the picture (the test above).
                        if system == "gba" && frame == "auto" && scaling != "fullscreen" {
                            continue;
                        }
                        assert_eq!(v.placing_on(system, &dirs, screen).rect(screen.0, screen.1, w, h, aspect), plain, "{at}");
                    }
                }
            }
        }
        // The Game Boy Color's set on its own screen: the frame fills it, nothing cut off.
        let mut v = crate::video::VideoSettings::default();
        assert!(v.set("scaling", "aspect") && v.set("frame", "auto"));
        let r = v.placing_on("gbc", &dirs, (640, 480)).rect(640, 480, 160, 144, 160.0 / 144.0);
        assert_eq!(r, Rect { x: 53, y: 0, w: 533, h: 480 });
        let (fx, fy, fw, fh) = Bezel::new(640, 480, Vec::new(), Rect { x: 53, y: 0, w: 533, h: 480 }).placement(r);
        assert!(fx.abs() <= 0.5 && fy == 0.0 && (fx + fw - 640.0).abs() <= 1.5 && fh == 480.0, "{fx},{fy} {fw}x{fh}");
    }

    #[test]
    fn layer_pack_window_and_pack_frame_share_single_read_snapshot() {
        let dir = TestDir::new("frames-layer-snapshot");
        let pack = dir.join("custom");
        std::fs::create_dir_all(&pack).unwrap();

        let make_png = |hole: Rect, rgb: [u8; 3]| -> Vec<u8> {
            let mut rgba = vec![0u8; 640 * 480 * 4];
            for y in 0..480u32 {
                for x in 0..640u32 {
                    let inside = x >= hole.x && x < hole.x + hole.w && y >= hole.y && y < hole.y + hole.h;
                    let i = ((y * 640 + x) * 4) as usize;
                    if !inside {
                        rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                    }
                }
            }
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, 640, 480);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&rgba).unwrap();
            out
        };

        let hole_v1 = Rect { x: 60, y: 40, w: 400, h: 300 };
        let hole_v2 = Rect { x: 180, y: 140, w: 400, h: 300 };
        let png_v1 = make_png(hole_v1, [210, 30, 30]);
        let png_v2 = make_png(hole_v2, [30, 70, 210]);
        std::fs::write(pack.join("gba.png"), &png_v1).unwrap();
        std::fs::write(pack.join("gba.info"), info_json_for_bezel(640, 480, hole_v1, &png_v1)).unwrap();

        let mut layer = Layer::new();
        layer.set_source("gba", &[dir.to_path_buf()]);
        let win = layer.pack_window((640, 480)).expect("window from v1");
        assert_eq!(win.hole, hole_v1);

        // Replace on disk with same-sized v2 between pack_window() and pack_frame() / decode!
        std::fs::write(pack.join("gba.png"), &png_v2).unwrap();
        std::fs::write(pack.join("gba.info"), info_json_for_bezel(640, 480, hole_v2, &png_v2)).unwrap();

        let recipe = layer.pack_frame((640, 480)).expect("reuses v1 snapshot").to_recipe();
        let decoded = recipe.make().expect("decodes v1 bytes without reopening disk");
        assert_eq!(decoded.hole, hole_v1);
        let i = ((400 * 640 + 540) * 4) as usize;
        assert_eq!(&decoded.rgba[i..i + 4], &[210, 30, 30, 255], "decoded pixels must match v1 snapshot");
    }
}
