//! The Console and Picture first screen frames: our own look-alike of the console a game ran on, with the console's
//! name printed in pocket-ui's letters. No logos, lettering styles or exact outlines of the real hardware.
//!
//! - **Console**: a close-up of the console that fills the whole screen (shell, lens, D-pad, buttons, speaker, power
//!   light) on a warm desk, or a TV on a shelf for home consoles. The frame decides where the picture goes: it keeps a
//!   window (the lens and room for the name) and the picture is placed in it by [`console_rect`].
//! - **Picture first**: the picture is placed as Screen scaling says, as big as it gets; the frame only fills the
//!   strips it leaves, in the console's colours, with the name, a power light and small labels where there is room,
//!   and for home consoles the edge of the console itself (ports, switches, a slot).
//!
//! Like every built-in frame it is drawn on the CPU once per geometry and setting (`bezel::Layer`, `frame_cache`), never
//! where the picture goes. [`plan`] gives everything placed besides the shapes (the name and labels, the light) as plain
//! numbers, so tests can check that no label is cut off by the screen edge or touches the picture.

use std::sync::OnceLock;

use crate::bezel::{noise, sd_round_rect, smoothstep, Bezel};
use crate::frame_led::{Model, Spot};
use crate::frames::{grow, hole, mix, normal, scale, Box4, Canvas, Rgb};
use crate::frames_more::{sd_rr4, stacked_gap};
use crate::video::{Rect, Scaling};

/// The share of the Aspect picture's height an integer scale has to reach to be used in a Console frame's window: Screen
/// scaling's own threshold for its start value (a whole-number scale only where it gives a big picture).
pub use crate::smart_scale::ENOUGH;

/// The two frames.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Variant {
    Console,
    PictureFirst,
}

/// The models of the Game Boy design (Options → Picture → Game Boy model).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum GbModel {
    /// The model of the console: the original for Game Boy games, the Color for Game Boy Color games.
    #[default]
    Auto,
    Dmg,
    Pocket,
    Color,
}

impl GbModel {
    pub fn parse(s: &str) -> Self {
        match s {
            "dmg" => Self::Dmg,
            "pocket" => Self::Pocket,
            "color" => Self::Color,
            _ => Self::Auto,
        }
    }
}

/// What is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Gba,
    /// The Game Boy family; never `GbModel::Auto` here (`design` resolves it).
    GameBoy(GbModel),
    Psp,
    /// Two screens stacked in a lid and a base; other DS layouts get the generic handheld.
    Ds,
    /// Any other handheld: a landscape body with a D-pad and two buttons.
    Handheld,
    /// A home console: a CRT TV on a shelf (Console), the console's own edges (Picture first).
    Tv,
}

/// One frame: which, what, the name printed on it and the colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Design {
    pub variant: Variant,
    pub kind: Kind,
    /// The console's name as printed, and a short one for narrow places.
    pub name: &'static str,
    pub short: &'static str,
    /// Body colour and a second colour (buttons, switches, a stripe), 0xRRGGBB.
    pub body: u32,
    pub accent: u32,
    /// A home console that plays discs: Picture first draws a lid's seam on top instead of a cartridge slot.
    pub disc: bool,
}

impl Design {
    /// The power light of the console drawn.
    pub fn model(&self) -> Model {
        match self.kind {
            Kind::GameBoy(_) => Model::RedDims,
            Kind::Psp => Model::GreenBlinksOrange,
            Kind::Handheld => Model::RedFlashes,
            Kind::Gba | Kind::Ds | Kind::Tv => Model::GreenToRed,
        }
    }
}

const HANDHELDS: &[(&str, &str, &str, u32)] = &[
    ("gamegear", "GAME GEAR", "GAME GEAR", 0x303236),
    ("gg", "GAME GEAR", "GAME GEAR", 0x303236),
    ("ngp", "NEO GEO POCKET", "NGP", 0x34363c),
    ("ngpc", "NEO GEO POCKET COLOR", "NGPC", 0x34363c),
    ("atarilynx", "LYNX", "LYNX", 0x2c2c30),
    ("lynx", "LYNX", "LYNX", 0x2c2c30),
    ("wonderswan", "WONDERSWAN", "WS", 0x3a3d44),
    ("wonderswancolor", "WONDERSWAN COLOR", "WSC", 0x3a3d44),
    ("pokemini", "POKÉMON MINI", "MINI", 0x3c4a6e),
    ("gameandwatch", "GAME & WATCH", "G&W", 0x2e2e33),
    ("virtualboy", "VIRTUAL BOY", "VB", 0x2a2a2e),
    ("3ds", "NINTENDO 3DS", "3DS", 0x2e3036),
    ("n3ds", "NINTENDO 3DS", "3DS", 0x2e3036),
    ("psvita", "PS VITA", "VITA", 0x1c1c20),
    ("vita", "PS VITA", "VITA", 0x1c1c20),
];

/// Home consoles: printed name, short name, body and second colour.
const HOME: &[(&str, &str, &str, u32, u32)] = &[
    ("snes", "SUPER NINTENDO", "SNES", 0xc4c3c9, 0x6c5fa8),
    ("sfc", "SUPER FAMICOM", "SFC", 0xc4c3c9, 0x8a3b4a),
    ("satellaview", "SUPER FAMICOM", "SFC", 0xc4c3c9, 0x8a3b4a),
    ("nes", "NINTENDO ENTERTAINMENT SYSTEM", "NES", 0xbdbab3, 0x2e2e30),
    ("famicom", "FAMILY COMPUTER", "FAMICOM", 0xe6e1d6, 0x9b2c2c),
    ("fds", "FAMICOM DISK SYSTEM", "FDS", 0xe6e1d6, 0x9b2c2c),
    ("n64", "NINTENDO 64", "N64", 0x3a3b40, 0x6a6a72),
    ("gamecube", "GAMECUBE", "GC", 0x4b3e8e, 0x2d2563),
    ("gc", "GAMECUBE", "GC", 0x4b3e8e, 0x2d2563),
    ("wii", "WII", "WII", 0xe9e9ea, 0x9ad0ea),
    ("megadrive", "MEGA DRIVE", "MD", 0x1d1d20, 0xc8102e),
    ("megadrivejp", "MEGA DRIVE", "MD", 0x1d1d20, 0xc8102e),
    ("genesis", "GENESIS", "GENESIS", 0x1d1d20, 0xc8102e),
    ("mastersystem", "MASTER SYSTEM", "SMS", 0x1c1c1e, 0xc8102e),
    ("segacd", "SEGA CD", "SEGA CD", 0x1d1d20, 0xc8102e),
    ("sega32x", "32X", "32X", 0x1d1d20, 0xc8102e),
    ("saturn", "SATURN", "SATURN", 0x38393f, 0x5b5f7a),
    ("dreamcast", "DREAMCAST", "DC", 0xe2e0da, 0xe2711d),
    ("psx", "PLAYSTATION", "PS1", 0xb3b2ad, 0x55575d),
    ("ps2", "PLAYSTATION 2", "PS2", 0x1e1f24, 0x2b46a8),
    ("pcengine", "PC ENGINE", "PCE", 0xe8e6e0, 0x3a3a3a),
    ("tg16", "TURBOGRAFX-16", "TG-16", 0x2a2a2c, 0xd86b1c),
    ("neogeo", "NEO GEO", "NEO GEO", 0x1a1a1c, 0xb08d3a),
    ("atari2600", "ATARI 2600", "2600", 0x1b1a19, 0x7a4f2c),
    ("atari7800", "ATARI 7800", "7800", 0x1b1a19, 0x9a9a9a),
    ("xbox", "XBOX", "XBOX", 0x1d1f1d, 0x107c10),
];

/// Home consoles that play discs.
const DISC: &[&str] = &["psx", "ps2", "segacd", "megacd", "saturn", "dreamcast", "gamecube", "gc", "wii", "xbox", "pcenginecd", "3do", "cdi"];

/// The design for `system` in `variant` (`gb`: Options → Picture → Game Boy model).
pub fn design(variant: Variant, system: &str, gb: GbModel) -> Design {
    let disc = DISC.contains(&system);
    let d = |kind, name, short, body, accent| Design { variant, kind, name, short, body, accent, disc };
    match system {
        "gba" | "gbah" | "gbav" => d(Kind::Gba, "GAME BOY ADVANCE", "GBA", 0x4b3f9e, 0xa9a5b8),
        "gb" | "gbh" | "gbc" | "gbch" => {
            let model = match gb {
                GbModel::Auto if system.starts_with("gbc") => GbModel::Color,
                GbModel::Auto => GbModel::Dmg,
                m => m,
            };
            match model {
                GbModel::Pocket => d(Kind::GameBoy(model), "Game Boy Pocket", "Pocket", 0xb9bcc1, 0x3a3a40),
                GbModel::Color => d(Kind::GameBoy(model), "Game Boy Color", "GBC", 0x2e8c9a, 0x2d2d33),
                _ => d(Kind::GameBoy(GbModel::Dmg), "Game Boy", "Game Boy", 0xc8c4ba, 0x9b2f5d),
            }
        }
        "psp" => d(Kind::Psp, "PLAYSTATION PORTABLE", "PSP", 0x16161a, 0x26262c),
        "nds" | "ds" => d(Kind::Ds, "Nintendo DS", "DS", 0xa9adb4, 0x2b2d33),
        _ => {
            if let Some(&(_, name, short, body)) = HANDHELDS.iter().find(|h| h.0 == system) {
                return d(Kind::Handheld, name, short, body, 0x45474d);
            }
            if let Some(&(_, name, short, body, accent)) = HOME.iter().find(|h| h.0 == system) {
                return d(Kind::Tv, name, short, body, accent);
            }
            let short = crate::system_names::short(system).unwrap_or("");
            d(Kind::Tv, short, short, darker(crate::bezel::system_colour(system)), 0x55575d)
        }
    }
}

fn darker(c: u32) -> u32 {
    let ch = |s: u32| ((c >> s & 255) * 3 / 5) << s;
    ch(16) | ch(8) | ch(0)
}

// --- Where the picture goes --------------------------------------------------------------------------------

/// The share of the screen's short side a part takes.
fn s_of(w: u32, h: u32) -> f32 {
    w.min(h) as f32
}

/// The DS picture stacked (one screen wide, two high plus a gap): the lid and base design applies.
fn stacked(sw: u32, sh: u32) -> bool {
    sw == 256 && (384..=510).contains(&sh)
}

/// The room the Console frame keeps around the picture on a `w`×`h` screen, [left, right, top, bottom]: the lens and
/// the name. Tuned per shape: on a screen much wider than tall, handhelds keep room for their D-pad and buttons beside
/// the lens; on 4:3 and square screens only a strip of the body, so the picture stays big.
pub fn margins(kind: Kind, w: u32, h: u32, sw: u32, sh: u32) -> [f32; 4] {
    let s = s_of(w, h);
    let (wf, wide) = (w as f32, w as f32 / h as f32 >= 1.5);
    match kind {
        Kind::Ds if stacked(sw, sh) => {
            let side = (0.12 * wf).max(0.16 * s);
            [side, side, 0.025 * s, 0.025 * s]
        }
        Kind::Gba | Kind::Handheld | Kind::Ds => {
            let lens = 0.045 * s;
            let side = if wide { (0.13 * wf).max(0.10 * s + lens) } else { 0.05 * s + lens };
            [side, side, 0.06 * s + lens, 0.05 * s + lens + 0.075 * s]
        }
        Kind::GameBoy(_) => {
            let lens = 0.045 * s;
            [0.10 * wf, 0.10 * wf, 0.032 * s + lens + 0.035 * s, 0.10 * s + lens * 0.8]
        }
        Kind::Psp => {
            let side = (0.12 * wf).max(0.16 * s);
            [side, side, 0.07 * s + 0.02 * s, 0.05 * s + 0.02 * s + 0.06 * s]
        }
        Kind::Tv => {
            let tube = 0.028 * s;
            [0.035 * s + tube, 0.035 * s + tube, 0.035 * s + tube, 0.02 * s + tube + 0.085 * s]
        }
    }
}

/// The room right round the picture that must stay on the screen, [left, right, top, bottom]: the glass (or the TV's
/// tube and its sloped bezel) and the name printed under it. Only the body round that may run off the screen.
pub fn glass_room(kind: Kind, w: u32, h: u32, sw: u32, sh: u32) -> [f32; 4] {
    let s = s_of(w, h);
    match kind {
        Kind::Ds if stacked(sw, sh) => [0.018 * s; 4],
        Kind::Gba | Kind::Handheld | Kind::Ds => {
            let lens = 0.045 * s;
            [lens, lens, lens, lens + 0.075 * s]
        }
        Kind::GameBoy(_) => {
            let lens = 0.045 * s;
            [lens * 1.55, lens * 1.55, lens + 0.032 * s, lens * 0.8 + 0.10 * s]
        }
        Kind::Psp => [0.02 * s, 0.02 * s, 0.02 * s, 0.02 * s + 0.06 * s],
        Kind::Tv => [0.046 * s, 0.046 * s, 0.046 * s, 0.028 * s + 0.085 * s],
    }
}

/// Where the picture goes in the Console frame: in the frame's window ([`margins`]), at a whole-number scale when that
/// reaches [`ENOUGH`] of the largest picture the window holds, else as large as it holds in the game's shape (Crisp
/// sharpness hides the uneven pixels). One whole step more is taken when it only eats into the body round the glass, never
/// into the glass or the name ([`glass_room`]), which always stay on the screen. Screen scaling still counts: Aspect is always the largest picture, Integer,
/// smaller one whole step below. `aspect` is the core's display aspect (0: the frame's own shape).
pub fn console_rect(d: Design, scaling: Scaling, view_w: u32, view_h: u32, src_w: u32, src_h: u32, aspect: f32) -> Rect {
    let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
    let (sw, sh) = (src_w.max(1), src_h.max(1));
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect.clamp(0.05, 20.0) } else { sw as f32 / sh as f32 };
    let m = margins(d.kind, view_w.max(1), view_h.max(1), sw, sh);
    let g = glass_room(d.kind, view_w.max(1), view_h.max(1), sw, sh);
    let (ww, wh) = ((vw - m[0] - m[1]).max(1.0), (vh - m[2] - m[3]).max(1.0));
    let line_w = sh as f32 * aspect;
    let fit = (ww / line_w).min(wh / sh as f32);
    let mut k = fit.floor();
    let up = k + 1.0;
    if up * line_w <= vw - g[0] - g[1] && up * sh as f32 <= vh - g[2] - g[3] && up <= fit * 1.08 {
        k = up;
    }
    let scale = match scaling {
        Scaling::Aspect | Scaling::Fullscreen => fit,
        Scaling::IntegerSmaller if k >= 2.0 => k - 1.0,
        _ if k >= 1.0 && k / fit >= ENOUGH => k,
        _ => fit,
    };
    let (pw, ph) = ((line_w * scale).round().clamp(1.0, vw), (sh as f32 * scale).round().clamp(1.0, vh));
    // Centred in the window, then moved only as far as needed to keep the glass and the name on the screen.
    let x = (m[0] + (ww - pw) / 2.0).min(vw - g[1] - pw).max(g[0]).round().clamp(0.0, vw - pw);
    let y = (m[2] + (wh - ph) / 2.0).min(vh - g[3] - ph).max(g[2]).round().clamp(0.0, vh - ph);
    Rect { x: x as u32, y: y as u32, w: pw as u32, h: ph as u32 }
}

// --- Letters ------------------------------------------------------------------------------------------------

fn font() -> &'static fontdue::Font {
    static F: OnceLock<fontdue::Font> = OnceLock::new();
    F.get_or_init(|| fontdue::Font::from_bytes(crate::font_style::BARLOW_TITLE, fontdue::FontSettings::default()).expect("Barlow Condensed"))
}

/// Where a label's text sits.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Left,
    Centre,
}

/// A line of text printed on the frame: the name, or a small label such as POWER.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Label {
    pub text: &'static str,
    /// The anchor (left end or centre, by `align`) and the vertical centre of the capitals.
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// Space between letters as a share of the size.
    pub track: f32,
    pub colour: Rgb,
    pub alpha: f32,
    pub align: Align,
}

impl Label {
    fn width_at(text: &str, size: f32, track: f32) -> f32 {
        let f = font();
        let n = text.chars().count();
        text.chars().map(|c| f.metrics(c, size).advance_width).sum::<f32>() + track * size * n.saturating_sub(1) as f32
    }

    pub fn width(&self) -> f32 {
        Self::width_at(self.text, self.size, self.track)
    }

    /// Left end and baseline.
    fn origin(&self) -> (f32, f32) {
        let cap = font().metrics('H', self.size).height as f32;
        let left = if self.align == Align::Left { self.x } else { self.x - self.width() / 2.0 };
        (left, self.y + cap / 2.0)
    }

    /// The box the letters can reach: from the font's ascent above the baseline to its descent below.
    pub fn bounds(&self) -> Box4 {
        let (x, base) = self.origin();
        let lm = font().horizontal_line_metrics(self.size).expect("line metrics");
        (x, base - lm.ascent, x + self.width(), base - lm.descent)
    }
}

/// The largest size up to `size` at which `text` is at most `room` wide.
fn fitted(text: &str, size: f32, track: f32, room: f32) -> f32 {
    let w = Label::width_at(text, size, track);
    if w <= room { size } else { size * room / w }
}

/// Prints `label` over the canvas (premultiplied), never on the picture.
fn print(c: &mut Canvas, l: &Label, game: Rect) {
    let f = font();
    let (mut pen, base) = l.origin();
    for ch in l.text.chars() {
        let (m, cov) = f.rasterize(ch, l.size);
        let gx = (pen + m.xmin as f32).round() as i32;
        let gy = (base - m.height as f32 - m.ymin as f32).round() as i32;
        for j in 0..m.height as i32 {
            for i in 0..m.width as i32 {
                let (x, y) = (gx + i, gy + j);
                if x < 0 || y < 0 || x >= c.w as i32 || y >= c.h as i32 {
                    continue;
                }
                let (xu, yu) = (x as u32, y as u32);
                if xu >= game.x && xu < game.x + game.w && yu >= game.y && yu < game.y + game.h {
                    continue;
                }
                let k = cov[(j * m.width as i32 + i) as usize] as f32 / 255.0 * l.alpha;
                if k <= 0.0 {
                    continue;
                }
                let p = (yu * c.w + xu) as usize * 4;
                for (n, v) in l.colour.iter().enumerate() {
                    c.rgba[p + n] = (c.rgba[p + n] as f32 * (1.0 - k) + v * 255.0 * k).round().clamp(0.0, 255.0) as u8;
                }
                c.rgba[p + 3] = (c.rgba[p + 3] as f32 * (1.0 - k) + 255.0 * k).round().min(255.0) as u8;
            }
        }
        pen += m.advance_width + l.track * l.size;
    }
}

// --- Shading ------------------------------------------------------------------------------------------------

fn cov(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn hex(c: u32) -> Rgb {
    crate::frames::rgb(c)
}

fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

/// Distance (roughly, exact on the axes) to the outline |x/a|^p + |y/b|^p = 1.
fn superellipse(x: f32, y: f32, cx: f32, cy: f32, a: f32, b: f32, p: f32) -> f32 {
    let (u, v) = (((x - cx) / a).abs(), ((y - cy) / b).abs());
    ((u.powf(p) + v.powf(p)).powf(1.0 / p) - 1.0) * a.min(b)
}

/// A soft shadow of a shape (its distance `d` at the point the shadow falls from): 1 under it, 0 a `r` away.
fn soft(d: f32, r: f32) -> f32 {
    1.0 - smoothstep(-r, r, d)
}

/// Moulded plastic: lit from above, a rounded edge `bevel` wide (lit on top, dark below), a faint sheen and grain.
#[derive(Clone, Copy)]
struct Plastic {
    base: Rgb,
    bevel: f32,
    rim: f32,
    sheen: f32,
    grain: f32,
}

impl Plastic {
    fn new(base: Rgb, bevel: f32) -> Self {
        Plastic { base, bevel, rim: 0.45, sheen: 0.0, grain: 0.0 }
    }

    fn at(&self, x: f32, y: f32, d: f32, sdf: impl Fn(f32, f32) -> f32, view: (f32, f32)) -> Rgb {
        let t = y / view.1;
        let mut c = scale(self.base, 1.0 + 0.18 * (0.5 - t));
        if d > -self.bevel {
            let (nx, ny) = normal(sdf, x, y);
            let edge = (1.0 + d / self.bevel).clamp(0.0, 1.0).powi(2);
            let lit = -ny * 0.8 - nx * 0.2;
            c = scale(c, 1.0 + self.rim * edge * lit);
        }
        if self.sheen > 0.0 {
            let u = (x - 0.8 * y) / view.0;
            let s = self.sheen * (-((u - 0.25) / 0.12).powi(2)).exp();
            c = [c[0] + s, c[1] + s, c[2] + s];
        }
        if self.grain > 0.0 {
            c = scale(c, 1.0 + self.grain * noise(x as u32, y as u32));
        }
        c
    }
}

/// Dark glass: lit from above, a broad and a thin diagonal reflection, a fine lit lip along its lower edge.
fn glass(base: Rgb, x: f32, y: f32, d: f32, sdf: impl Fn(f32, f32) -> f32, view: (f32, f32), refl: f32, lip: f32) -> Rgb {
    let t = y / view.1;
    let mut c = scale(base, 1.0 + 0.25 * (0.5 - t));
    let u = (x + 0.6 * y) / view.0;
    let r = refl * (-((u - 0.22) / 0.09).powi(2)).exp() + refl * 0.6 * (-((u - 0.38) / 0.015).powi(2)).exp();
    c = [c[0] + r, c[1] + r, c[2] + r];
    if d > -1.5 {
        let (_, ny) = normal(sdf, x, y);
        let k = lip * (1.0 + d / 1.5).clamp(0.0, 1.0) * ny.max(0.0);
        c = [c[0] + k, c[1] + k, c[2] + k];
    }
    c
}

/// A warm wooden desk in a dim room (behind the handhelds), or a plain wall (behind the TV).
fn backdrop(x: f32, y: f32, (w, h): (f32, f32), desk: bool) -> Rgb {
    let t = y / h;
    let (top, bottom) = if desk { (hex(0x2a221d), hex(0x16120f)) } else { (hex(0x2b2320), hex(0x120e0c)) };
    let mut c = mix(top, bottom, t);
    if desk {
        // Long soft grain at the same size on every screen (in units of a 720-line screen), very low contrast.
        let k = 720.0 / w.min(h);
        let (gx, gy) = (x * k, y * k);
        let g = ((gy * 0.045 + 2.2 * (gx * 0.0035 + gy * 0.002).sin() + 0.8 * (gx * 0.011).sin()).sin()) * 0.5 + 0.5;
        let g2 = ((gy * 0.31 + gx * 0.004 + 4.0 * g).sin()) * 0.5 + 0.5;
        c = scale(c, 1.0 + 0.07 * (g - 0.5) + 0.035 * (g2 - 0.5));
        let (lx, ly) = (x / w - 0.3, y / h - 0.1);
        c = scale(c, 0.85 + 0.35 * (-(lx * lx + ly * ly) / 0.25).exp());
    }
    let (vx, vy) = (x / w - 0.5, y / h - 0.5);
    scale(c, 1.0 - 0.55 * (vx * vx + vy * vy))
}

// --- Plans: what is placed besides the shapes ---------------------------------------------------------------

/// The labels and the power light of a frame (positions in screen pixels).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub labels: Vec<Label>,
    /// Centre and radius.
    pub light: Option<(f32, f32, f32)>,
}

#[derive(Clone, Copy)]
struct Ctx {
    w: f32,
    h: f32,
    s: f32,
    pic: Box4,
    game: Rect,
    px: f32,
    d: Design,
}

impl Ctx {
    fn view(&self) -> (f32, f32) {
        (self.w, self.h)
    }
}

/// The plan of the frame `d` on a `view_w`×`view_h` screen around the picture `game` (`px` screen pixels per game
/// pixel): its labels and light. The same numbers the painter uses.
pub fn plan(d: Design, view_w: u32, view_h: u32, game: Rect, px: f32) -> Plan {
    let c = ctx(d, view_w, view_h, game, px);
    match (d.variant, d.kind) {
        (Variant::PictureFirst, _) => first::geo(&c).plan,
        (_, Kind::Gba | Kind::Handheld) => wide::geo(&c).plan,
        (_, Kind::Ds) if stacked_gap(game, px).is_some() => ds::geo(&c).plan,
        (_, Kind::Ds) => wide::geo(&c).plan,
        (_, Kind::GameBoy(_)) => gb::geo(&c).plan,
        (_, Kind::Psp) => psp::geo(&c).plan,
        (_, Kind::Tv) => tv::geo(&c).plan,
    }
}

/// The Console frame's glass round the picture (the lens, each DS screen's glass, the TV's tube with its sloped bezel),
/// as the painter draws it; Picture first has none.
pub fn glass_boxes(d: Design, view_w: u32, view_h: u32, game: Rect, px: f32) -> Vec<Box4> {
    let c = ctx(d, view_w, view_h, game, px);
    match (d.variant, d.kind) {
        (Variant::PictureFirst, _) => Vec::new(),
        (_, Kind::Gba | Kind::Handheld) => vec![wide::geo(&c).geo.lens],
        (_, Kind::Ds) if stacked_gap(game, px).is_some() => {
            let g = ds::geo(&c).geo;
            vec![g.top_glass, g.bottom_glass]
        }
        (_, Kind::Ds) => vec![wide::geo(&c).geo.lens],
        (_, Kind::GameBoy(_)) => vec![gb::geo(&c).geo.lens],
        (_, Kind::Psp) => vec![psp::geo(&c).geo.lens],
        (_, Kind::Tv) => vec![grow(tv::geo(&c).geo.tube, [0.018 * c.s; 4])],
    }
}

fn ctx(d: Design, view_w: u32, view_h: u32, game: Rect, px: f32) -> Ctx {
    let (w, h) = (view_w as f32, view_h as f32);
    Ctx { w, h, s: w.min(h), pic: hole(game), game, px: px.max(0.1), d }
}

/// Draws the frame `d`; None when the picture fills the screen (nothing to frame).
pub fn generate(d: Design, view_w: u32, view_h: u32, game: Rect, px: f32) -> Option<Bezel> {
    if game.w >= view_w && game.h >= view_h {
        return None;
    }
    let c = ctx(d, view_w, view_h, game, px);
    let mut canvas = Canvas::new(view_w, view_h);
    let plan = match (d.variant, d.kind) {
        (Variant::PictureFirst, _) => first::paint(&c, &mut canvas),
        (_, Kind::Gba | Kind::Handheld) => wide::paint(&c, &mut canvas),
        (_, Kind::Ds) if stacked_gap(game, px).is_some() => ds::paint(&c, &mut canvas),
        (_, Kind::Ds) => wide::paint(&c, &mut canvas),
        (_, Kind::GameBoy(_)) => gb::paint(&c, &mut canvas),
        (_, Kind::Psp) => psp::paint(&c, &mut canvas),
        (_, Kind::Tv) => tv::paint(&c, &mut canvas),
    };
    for l in &plan.labels {
        print(&mut canvas, l, game);
    }
    let inlay = (d.variant == Variant::Console && d.kind == Kind::Ds).then(|| ds::gap_rect(&c)).flatten();
    if let Some(r) = inlay {
        ds::paint_hinge(&c, &mut canvas, r);
    }
    let mut b = canvas.done(game);
    b.inlay = inlay;
    Some(match plan.light {
        Some((x, y, r)) => b.with_led(Spot { x, y, r }, d.model()),
        None => b,
    })
}

/// The whole screen: every built-in Console frame fills it.
fn screen(c: &Ctx) -> Box4 {
    (0.0, 0.0, c.w, c.h)
}

// --- GBA and the generic handheld ---------------------------------------------------------------------------

mod wide {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        pub(super) lens: Box4,
        lens_r: f32,
        body: (f32, f32, f32, f32),
        shoulders: bool,
        dpad: Option<(f32, f32, f32)>,
        buttons: Option<(f32, f32)>,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let (lens_b, label) = (0.045 * s, 0.075 * s);
        let p = c.pic;
        let lens = (p.0 - lens_b, p.1 - lens_b, p.2 + lens_b, p.3 + lens_b + label);
        let (bcx, bcy) = ((lens.0 + lens.2) / 2.0, (lens.1 + lens.3) / 2.0 + 0.01 * s);
        let band = lens.0.max(0.0);
        let a = (lens.2 - lens.0) / 2.0 + (1.9 * band).max(0.30 * s);
        let b = (lens.3 - lens.1) / 2.0 + 0.085 * s;
        // Controls only where they can be drawn at a believable size: smaller ones look like toys.
        let show = band >= 0.15 * s;
        let ds = (0.11 * s).min(band * 0.42);
        let dcy = p.1 + (p.3 - p.1) * 0.42;
        let handheld = c.d.kind != Kind::Gba;
        let light = if c.w - lens.2 >= 0.05 * s {
            (lens.2 + 0.03 * s, lens.1 + 0.03 * s, 0.006 * s)
        } else {
            (lens.0 + lens_b * 0.5, lens.1 + lens_b * 0.5, 0.006 * s)
        };
        let name = Label {
            text: c.d.name,
            x: (lens.0 + lens.2) / 2.0,
            y: p.3 + lens_b * 0.6 + label * 0.5,
            size: fitted(c.d.name, 0.036 * s, 0.16, (lens.2 - lens.0) * 0.9),
            track: 0.16,
            colour: [0.78, 0.78, 0.82],
            alpha: 0.85,
            align: Align::Centre,
        };
        Out {
            geo: Geo {
                lens,
                lens_r: 0.035 * s,
                body: (bcx, bcy, a, b),
                shoulders: !handheld,
                dpad: show.then_some((band * 0.5, dcy, ds)),
                buttons: show.then_some((c.w - band * 0.5, dcy)),
            },
            plan: Plan { labels: vec![name], light: Some(light) },
        }
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view) = (c.s, c.view());
        let (bcx, bcy, a, b) = g.body;
        let body_sdf = move |x: f32, y: f32| superellipse(x, y, bcx, bcy, a, b, 3.2);
        let lens = g.lens;
        let lens_sdf = move |x: f32, y: f32| sd_round_rect(x, y, lens, g.lens_r);
        let step = grow(lens, [0.02 * s; 4]);
        let body = Plastic { sheen: 0.05, ..Plastic::new(hex(c.d.body), 0.03 * s) };
        let key = Plastic { rim: 0.5, ..Plastic::new(hex(if c.d.kind == Kind::Gba { 0x9d98ad } else { 0x45474d }), 0.01 * s) };
        let btn = Plastic { rim: 0.6, ..Plastic::new(hex(c.d.accent), 0.02 * s) };
        let shoulder = Plastic::new(hex(0x8f8b9a), 0.01 * s);
        let slot_col = scale(hex(c.d.body), 0.3);
        canvas.paint(screen(c), c.game, move |x, y| {
            let mut col = backdrop(x, y, view, true);
            if g.shoulders {
                for sx in [-1.0f32, 1.0] {
                    let r = (bcx + sx * a * 0.62 - a * 0.28, bcy - b * 1.02, bcx + sx * a * 0.62 + a * 0.28, bcy - b * 0.7);
                    let d = sd_round_rect(x, y, r, 0.05 * s);
                    if d < 1.0 {
                        col = mix(col, shoulder.at(x, y, d, |x, y| sd_round_rect(x, y, r, 0.05 * s), view), cov(d));
                    }
                }
            }
            let shadow = soft(body_sdf(x, y - 0.012 * s), 0.03 * s) * 0.6;
            col = scale(col, 1.0 - shadow);
            let d = body_sdf(x, y);
            if d < 1.0 {
                col = mix(col, body.at(x, y, d, body_sdf, view), cov(d));
                // A moulded step round the lens: its upper inner edge in shadow.
                if sd_round_rect(x, y, step, 0.06 * s) < 0.0 {
                    let shifted = sd_round_rect(x, y - 0.004 * s, step, 0.06 * s);
                    col = scale(col, 1.0 - 0.35 * smoothstep(-0.01 * s, 0.01 * s, shifted));
                }
                if let Some((dcx, dcy, r)) = g.dpad.filter(|&(dcx, dcy, r)| (x - dcx).abs() < r * 1.3 && y > dcy - r * 1.3 && y < dcy + r * 1.6) {
                    let well = circle(x, y, dcx, dcy, r * 0.78);
                    if well < 0.0 {
                        col = scale(col, 1.0 - 0.45 * smoothstep(-0.008 * s, 0.008 * s, circle(x, y - 0.004 * s, dcx, dcy, r * 0.78)));
                    }
                    let arm = r * 0.22;
                    let cross = move |x: f32, y: f32| {
                        sd_round_rect(x, y, (dcx - r * 0.62, dcy - arm, dcx + r * 0.62, dcy + arm), arm * 0.35)
                            .min(sd_round_rect(x, y, (dcx - arm, dcy - r * 0.62, dcx + arm, dcy + r * 0.62), arm * 0.35))
                    };
                    col = scale(col, 1.0 - 0.5 * soft(cross(x, y - 0.006 * s), 0.006 * s));
                    let dc = cross(x, y);
                    if dc < 1.0 {
                        col = mix(col, key.at(x, y, dc, cross, view), cov(dc));
                    }
                    for i in 0..2 {
                        let (sx, sy, sr) = (dcx - r * 0.15 + i as f32 * r * 0.42, dcy + r * 1.25, r * 0.11);
                        let d = circle(x, y, sx, sy, sr);
                        if d < 1.0 {
                            col = mix(col, key.at(x, y, d, |x, y| circle(x, y, sx, sy, sr), view), cov(d));
                        }
                    }
                }
                let near = |&((acx, acy), (_, _, r)): &((f32, f32), (f32, f32, f32))| (x - acx).abs() < r * 1.1 && y > acy - r * 0.7 && y < acy + r * 1.8;
                if let Some(((acx, acy), (_, _, r))) = g.buttons.zip(g.dpad).filter(near) {
                    let br = r * 0.26;
                    for (ox, oy) in [(0.42f32, -0.22f32), (-0.32, 0.18)] {
                        let (bx, by) = (acx + ox * r, acy + oy * r);
                        col = scale(col, 1.0 - 0.5 * soft(circle(x, y - 0.006 * s, bx, by, br), 0.006 * s));
                        let d = circle(x, y, bx, by, br);
                        if d < 1.0 {
                            col = mix(col, btn.at(x, y, d, |x, y| circle(x, y, bx, by, br), view), cov(d));
                        }
                    }
                    for i in 0..6 {
                        let sy = acy + r * (0.95 + i as f32 * 0.13);
                        let sx = acx - r * 0.45 + i as f32 * r * 0.06;
                        let d = sd_round_rect(x, y, (sx, sy, sx + r * 0.8, sy + r * 0.045), r * 0.02);
                        col = mix(col, slot_col, cov(d) * 0.75);
                    }
                }
            }
            // The lens, with a fine contact shadow.
            col = scale(col, 1.0 - 0.5 * soft(lens_sdf(x, y - 0.002 * s), 0.004 * s));
            let dl = lens_sdf(x, y);
            if dl < 1.0 {
                col = mix(col, glass(hex(0x16161c), x, y, dl, lens_sdf, view, 0.07, 0.25), cov(dl));
            }
            Some((col, 1.0))
        });
        plan
    }
}

// --- The Game Boy family ------------------------------------------------------------------------------------

mod gb {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        pub(super) lens: Box4,
        lens_r: [f32; 4],
        body: Box4,
        lines: Option<f32>,
        controls: Option<(f32, f32)>,
        model: GbModel,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let model = if let Kind::GameBoy(m) = c.d.kind { m } else { GbModel::Dmg };
        let (lens_b, top_lines, label) = (0.045 * s, 0.032 * s, 0.10 * s);
        let p = c.pic;
        let lens = (p.0 - lens_b * 1.55, p.1 - lens_b - top_lines, p.2 + lens_b * 1.55, p.3 + lens_b * 0.8);
        let corner = (0.12 * s).min(crate::frames_more::corner_max(lens.2 - p.2, lens.3 - p.3, 3.0));
        let body = (lens.0 - 0.25 * s, lens.1 - 0.045 * s, lens.2 + 0.25 * s, c.h + 0.4 * s);
        let room = c.h - lens.3 - label;
        let name_col = match model {
            GbModel::Dmg => [0.15, 0.18, 0.43],
            GbModel::Pocket => [0.24, 0.24, 0.26],
            _ => [0.92, 0.92, 0.94],
        };
        let name = Label {
            text: c.d.name,
            x: lens.0 + 0.01 * s,
            y: lens.3 + label * 0.45,
            size: fitted(c.d.name, 0.058 * s, 0.02, (c.w - lens.0 - 0.02 * s).max(1.0)),
            track: 0.02,
            colour: name_col,
            alpha: 0.95,
            align: Align::Left,
        };
        let light = (lens.0 + lens_b * 0.6, p.1 + (p.3 - p.1) * 0.32, 0.007 * s);
        Out {
            geo: Geo {
                lens,
                lens_r: [0.025 * s, 0.025 * s, corner, 0.025 * s],
                body,
                lines: (model == GbModel::Dmg).then_some(lens.1 + top_lines * 0.55),
                // Only where the D-pad's middle shows: a sliver of it at the screen edge reads as a mistake.
                controls: (room > 0.14 * s).then_some((lens.0 + 0.05 * s, lens.3 + label + 0.1 * s)),
                model,
            },
            plan: Plan { labels: vec![name], light: Some(light) },
        }
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view, p) = (c.s, c.view(), c.pic);
        let body_r = [0.03 * s, 0.03 * s, 0.25 * s, 0.03 * s];
        let bx = g.body;
        let body_sdf = move |x: f32, y: f32| sd_rr4(x, y, bx, body_r);
        let lx = g.lens;
        let lens_sdf = move |x: f32, y: f32| sd_rr4(x, y, lx, g.lens_r);
        let metal = g.model == GbModel::Pocket;
        let body = Plastic { rim: 0.3, sheen: if metal { 0.08 } else { 0.04 }, grain: 0.03, ..Plastic::new(hex(c.d.body), 0.025 * s) };
        let lens_col = hex(match g.model {
            GbModel::Dmg => 0x4f5466,
            _ => 0x26272c,
        });
        let pad = Plastic { rim: 0.6, ..Plastic::new(hex(0x2d2d33), 0.01 * s) };
        let ab = Plastic { rim: 0.5, ..Plastic::new(hex(c.d.accent), 0.03 * s) };
        canvas.paint(screen(c), c.game, move |x, y| {
            let mut col = backdrop(x, y, view, true);
            col = scale(col, 1.0 - 0.6 * soft(body_sdf(x, y - 0.01 * s), 0.025 * s));
            let d = body_sdf(x, y);
            if d < 1.0 {
                col = mix(col, body.at(x, y, d, body_sdf, view), cov(d));
                // Ridges along the top edge.
                for i in (0..3).filter(|_| y < bx.1 + 0.05 * s) {
                    let yy = bx.1 + 0.012 * s + i as f32 * 0.009 * s;
                    let dr = sd_round_rect(x, y, (lx.0 - 0.2 * s, yy, lx.2 + 0.2 * s, yy + 0.003 * s), 1.0);
                    col = mix(col, scale(hex(c.d.body), 0.72), cov(dr) * 0.35);
                }
                if let Some((dcx, dcy)) = g.controls.filter(|&(_, dcy)| y > dcy - 0.12 * s) {
                    let r = 0.09 * s;
                    let arm = r * 0.3;
                    let cross = move |x: f32, y: f32| {
                        sd_round_rect(x, y, (dcx - r, dcy - arm, dcx + r, dcy + arm), arm * 0.3).min(sd_round_rect(x, y, (dcx - arm, dcy - r, dcx + arm, dcy + r), arm * 0.3))
                    };
                    col = scale(col, 1.0 - 0.5 * soft(cross(x, y - 0.006 * s), 0.006 * s));
                    let dc = cross(x, y);
                    if dc < 1.0 {
                        col = mix(col, pad.at(x, y, dc, cross, view), cov(dc));
                    }
                    for i in 0..2 {
                        let (cx, cy) = (lx.2 - 0.16 * s + i as f32 * 0.13 * s, dcy - i as f32 * 0.05 * s + 0.02 * s);
                        col = scale(col, 1.0 - 0.5 * soft(circle(x, y - 0.006 * s, cx, cy, 0.05 * s), 0.006 * s));
                        let db = circle(x, y, cx, cy, 0.05 * s);
                        if db < 1.0 {
                            col = mix(col, ab.at(x, y, db, |x, y| circle(x, y, cx, cy, 0.05 * s), view), cov(db));
                        }
                    }
                }
            }
            col = scale(col, 1.0 - 0.4 * soft(lens_sdf(x, y - 0.002 * s), 0.004 * s));
            let dl = lens_sdf(x, y);
            if dl < 1.0 {
                let mut gcol = glass(lens_col, x, y, dl, lens_sdf, view, 0.06, 0.15);
                // Two thin printed lines above the picture, in our own colours.
                if let Some(ly) = g.lines.filter(|&ly| y > ly - 2.0 && y < ly + 0.02 * s) {
                    for (i, lc) in [0x7a3b5e, 0x2f3c74].into_iter().enumerate() {
                        let y0 = ly + i as f32 * 0.011 * s;
                        let dln = sd_round_rect(x, y, (lx.0 + 0.035 * s, y0, lx.2 - 0.035 * s, y0 + 0.0045 * s), 1.0);
                        gcol = mix(gcol, hex(lc), cov(dln));
                    }
                }
                // A dark well right round the picture.
                let dw = sd_round_rect(x, y, (p.0 - 3.0, p.1 - 3.0, p.2 + 3.0, p.3 + 3.0), 2.0);
                gcol = mix(gcol, hex(0x1f2128), cov(dw));
                col = mix(col, gcol, cov(dl));
            }
            Some((col, 1.0))
        });
        plan
    }
}

// --- PSP ----------------------------------------------------------------------------------------------------

mod psp {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        pub(super) lens: Box4,
        body: Box4,
        controls: Option<(f32, f32, f32, f32)>,
        keys_y: f32,
        cx: f32,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let (lens_b, label) = (0.02 * s, 0.06 * s);
        let p = c.pic;
        let lens = grow(p, [lens_b; 4]);
        let (bcx, bcy) = ((lens.0 + lens.2) / 2.0, (lens.1 + lens.3) / 2.0 + label * 0.3);
        let room = lens.0.max(0.0);
        let a = (lens.2 - lens.0) / 2.0 + (1.7 * room).max(0.36 * s);
        let b = (lens.3 - lens.1) / 2.0 + 0.07 * s + label * 0.5;
        let r = (room * 0.3).min(0.09 * s);
        let name = Label {
            text: c.d.name,
            x: bcx,
            y: lens.3 + label * 0.55,
            size: fitted(c.d.name, 0.03 * s, 0.25, (lens.2 - lens.0) * 0.7),
            track: 0.25,
            colour: [0.67, 0.67, 0.71],
            alpha: 0.8,
            align: Align::Centre,
        };
        Out {
            geo: Geo {
                lens,
                body: (bcx - a, bcy - b, bcx + a, bcy + b),
                controls: (room >= 0.12 * s).then_some((room * 0.5, c.w - room * 0.5, bcy - b * 0.25, r)),
                keys_y: lens.3 + label + 0.012 * s,
                cx: bcx,
            },
            plan: Plan { labels: vec![name], light: Some((lens.0 + 0.02 * s, lens.3 + label * 0.55, 0.005 * s)) },
        }
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view) = (c.s, c.view());
        let bb = g.body;
        let br = (bb.3 - bb.1) / 2.0 * 0.98;
        let body_sdf = move |x: f32, y: f32| sd_round_rect(x, y, bb, br);
        let inset = grow(bb, [-0.012 * s; 4]);
        let lx = g.lens;
        let lens_sdf = move |x: f32, y: f32| sd_round_rect(x, y, lx, 0.006 * s);
        let body = Plastic { rim: 0.9, sheen: 0.10, ..Plastic::new(hex(c.d.body), 0.03 * s) };
        let key = Plastic { rim: 0.8, ..Plastic::new(hex(0x2a2a30), 0.006 * s) };
        let face = Plastic { rim: 0.8, ..Plastic::new(hex(c.d.accent), 0.02 * s) };
        let nub = Plastic { rim: 0.6, grain: 0.1, ..Plastic::new(hex(0x3a3a40), 0.02 * s) };
        canvas.paint(screen(c), c.game, move |x, y| {
            let mut col = backdrop(x, y, view, true);
            col = scale(col, 1.0 - 0.7 * soft(body_sdf(x, y - 0.012 * s), 0.03 * s));
            let d = body_sdf(x, y);
            if d < 1.0 {
                col = mix(col, body.at(x, y, d, body_sdf, view), cov(d));
                let trim = sd_round_rect(x, y, inset, br * 0.96).abs() - 0.0018 * s;
                col = mix(col, hex(0x9a9ca3), cov(trim) * 0.8);
                if let Some((dcx, acx, cy, r)) = g.controls.filter(|&(dcx, acx, _, r)| x < dcx + r * 1.2 || x > acx - r * 1.2) {
                    let well = circle(x, y, dcx, cy, r);
                    if well < 0.0 {
                        col = scale(col, 1.0 - 0.6 * smoothstep(-0.008 * s, 0.008 * s, circle(x, y - 0.004 * s, dcx, cy, r)));
                    }
                    for q in 0..4 {
                        let (ux, uy) = [(1.0f32, 0.0f32), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][q];
                        let (kx, ky) = (dcx + ux * r * 0.55, cy + uy * r * 0.55);
                        let (hw, hh) = if ux != 0.0 { (r * 0.28, r * 0.18) } else { (r * 0.18, r * 0.28) };
                        let kb = (kx - hw, ky - hh, kx + hw, ky + hh);
                        let dk = sd_round_rect(x, y, kb, r * 0.06);
                        if dk < 1.0 {
                            col = mix(col, key.at(x, y, dk, |x, y| sd_round_rect(x, y, kb, r * 0.06), view), cov(dk));
                        }
                        let (bx, by) = (acx + ux * r * 0.6, cy + uy * r * 0.6);
                        col = scale(col, 1.0 - 0.6 * soft(circle(x, y - 0.004 * s, bx, by, r * 0.24), 0.004 * s));
                        let db = circle(x, y, bx, by, r * 0.24);
                        if db < 1.0 {
                            col = mix(col, face.at(x, y, db, |x, y| circle(x, y, bx, by, r * 0.24), view), cov(db));
                        }
                    }
                    let (nx, ny) = (dcx - r * 0.1, cy + (bb.3 - bb.1) * 0.4);
                    if circle(x, y, nx, ny, r * 0.42) < 0.0 {
                        col = scale(col, 1.0 - 0.6 * smoothstep(-0.006 * s, 0.006 * s, circle(x, y - 0.003 * s, nx, ny, r * 0.42)));
                    }
                    let dn = circle(x, y, nx, ny, r * 0.32);
                    if dn < 1.0 {
                        col = mix(col, nub.at(x, y, dn, |x, y| circle(x, y, nx, ny, r * 0.32), view), cov(dn));
                    }
                }
                for i in (0..4).filter(|_| y > g.keys_y - 2.0 && y < g.keys_y + 0.012 * s + 2.0) {
                    let kx = g.cx - 0.15 * s + i as f32 * 0.1 * s;
                    let kb = (kx - 0.02 * s, g.keys_y, kx + 0.02 * s, g.keys_y + 0.01 * s);
                    let dk = sd_round_rect(x, y, kb, 0.004 * s);
                    if dk < 1.0 {
                        col = mix(col, key.at(x, y, dk, |x, y| sd_round_rect(x, y, kb, 0.004 * s), view), cov(dk));
                    }
                }
            }
            let dl = lens_sdf(x, y);
            if dl < 1.0 {
                col = mix(col, glass(hex(0x08080a), x, y, dl, lens_sdf, view, 0.05, 0.1), cov(dl));
            }
            Some((col, 1.0))
        });
        plan
    }
}

// --- DS (two screens stacked) -------------------------------------------------------------------------------

mod ds {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        lid: Box4,
        base: Box4,
        pub(super) top_glass: Box4,
        pub(super) bottom_glass: Box4,
        hinge: (f32, f32),
        speakers: Option<(f32, f32)>,
        controls: Option<(f32, f32, f32)>,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    /// The rows between the two screens that hold no picture, as a rectangle across the picture.
    pub(super) fn gap_rect(c: &Ctx) -> Option<Rect> {
        let gap = stacked_gap(c.game, c.px)?;
        // Whole rows inside the gap only: a row half on the top screen stays picture.
        let top = c.pic.1 + 192.0 * c.px;
        let (y0, y1) = (top.ceil(), (top + gap * c.px).floor());
        (y1 >= y0 + 1.0).then_some(Rect { x: c.game.x, y: y0 as u32, w: c.game.w, h: (y1 - y0) as u32 })
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let p = c.pic;
        let screen = 192.0 * c.px;
        let (seam0, seam1) = match gap_rect(c) {
            Some(r) => (r.y as f32, (r.y + r.h) as f32),
            None => (p.1 + screen, p.1 + screen),
        };
        let hinge = ((seam0 + seam1) / 2.0, ((seam1 - seam0) / 2.0).max(0.012 * s));
        let side = p.0.max(0.0);
        let half_w = (p.2 - p.0) / 2.0 + side * 0.95;
        let cx = (p.0 + p.2) / 2.0;
        let lid = (cx - half_w, p.1 - 0.06 * s, cx + half_w, hinge.0 - hinge.1 * 0.6);
        let base = (cx - half_w, hinge.0 + hinge.1 * 0.6, cx + half_w, p.3 + 0.06 * s);
        let gb = 0.018 * s;
        let top_glass = (p.0 - gb, p.1 - gb, p.2 + gb, seam0 + gb.min((seam1 - seam0).max(0.0) / 2.0 + 1.0));
        let bottom_glass = (p.0 - gb, seam1 - gb.min((seam1 - seam0).max(0.0) / 2.0 + 1.0), p.2 + gb, p.3 + gb);
        let show = side >= 0.15 * s;
        let r = (0.09 * s).min(side * 0.3);
        // The cheek beside the glass, where the name and the light go.
        let cheek = (side - gb).max(1.0);
        let text = if fitted(c.d.name, 0.04 * s, 0.04, cheek * 0.8) < 0.028 * s { c.d.short } else { c.d.name };
        let name = Label {
            text,
            x: cheek / 2.0,
            y: p.1 + screen * 0.82,
            size: fitted(text, 0.04 * s, 0.04, cheek * 0.8),
            track: 0.04,
            colour: [0.25, 0.26, 0.29],
            alpha: 0.9,
            align: Align::Centre,
        };
        let light = (cheek - (0.02 * s).min(cheek * 0.3), seam1 + (p.3 - seam1) * 0.12, 0.005 * s);
        Out {
            geo: Geo {
                lid,
                base,
                top_glass,
                bottom_glass,
                hinge,
                speakers: show.then_some((side * 0.5, p.1 + screen * 0.38)),
                controls: show.then_some((side * 0.5, seam1 + (p.3 - seam1) * 0.45, r)),
            },
            plan: Plan { labels: vec![name], light: (side >= 0.05 * s).then_some(light) },
        }
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view, w) = (c.s, c.view(), c.w);
        let (lid, base) = (g.lid, g.base);
        let rr = 0.04 * s;
        let lid_sdf = move |x: f32, y: f32| sd_round_rect(x, y, lid, rr);
        let base_sdf = move |x: f32, y: f32| sd_round_rect(x, y, base, rr);
        let (tg, bg) = (g.top_glass, g.bottom_glass);
        let shell = Plastic { rim: 0.4, sheen: 0.06, ..Plastic::new(hex(c.d.body), 0.02 * s) };
        let lid_shell = Plastic { base: scale(hex(c.d.body), 0.92), ..shell };
        let key = Plastic { rim: 0.6, ..Plastic::new(hex(c.d.accent), 0.01 * s) };
        canvas.paint(screen(c), c.game, move |x, y| {
            let mut col = backdrop(x, y, view, true);
            col = scale(col, 1.0 - 0.6 * soft(lid_sdf(x, y - 0.012 * s).min(base_sdf(x, y - 0.012 * s)), 0.03 * s));
            let dl = lid_sdf(x, y);
            if dl < 1.0 {
                col = mix(col, lid_shell.at(x, y, dl, lid_sdf, view), cov(dl));
                if let Some((sx, sy)) = g.speakers {
                    for side_x in [sx, w - sx] {
                        let (gx, gy) = (((x - side_x) / (0.012 * s)).round(), ((y - sy) / (0.012 * s)).round());
                        if gx.abs() <= 2.0 && gy.abs() <= 2.0 {
                            let dh = circle(x, y, side_x + gx * 0.012 * s, sy + gy * 0.012 * s, 0.0032 * s);
                            col = mix(col, scale(hex(c.d.body), 0.25), cov(dh));
                        }
                    }
                }
            }
            let db = base_sdf(x, y);
            if db < 1.0 {
                col = mix(col, shell.at(x, y, db, base_sdf, view), cov(db));
                if let Some((dcx, dcy, r)) = g.controls.filter(|&(dcx, dcy, r)| (y - dcy).abs() < r * 1.2 && (x < dcx + r * 1.2 || x > w - dcx - r * 1.2)) {
                    let arm = r * 0.28;
                    let cross = move |x: f32, y: f32| {
                        sd_round_rect(x, y, (dcx - r, dcy - arm, dcx + r, dcy + arm), arm * 0.3).min(sd_round_rect(x, y, (dcx - arm, dcy - r, dcx + arm, dcy + r), arm * 0.3))
                    };
                    let dc = cross(x, y);
                    if dc < 1.0 {
                        col = mix(col, key.at(x, y, dc, cross, view), cov(dc));
                    }
                    for (ux, uy) in [(1.0f32, 0.0f32), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
                        let (bx, by) = (w - dcx + ux * r * 0.6, dcy + uy * r * 0.6);
                        let d = circle(x, y, bx, by, r * 0.24);
                        if d < 1.0 {
                            col = mix(col, key.at(x, y, d, |x, y| circle(x, y, bx, by, r * 0.24), view), cov(d));
                        }
                    }
                }
            }
            for gl in [tg, bg] {
                let d = sd_round_rect(x, y, gl, 0.01 * s);
                if d < 1.0 {
                    col = mix(col, glass(hex(0x111216), x, y, d, |x, y| sd_round_rect(x, y, gl, 0.01 * s), view, 0.05, 0.12), cov(d));
                }
            }
            // The hinge beside the picture.
            let (hc, hr) = g.hinge;
            let dh = (y - hc).abs() - hr;
            if dh < 1.0 && (x < tg.0 || x > tg.2) && x > lid.0 + rr * 0.5 && x < lid.2 - rr * 0.5 {
                let t = ((y - hc) / hr).clamp(-1.0, 1.0);
                let cyl = scale(hex(c.d.body), 0.55 + 0.45 * (1.0 - t * t).sqrt() - 0.2 * t);
                col = mix(col, cyl, cov(dh));
            }
            Some((col, 1.0))
        });
        plan
    }

    /// The hinge across the gap between the screens (drawn after the picture, over rows that hold none).
    pub(super) fn paint_hinge(c: &Ctx, canvas: &mut Canvas, r: Rect) {
        let base = hex(c.d.body);
        let (y0, y1) = (r.y as f32, (r.y + r.h) as f32);
        let (hc, hr) = ((y0 + y1) / 2.0, ((y1 - y0) / 2.0).max(0.5));
        canvas.paint_over((r.x as f32, y0, (r.x + r.w) as f32, y1), move |_x, y| {
            let t = ((y - hc) / hr).clamp(-1.0, 1.0);
            Some((scale(base, 0.5 + 0.45 * (1.0 - t * t).sqrt() - 0.2 * t), 1.0))
        });
    }
}

// --- A home console on a TV ---------------------------------------------------------------------------------

mod tv {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        pub(super) tube: Box4,
        cabinet: Box4,
        strip: (f32, f32),
        grille_end: f32,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let (tube_b, strip) = (0.028 * s, 0.085 * s);
        let tube = grow(c.pic, [tube_b; 4]);
        let cabinet = (tube.0 - 0.07 * s, tube.1 - 0.06 * s, tube.2 + 0.07 * s, tube.3 + strip + 0.035 * s);
        let (sy0, sy1) = (tube.3 + 0.03 * s, tube.3 + strip - 0.005 * s);
        let slots = (((c.pic.2 - c.pic.0) * 0.32) / (0.012 * s)).floor();
        let grille_end = tube.0 + 0.01 * s + slots * 0.012 * s;
        let light_x = tube.2 - 0.235 * s;
        let room = (light_x - 0.02 * s - grille_end).max(1.0);
        let size = fitted(c.d.name, 0.04 * s, 0.18, room);
        // A long name that would get small takes the short one.
        let (text, size) = if size < 0.026 * s { (c.d.short, fitted(c.d.short, 0.04 * s, 0.18, room)) } else { (c.d.name, size) };
        let name = Label {
            text,
            x: (grille_end + light_x - 0.015 * s) / 2.0,
            y: (sy0 + sy1) / 2.0,
            size,
            track: 0.18,
            colour: [0.80, 0.78, 0.75],
            alpha: 0.85,
            align: Align::Centre,
        };
        Out {
            geo: Geo { tube, cabinet, strip: (sy0, sy1), grille_end },
            plan: Plan { labels: vec![name], light: Some((light_x, (sy0 + sy1) / 2.0, 0.005 * s)) },
        }
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view, w) = (c.s, c.view(), c.w);
        let cab = g.cabinet;
        let cab_sdf = move |x: f32, y: f32| sd_round_rect(x, y, cab, 0.03 * s);
        let t = g.tube;
        let slope = grow(t, [0.018 * s; 4]);
        let slope_sdf = move |x: f32, y: f32| sd_round_rect(x, y, slope, 0.06 * s);
        let (tcx, tcy, ta, tb) = ((t.0 + t.2) / 2.0, (t.1 + t.3) / 2.0, (t.2 - t.0) / 2.0, (t.3 - t.1) / 2.0);
        let tube_sdf = move |x: f32, y: f32| superellipse(x, y, tcx, tcy, ta, tb, 7.0);
        let cabinet = Plastic { rim: 0.4, sheen: 0.04, grain: 0.02, ..Plastic::new(hex(0x3a3836), 0.012 * s) };
        let button = Plastic { rim: 0.5, ..Plastic::new(hex(0x56524e), 0.006 * s) };
        let shelf = Plastic { rim: 0.3, grain: 0.08, ..Plastic::new(hex(0x5a3f2c), 4.0) };
        let (sy0, sy1) = g.strip;
        let grille_end = g.grille_end;
        canvas.paint(screen(c), c.game, move |x, y| {
            let mut col = backdrop(x, y, view, false);
            let shelf_box = (-10.0, cab.3 - 0.004 * s, w + 10.0, cab.3 + 0.06 * s);
            let dsh = sd_round_rect(x, y, shelf_box, 2.0);
            if dsh < 1.0 {
                col = mix(col, shelf.at(x, y, dsh, |x, y| sd_round_rect(x, y, shelf_box, 2.0), view), cov(dsh));
            }
            col = scale(col, 1.0 - 0.7 * soft(cab_sdf(x, y - 0.004 * s), 0.02 * s));
            let d = cab_sdf(x, y);
            if d < 1.0 {
                col = mix(col, cabinet.at(x, y, d, cab_sdf, view), cov(d));
                if y > sy0 && y < sy1 && x > t.0 + 0.01 * s && x < grille_end {
                    let k = ((x - t.0 - 0.01 * s) / (0.012 * s)).fract();
                    if k < 0.42 && y > sy0 + 0.012 * s && y < sy1 - 0.012 * s {
                        col = mix(col, hex(0x0e0d0c), 0.85);
                    }
                }
                for i in (0..3).filter(|_| y > sy0 && y < sy1) {
                    let bx = t.2 - 0.05 * s - i as f32 * 0.06 * s;
                    let my = (sy0 + sy1) / 2.0;
                    let bb = (bx - 0.022 * s, my - 0.012 * s, bx + 0.022 * s, my + 0.012 * s);
                    col = scale(col, 1.0 - 0.5 * soft(sd_round_rect(x, y - 0.003 * s, bb, 0.006 * s), 0.003 * s));
                    let db = sd_round_rect(x, y, bb, 0.006 * s);
                    if db < 1.0 {
                        col = mix(col, button.at(x, y, db, |x, y| sd_round_rect(x, y, bb, 0.006 * s), view), cov(db));
                    }
                }
            }
            let dsl = slope_sdf(x, y);
            if dsl < 1.0 {
                let lit = if dsl > -0.018 * s { (1.0 + dsl / (0.018 * s)).clamp(0.0, 1.0) * normal(slope_sdf, x, y).1 * 0.16 } else { 0.0 };
                let sc = hex(0x1d1c1b);
                col = mix(col, [sc[0] + lit, sc[1] + lit, sc[2] + lit], cov(dsl));
            }
            let dt = tube_sdf(x, y);
            if dt < 1.0 {
                col = mix(col, glass(hex(0x141716), x, y, dt, tube_sdf, view, 0.05, 0.05), cov(dt));
            }
            Some((col, 1.0))
        });
        plan
    }
}

// --- Picture first ------------------------------------------------------------------------------------------

mod first {
    use super::*;

    #[derive(Clone, Copy)]
    pub(super) struct Geo {
        /// Ports and switches along the bottom strip (home consoles): their row's centre and size.
        ports: Option<(f32, f32)>,
        /// A slot or lid seam along the top strip (home consoles).
        slot: Option<(f32, f32)>,
    }

    pub(super) struct Out {
        pub geo: Geo,
        pub plan: Plan,
    }

    /// The strips beside the picture: [left, right, top, bottom] widths.
    fn strips(c: &Ctx) -> [f32; 4] {
        let p = c.pic;
        [p.0, c.w - p.2, p.1, c.h - p.3]
    }

    pub(super) fn geo(c: &Ctx) -> Out {
        let s = c.s;
        let [l, r, t, b] = strips(c);
        let home = c.d.kind == Kind::Tv;
        let p = c.pic;
        let light_r = 0.006 * s;
        // Dark or light letters, whichever stands out more from the body.
        let (dark, bright) = ([0.16, 0.17, 0.22], [0.92, 0.92, 0.94]);
        let body_lum = lum(hex(c.d.body));
        let colour = if contrast(lum(dark), body_lum) > contrast(lum(bright), body_lum) { dark } else { bright };
        // The name, as large as its strip allows (the short name where the long one would get small); None where even
        // that would be too small to read.
        let name = |cx: f32, cy: f32, room_w: f32, room_h: f32| {
            let size = (room_h * 0.42).min(0.04 * s);
            let text = if fitted(c.d.name, size, 0.14, room_w) >= size * 0.8 { c.d.name } else { c.d.short };
            let size = fitted(text, size, 0.14, room_w);
            (size >= 9.0 && size >= 0.018 * s).then_some(Label { text, x: cx, y: cy, size, track: 0.14, colour, alpha: 0.9, align: Align::Centre })
        };
        let mut labels = Vec::new();
        let mut light = None;
        // The name goes where there is most room: the strip below, else the one above, else the wider side.
        let mid = (p.0 + p.2) / 2.0;
        let below = (b >= 0.045 * s).then(|| name(mid, p.3 + b * 0.5, (p.2 - p.0) * if home { 0.4 } else { 0.6 }, b)).flatten();
        if let Some(n) = below {
            labels.push(n);
            if b >= 0.05 * s {
                let (lx, cy) = (p.0 + (p.2 - p.0) * 0.06 + light_r, n.y);
                let power = Label { text: "POWER", x: lx + light_r * 2.5, y: cy, size: 0.018 * s, track: 0.12, colour, alpha: 0.7, align: Align::Left };
                // The light and its label only where they stay clear of the name.
                if lx + light_r * 2.0 < n.bounds().0 {
                    light = Some((lx, cy, light_r));
                    // The label only where it is big enough to read; the light alone otherwise.
                    if power.size >= 12.0 && b >= 0.08 * s && !home && power.bounds().2 + 0.01 * s < n.bounds().0 {
                        labels.push(power);
                    }
                }
            }
        } else if let Some(n) = (t >= 0.045 * s).then(|| name(mid, t * 0.5, (p.2 - p.0) * 0.6, t)).flatten() {
            labels.push(n);
        } else if l.max(r) >= 0.09 * s {
            let (cx, room) = if l >= r { (l / 2.0, l * 0.85) } else { (c.w - r / 2.0, r * 0.85) };
            if let Some(n) = name(cx, c.h * 0.88, room, 0.12 * s) {
                labels.push(n);
                light = Some((cx, c.h * 0.8, light_r));
            }
        }
        let ports = (home && b >= 0.06 * s).then_some((p.3 + b * 0.5, (b * 0.5).min(0.07 * s)));
        let slot = (home && t >= 0.05 * s).then_some((t * 0.5, (t * 0.35).min(0.04 * s)));
        Out { geo: Geo { ports, slot }, plan: Plan { labels, light } }
    }

    /// Relative luminance (sRGB to linear).
    fn lum(c: Rgb) -> f32 {
        let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    pub(super) fn paint(c: &Ctx, canvas: &mut Canvas) -> Plan {
        let Out { geo: g, plan } = geo(c);
        let (s, view, p) = (c.s, c.view(), c.pic);
        let base = hex(c.d.body);
        let accent = hex(c.d.accent);
        let home = c.d.kind == Kind::Tv;
        let body = Plastic { rim: 0.0, sheen: 0.03, grain: 0.025, ..Plastic::new(base, 1.0) };
        let (w, h) = (c.w, c.h);
        let opening = move |x: f32, y: f32| -sd_round_rect(x, y, (p.0, p.1, p.2, p.3), 1.0);
        let ports = g.ports;
        let slot = g.slot;
        let disc = c.d.disc;
        let lit_plate = Plastic { rim: 0.5, ..Plastic::new(scale(base, 0.82), 0.004 * s) };
        canvas.paint((0.0, 0.0, w, h), c.game, move |x, y| {
            let mut col = body.at(x, y, -100.0, |_, _| 0.0, view);
            // The opening round the picture: a dark gap, then a fine lit edge.
            let away = -opening(x, y);
            let gap = (0.004 * s).max(2.0);
            if away < gap + 3.0 {
                let lit = smoothstep(gap, gap + 1.0, away) * (1.0 - smoothstep(gap + 1.5, gap + 3.0, away));
                col = scale(col, 1.0 + 0.18 * lit);
                col = mix(col, scale(base, 0.15), 1.0 - smoothstep(gap - 1.0, gap, away));
            }
            if home {
                if let Some((sy, sh)) = slot.filter(|&(sy, sh)| (y - sy).abs() < sh) {
                    // A slot (or the seam of a lid) across the top strip, with vents beside it.
                    let half = (p.2 - p.0) * 0.22;
                    let cx = (p.0 + p.2) / 2.0;
                    if disc {
                        // The lid's seam: a fine dark line with a lit edge under it, and the lid's open button.
                        let seam = sd_round_rect(x, y, (cx - half * 1.4, sy - 1.0, cx + half * 1.4, sy + 1.0), 1.0);
                        col = mix(col, scale(base, 0.45), cov(seam));
                        let lit = sd_round_rect(x, y, (cx - half * 1.4, sy + 1.5, cx + half * 1.4, sy + 2.5), 0.5);
                        col = mix(col, scale(base, 1.15), cov(lit) * 0.6);
                        let (bx, br) = (cx + half * 1.6, sh * 0.3);
                        let db = circle(x, y, bx, sy, br);
                        if db < 1.0 {
                            col = mix(col, lit_plate.at(x, y, db, |x, y| circle(x, y, bx, sy, br), view), cov(db));
                        }
                    } else {
                        let sb = (cx - half, sy - sh * 0.35, cx + half, sy + sh * 0.35);
                        let ds = sd_round_rect(x, y, sb, sh * 0.2);
                        if ds < 1.0 {
                            col = mix(col, scale(base, 0.35), cov(ds));
                        }
                    }
                    for side in [-1.0f32, 1.0].into_iter().filter(|_| !disc) {
                        for i in 0..5 {
                            let vx = cx + side * (half + 0.03 * s + i as f32 * 0.018 * s);
                            let vb = (vx - 0.003 * s, sy - sh * 0.4, vx + 0.003 * s, sy + sh * 0.4);
                            col = mix(col, scale(base, 0.55), cov(sd_round_rect(x, y, vb, 0.003 * s)) * 0.8);
                        }
                    }
                }
                // Wide side pillars (a 4:3 console on a wide screen): a column of vents high up in each.
                let side_w = if x < p.0 { p.0 } else if x > p.2 { w - p.2 } else { 0.0 };
                if side_w >= 0.09 * s && y > h * 0.12 && y < h * 0.5 {
                    let cx = if x < p.0 { p.0 / 2.0 } else { (p.2 + w) / 2.0 };
                    let pitch = 0.022 * s;
                    let row = ((y - h * 0.12) / pitch).floor();
                    let vy = h * 0.12 + row * pitch + pitch * 0.5;
                    let vb = (cx - side_w * 0.28, vy - 0.003 * s, cx + side_w * 0.28, vy + 0.003 * s);
                    col = mix(col, scale(base, 0.55), cov(sd_round_rect(x, y, vb, 0.003 * s)) * 0.8);
                }
                if let Some((py, ph)) = ports.filter(|&(py, ph)| (y - py).abs() < ph) {
                    // Two controller ports on one side, a power and a reset switch on the other.
                    for i in 0..2 {
                        let pxc = p.0 + (p.2 - p.0) * (0.72 + i as f32 * 0.12);
                        let pb = (pxc - ph * 0.55, py - ph * 0.32, pxc + ph * 0.55, py + ph * 0.32);
                        let dpo = sd_round_rect(x, y, pb, ph * 0.12);
                        if dpo < 1.0 {
                            col = mix(col, lit_plate.at(x, y, dpo, |x, y| sd_round_rect(x, y, pb, ph * 0.12), view), cov(dpo));
                            let pins = sd_round_rect(x, y, grow(pb, [-ph * 0.14; 4]), ph * 0.06);
                            col = mix(col, scale(base, 0.3), cov(pins));
                        }
                    }
                    for i in 0..2 {
                        let sx = p.0 + (p.2 - p.0) * (0.2 + i as f32 * 0.07);
                        let sb = (sx - ph * 0.25, py - ph * 0.22, sx + ph * 0.25, py + ph * 0.22);
                        let dsw = sd_round_rect(x, y, sb, ph * 0.08);
                        if dsw < 1.0 {
                            col = mix(col, lit_plate.at(x, y, dsw, |x, y| sd_round_rect(x, y, sb, ph * 0.08), view), cov(dsw));
                            let knob = sd_round_rect(x, y, grow(sb, [-ph * 0.06; 4]), ph * 0.05);
                            col = mix(col, accent, cov(knob));
                        }
                    }
                }
            }
            Some((col, 1.0))
        });
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The six screens pocket-ui runs on.
    pub(crate) const SCREENS: [(u32, u32); 6] = [(640, 480), (720, 720), (1024, 768), (1280, 720), (1920, 1080), (1240, 1080)];

    /// (system, frame width and height, display aspect) for every design.
    pub(crate) const GAMES: [(&str, u32, u32, f32); 9] = [
        ("gba", 240, 160, 1.5),
        ("gb", 160, 144, 160.0 / 144.0),
        ("gbc", 160, 144, 160.0 / 144.0),
        ("psp", 480, 272, 480.0 / 272.0),
        ("nds", 256, 384, 256.0 / 384.0),
        ("gamegear", 160, 144, 160.0 / 144.0),
        ("snes", 256, 224, 4.0 / 3.0),
        ("nes", 256, 240, 4.0 / 3.0),
        ("megadrive", 320, 224, 4.0 / 3.0),
    ];

    fn inside(a: Box4, b: Box4) -> bool {
        a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3
    }

    fn overlaps(a: Box4, b: Box4) -> bool {
        a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
    }

    fn cases() -> Vec<(Design, u32, u32, Rect, f32)> {
        let mut v = Vec::new();
        for (system, sw, sh, aspect) in GAMES {
            for (w, h) in SCREENS {
                for variant in [Variant::Console, Variant::PictureFirst] {
                    for gb in [GbModel::Auto, GbModel::Pocket] {
                        let d = design(variant, system, gb);
                        let r = match variant {
                            Variant::Console => console_rect(d, Scaling::Native, w, h, sw, sh, aspect),
                            Variant::PictureFirst => crate::video::dest_rect(Scaling::Aspect, w, h, sw, sh, aspect),
                        };
                        v.push((d, w, h, r, r.h as f32 / sh as f32));
                    }
                }
            }
        }
        v
    }

    #[test]
    fn every_name_and_label_stays_on_the_screen_and_off_the_picture() {
        for (d, w, h, r, px) in cases() {
            let p = plan(d, w, h, r, px);
            if d.variant == Variant::Console {
                assert!(!p.labels.is_empty(), "{d:?} on {w}x{h}: the Console frame always prints the name");
            }
            for l in &p.labels {
                let b = l.bounds();
                assert!(inside(b, (0.0, 0.0, w as f32, h as f32)), "{d:?} on {w}x{h}: {:?} at {b:?} is cut off by the screen edge", l.text);
                assert!(!overlaps(b, hole(r)), "{d:?} on {w}x{h}: {:?} at {b:?} touches the picture {r:?}", l.text);
                assert!(l.size >= 9.0, "{d:?} on {w}x{h}: {:?} is too small to read ({} px)", l.text, l.size);
            }
            if let Some((x, y, rad)) = p.light {
                let b = (x - rad, y - rad, x + rad, y + rad);
                assert!(inside(b, (0.0, 0.0, w as f32, h as f32)) && !overlaps(b, hole(r)), "{d:?} on {w}x{h}: the light at {b:?}");
            }
        }
    }

    #[test]
    fn the_console_frame_never_draws_on_the_picture_and_fills_the_screen() {
        for (system, sw, sh, aspect) in [GAMES[0], GAMES[1], GAMES[3], GAMES[4], GAMES[6]] {
            for (w, h) in [(640, 480), (720, 720)] {
                let d = design(Variant::Console, system, GbModel::Auto);
                let r = console_rect(d, Scaling::Native, w, h, sw, sh, aspect);
                let b = generate(d, w, h, r, r.h as f32 / sh as f32).expect("a frame");
                let inlay = b.inlay;
                for y in 0..h {
                    for x in 0..w {
                        let a = b.rgba[((y * w + x) * 4 + 3) as usize];
                        let on_pic = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
                        let in_inlay = inlay.is_some_and(|i| x >= i.x && x < i.x + i.w && y >= i.y && y < i.y + i.h);
                        if on_pic && !in_inlay {
                            assert_eq!(a, 0, "{system} {w}x{h}: frame pixel at ({x}, {y}) on the picture");
                        } else if !on_pic {
                            assert_eq!(a, 255, "{system} {w}x{h}: ({x}, {y}) left black");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_console_window_takes_whole_steps_only_where_they_fill_it() {
        let rect = |system: &str, (w, h): (u32, u32), sw: u32, sh: u32, a: f32| {
            let r = console_rect(design(Variant::Console, system, GbModel::Auto), Scaling::Native, w, h, sw, sh, a);
            (r.x, r.y, r.w, r.h)
        };
        // A GBA at 2x fills the 4:3 window; on the square one 2x would leave a quarter empty, so it is as big as fits.
        assert_eq!(rect("gba", (640, 480), 240, 160, 1.5), (80, 64, 480, 320));
        let sq = rect("gba", (720, 720), 240, 160, 1.5);
        assert!(sq.2 > 560 && sq.2 % 240 != 0, "GBA on 720x720: {sq:?}");
        // On 1080 lines a GBA is 5x and a Game Boy 5x, whole steps (6x would run the Game Boy's glass off the screen).
        assert_eq!(rect("gba", (1920, 1080), 240, 160, 1.5).3, 800);
        assert_eq!(rect("gb", (1920, 1080), 160, 144, 160.0 / 144.0).3, 720);
        // Aspect always takes the largest picture the window holds; the picture never leaves the screen.
        for (w, h) in SCREENS {
            for (system, sw, sh, a) in GAMES {
                let d = design(Variant::Console, system, GbModel::Auto);
                for scaling in [Scaling::Native, Scaling::IntegerSmaller, Scaling::Aspect] {
                    let r = console_rect(d, scaling, w, h, sw, sh, a);
                    assert!(r.x + r.w <= w && r.y + r.h <= h && r.w > 0 && r.h > 0, "{system} {w}x{h} {scaling:?}: {r:?}");
                }
            }
        }
    }

    /// Only the body round the glass may run off the screen: the glass (lens, each DS screen's glass, the TV's tube with its
    /// sloped bezel) always shows whole, on every screen and at every scaling (a Game Boy at 4x on a 720-line screen ran
    /// the top of its glass off it).
    #[test]
    fn the_console_glass_stays_on_every_screen() {
        for (system, sw, sh, aspect) in GAMES {
            for (w, h) in SCREENS {
                for scaling in [Scaling::Native, Scaling::IntegerSmaller, Scaling::Aspect] {
                    let d = design(Variant::Console, system, GbModel::Auto);
                    let r = console_rect(d, scaling, w, h, sw, sh, aspect);
                    for g in glass_boxes(d, w, h, r, r.h as f32 / sh as f32) {
                        assert!(inside(g, (-0.5, -0.5, w as f32 + 0.5, h as f32 + 0.5)), "{system} {w}x{h} {scaling:?}: glass {g:?} leaves the screen (picture {r:?})");
                    }
                }
            }
        }
    }

    #[test]
    fn the_ds_hinge_covers_only_whole_rows_of_the_gap() {
        // Two screens with a 64-line gap between them, at a scale that is not whole.
        let d = design(Variant::Console, "nds", GbModel::Auto);
        let r = console_rect(d, Scaling::Aspect, 640, 480, 256, 448, 256.0 / 448.0);
        let px = r.h as f32 / 448.0;
        assert!(px.fract() > 0.01, "{px}");
        let g = ds::gap_rect(&ctx(d, 640, 480, r, px)).expect("a gap");
        let top_end = r.y as f32 + 192.0 * px;
        let bottom_start = top_end + 64.0 * px;
        assert!(g.y as f32 >= top_end && (g.y + g.h) as f32 <= bottom_start, "{g:?} outside {top_end}..{bottom_start}");
    }

    #[test]
    fn picture_first_puts_the_name_beside_a_narrow_picture() {
        // Too narrow for the name below or above it: it goes in a side strip.
        let r = Rect { x: 318, y: 40, w: 4, h: 400 };
        let p = plan(design(Variant::PictureFirst, "snes", GbModel::Auto), 640, 480, r, 4.0);
        let l = p.labels.first().expect("the name");
        assert!(l.bounds().2 <= 318.0 || l.bounds().0 >= 322.0, "{:?}", l.bounds());
    }

    #[test]
    fn designs_by_console() {
        let k = |s: &str| design(Variant::Console, s, GbModel::Auto).kind;
        assert_eq!(k("gba"), Kind::Gba);
        assert_eq!(k("gb"), Kind::GameBoy(GbModel::Dmg));
        assert_eq!(k("gbc"), Kind::GameBoy(GbModel::Color));
        assert_eq!(design(Variant::Console, "gbc", GbModel::Pocket).kind, Kind::GameBoy(GbModel::Pocket));
        assert_eq!(k("psp"), Kind::Psp);
        assert_eq!(k("nds"), Kind::Ds);
        assert_eq!(k("gamegear"), Kind::Handheld);
        assert_eq!(k("snes"), Kind::Tv);
        assert_eq!(k("somethingnew"), Kind::Tv);
        assert_eq!(design(Variant::Console, "snes", GbModel::Auto).name, "SUPER NINTENDO");
        for (_, name, short, ..) in HOME {
            assert!(!name.is_empty() && !short.is_empty());
        }
    }

    /// Drawing time on this machine, for a budget check on a handheld (`bezel: prepared in` in pocket-core's log there).
    #[test]
    #[ignore]
    fn timing_frames_v2_draw_time() {
        for (system, sw, sh, aspect) in GAMES {
            for (w, h) in SCREENS {
                for variant in [Variant::Console, Variant::PictureFirst] {
                    let d = design(variant, system, GbModel::Auto);
                    let r = match variant {
                        Variant::Console => console_rect(d, Scaling::Native, w, h, sw, sh, aspect),
                        Variant::PictureFirst => crate::video::dest_rect(Scaling::Aspect, w, h, sw, sh, aspect),
                    };
                    let t = std::time::Instant::now();
                    let _ = generate(d, w, h, r, r.h as f32 / sh as f32);
                    let ms = t.elapsed().as_secs_f32() * 1000.0;
                    println!("{system} {variant:?} {w}x{h}: {ms:.1} ms");
                    assert!(ms < 2000.0, "{system} {variant:?} {w}x{h}: {ms:.0} ms");
                }
            }
        }
    }
}
