//! Settings → Look → Style → **Retro**: a skin over every page in the manner of a 90s/2000s handheld's menus
//! (docs/RETRO-STYLE.md). It is the fourth value of the Style row (`font_style::FontStyle::Retro`, settings.json
//! `"font": "retro"`); the looks (Shelf, Cabinet, Easy, Kids, …), the box art and Continue stay as they are. What it
//! changes, all from here:
//! - the colours: the same sixteen unified themes as Barlow (`palette::Colours`: Cocoa, Pea, OLED Black, Indigo Cube,
//!   Grey Brick, Green X, Blue Station, the soft colour themes Rose, Berry, Lagoon, Honey and the five rooms 80s, 90s,
//!   2000s, Firefly, Night Express), each dark and light with a Retro selection bar (`scheme`); switching Style keeps the active theme.
//!   A room paints its wall in Retro's chunkier pixels (`wall_block`);
//! - the type: Departure Mono or Pixelify Sans for titles and body text (`font_style`);
//! - the chrome: panels, sheets, pills and the hint bar as chunky pixel windows with notched corners and an inner line
//!   (`frame`), the selection as a bevelled bar with a pixel cursor (`bar`), key caps as notched blocks (`cap`);
//! - the Settings categories and the pause menu's rows get small colour icons made with PixelLab (`Icon`,
//!   `assets/ui-art/retro/`);
//! - the menu sounds: short synthesized blips (`ui_sound`).
//!
//! Painters ask `on()`: one atomic load. `POCKETUI_RETRO=cocoa|pea` turns it on for the snapshots (`from_env`).

use std::sync::OnceLock;

use crate::gfx::{mix, Canvas};
use crate::palette::{pal, Scheme};
use crate::system_art::{decode, Sprite};

/// True while the Retro style is in use (Settings → Look → Style → Retro).
pub fn on() -> bool {
    crate::font_style::get() == crate::font_style::FontStyle::Retro
}

/// Retro and Barlow share the exact same 16 themes (`palette::Colours`); switching Style keeps the active theme,
/// while Retro paints each with its pixel chrome and its own selection bar (`scheme`).
pub type Colours = crate::palette::Colours;

/// The Retro style's `Scheme` for each of the sixteen unified themes.
pub fn scheme(c: Colours) -> &'static Scheme {
    match c {
        Colours::Cocoa => &COCOA,
        Colours::Pea => &PEA,
        Colours::OledBlack => &OLED_BLACK,
        Colours::IndigoCube => &INDIGO_CUBE,
        Colours::GreyBrick => &GREY_BRICK,
        Colours::GreenX => &GREEN_X,
        Colours::BlueStation => &BLUE_STATION,
        Colours::Rose => &ROSE,
        Colours::Berry => &BERRY,
        Colours::Lagoon => &LAGOON,
        Colours::Honey => &HONEY,
        Colours::Eighties => &EIGHTIES,
        Colours::Nineties => &NINETIES,
        Colours::TwoThousands => &TWO_THOUSANDS,
        Colours::Firefly => &crate::palette::FIREFLY,
        Colours::NightExpress => &crate::palette::NIGHT_EXPRESS,
    }
}

/// The size of an era room's wall blocks (`era_room::wall`'s `k`) in canvas pixels: 2, and Retro's frame pixel (`U`)
/// while Retro is on, so the room's dither steps as coarsely as the windows' pixels in front of it.
pub fn wall_block() -> i32 {
    if on() { U } else { 2 }
}

/// `POCKETUI_RETRO=cocoa|pea|oled-black|indigo-cube|grey-brick|green-x|blue-station|eighties|nineties|two-thousands|firefly|night-express`
/// (or `on`): turns Retro on with that theme (`on` keeps `POCKETUI_COLOURS` when set, else Cocoa);
/// `off` turns it off. `Some(None)` is off, `None` no override.
pub fn from_env() -> Option<Option<Colours>> {
    let v = std::env::var("POCKETUI_RETRO").ok()?;
    match v.trim().to_ascii_lowercase().as_str() {
        "off" | "0" => Some(None),
        "1" | "on" => Some(Some(crate::palette::Colours::from_env().unwrap_or(Colours::Cocoa))),
        other => serde_json::from_str(&format!("\"{other}\"")).ok().map(Some),
    }
}

/// Sets the active unified theme (shared with Barlow, `palette::set_colours`).
pub fn set_colours(c: Colours) {
    crate::palette::set_colours(c);
}

/// The active unified theme (shared with Barlow, `palette::colours`).
pub fn colours() -> Colours {
    crate::palette::colours()
}

/// One pixel of the frames, in screen pixels: 4 on the Mini V2's 1240x1080 and on the small screens painted at
/// 1280x960 (2 real pixels on 640x480).
pub const U: i32 = 4;

/// A rectangle with its four corner pixels (`U`) cut off: the notched corner of pixel-art windows. Too small for a
/// notch (a thin bar, a dot under five frame pixels), it stays square.
pub fn notched(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32) {
    notched_at(c, x, y, w, h, color, U);
}

/// `notched` with frame pixels `u` screen pixels wide.
fn notched_at(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32, u: i32) {
    if w < 5 * u || h < 5 * u {
        c.rect(x, y, w, h, color);
        return;
    }
    c.rect(x + u, y, w - 2 * u, h, color);
    c.rect(x, y + u, u, h - 2 * u, color);
    c.rect(x + w - u, y + u, u, h - 2 * u, color);
}

/// The frame's line colour: the page's text, a little sunk into the panel.
pub fn line() -> u32 {
    frame_line(pal())
}

pub(crate) fn frame_line(p: Palette) -> u32 {
    mix(p.chalk, p.pill, 74)
}

/// A pixel window at (x, y), `w` x `h`, filled with `fill`: a one-pixel shadow down and right, a notched rim and,
/// on tall windows, an inset rule and faint scanlines. Short bars leave clear space around the keys and clock.
pub fn frame(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, fill: u32) {
    frame_at(c, x, y, w, h, fill, U);
}

/// `frame` with frame pixels `u` screen pixels wide: pocket-core paints its notes in the panel's own pixels, where a
/// 640x480 screen wants half of `U` to look as pocket-ui's frames do there (`overlay::paint_pill_on`).
pub fn frame_at(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, fill: u32, u: i32) {
    let p = pal();
    let rim = frame_line(p);
    let shadow = if p.is_light() { mix(p.void, p.chalk, 74) } else { mix(p.void, 0, 164) };
    notched_at(c, x + u, y + u, w, h, shadow, u);
    notched_at(c, x, y, w, h, rim, u);
    notched_at(c, x + u, y + u, w - 2 * u, h - 2 * u, fill, u);
    if w < 7 * u || h < 7 * u {
        return;
    }
    // Light from the top left. Keep the two tones inside the outline, even at half size.
    let shade = mix(rim, fill, if p.is_light() { 48 } else { 64 });
    let (left, top) = if p.is_light() { (x, y) } else { (x + w - u, y + h - u) };
    c.rect(x + u, top, w - 2 * u, u, shade);
    c.rect(left, y + u, u, h - 2 * u, shade);
    if h <= 24 * u {
        return;
    }
    let (t, i) = ((u / 2).max(1), 2 * u);
    let inner = mix(fill, rim, 72);
    c.frame(x + i, y + i, w - 2 * i, h - 2 * i, t, inner);
    // Keep the stripes on the background side of the text contrast.
    let scan = mix(fill, if p.is_light() { 0xffffff } else { 0 }, 14);
    let mut yy = y + i + t + u;
    while yy + t <= y + h - i - t {
        c.rect(x + i + t, yy, w - 2 * (i + t), t, scan);
        yy += 2 * u;
    }
}

/// How far inside a `frame_at` with pixels `u` wide its inner line ends: text keeps its padding from there.
pub fn frame_inset(u: i32) -> i32 {
    2 * u + (u / 2).max(1)
}

/// For the text checks (`text::boxes`, the text-size test's Retro runs): the lines of a `frame` at (x, y), `w` x `h`,
/// are areas no text may run into, as a hint bar is ("‹frame›"). The pause menu's windows say so: names ran through
/// the rows' window and under the preview window while the record saw only the screen's edges (Retro clip, 06.11.2026).
pub fn frame_lines_are_no_text(c: &Canvas, x: i32, y: i32, w: i32, h: i32) {
    if !crate::text::boxes::on() {
        return;
    }
    let t = frame_inset(U);
    for r in [(x, y, w, t), (x, y + h - t, w, t), (x, y + t, t, h - 2 * t), (x + w - t, y + t, t, h - 2 * t)] {
        crate::text::boxes::area(c, r, "‹frame›");
    }
}

/// The selection: a bevelled bar in `pal().select` with notched corners, a lighter top and a darker bottom pixel row, and
/// a pixel cursor (a triangle pointing right) in `pal().ink` near its left end.
pub fn bar(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    bar_in(c, x, y, w, h, pal().select, pal().ink);
}

/// `bar` in `color` with its cursor in `ink`.
pub fn bar_in(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32, ink: u32) {
    plain_bar(c, x, y, w, h, color);
    if h >= 7 * U && w >= 12 * U {
        cursor(c, x + 2 * U + 2, y + h / 2, ink);
    }
}

/// The bar without its cursor: for lists whose names start close to the bar's end (Split, Minimal, the sheets).
pub fn plain_bar(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32) {
    raised(c, (x, y, w, h), color, U, 78, 62);
}

/// Light along the top and left of a notched face, a deeper lip underneath.
/// A key takes the thinner highlight so its letter keeps the full face colour.
fn raised(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), color: u32, t: i32, light: u32, shade: u32) {
    notched(c, x, y, w, h, color);
    if w < 5 * U || h < 5 * U {
        return;
    }
    let hi = mix(color, 0xffffff, light);
    let lo = mix(color, 0, shade);
    c.rect(x + U, y, w - 2 * U, t, hi);
    c.rect(x, y + U, t, h - 2 * U, hi);
    c.rect(x + w - U, y + U, U, h - 2 * U, lo);
    c.rect(x + U, y + h - U, w - 2 * U, U, lo);
}

/// A round button (Easy's and Kids' arrows, their A): smooth in Clean, a chunky circle of frame pixels in Retro.
pub fn disc(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32) {
    if !on() {
        c.disc(cx, cy, r, color);
        return;
    }
    let steps = (r / U).max(1);
    for k in -steps..steps {
        // The row's middle, one frame pixel high, and the circle's half width there in whole frame pixels.
        let dy = (k * U + U / 2) as f32;
        let half = ((r * r) as f32 - dy * dy).max(0.0).sqrt();
        let half = ((half / U as f32).round() as i32) * U;
        c.rect(cx - half, cy + k * U, 2 * half, U, color);
    }
}

/// A pill of the interface (a toast, a chip, a progress bar, a tile): rounded with radius `r` in Clean, notched in Retro.
pub fn pill(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32) {
    if on() {
        notched(c, x, y, w, h, color);
    } else {
        c.round_rect(x, y, w, h, r, color);
    }
}

/// A selected row or tile in `color`: rounded in Clean, `plain_bar` in Retro (no cursor: the callers' names start
/// close to its end).
pub fn select(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32) {
    crate::nav_probe::focus(c, (x, y, w, h));
    if on() {
        plain_bar(c, x, y, w, h, color);
    } else {
        c.round_rect(x, y, w, h, r, color);
    }
}

/// A panel or card over the page or a game (quick settings, the switcher, the OSD, a note over the game): rounded in
/// Clean, a pixel window (`frame`) in Retro.
pub fn window(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, fill: u32) {
    if on() {
        frame(c, x, y, w, h, fill);
    } else {
        c.round_rect(x, y, w, h, r, fill);
    }
}

/// The cursor: a triangle five frame pixels high, its left edge at `x`, its middle on `mid`.
pub fn cursor(c: &mut Canvas, x: i32, mid: i32, color: u32) {
    for k in 0..3 {
        let half = 2 - k;
        c.rect(x + k * U, mid - U / 2 - half * U, U, (2 * half + 1) * U, color);
    }
}

/// A key cap: a notched block in `bg`.
pub fn cap(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, bg: u32) {
    raised(c, (x, y, w, h), bg, U / 2, 48, 90);
}

/// How Retro paints digits (times, percentages, slot numbers, play time). Pixelify's own digits read badly even
/// crisp: "8" like "S", "5" like "S", "0" like "O" (Retro clip, 06.11.2026). Three ways to choose from
/// (`POCKETUI_RETRO_DIGITS=lcd|pixelify|plain` for the snapshots); `Lcd` until he does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Digits {
    /// Pixelify's own digits, on its pixel grid.
    Pixelify,
    /// A 5x7 set in the manner of an LCD's character set (`LCD`): slashed 0, a flat-topped 5, an open 4, drawn on
    /// Pixelify's grid at its digits' widths, so nothing moves.
    Lcd,
    /// Barlow's digits inside the pixel text.
    Plain,
}

/// The digits in use (`Digits`): read once.
pub fn digits() -> Digits {
    static D: OnceLock<Digits> = OnceLock::new();
    *D.get_or_init(|| match std::env::var("POCKETUI_RETRO_DIGITS").as_deref() {
        Ok("pixelify") => Digits::Pixelify,
        Ok("plain") => Digits::Plain,
        _ => Digits::Lcd,
    })
}

/// `Digits::Lcd`: each digit's seven rows, five pixels across (bit 4 the left one); "1" uses the left three.
pub const LCD: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b01000, 0b11000, 0b01000, 0b01000, 0b01000, 0b01000, 0b11100],
    [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

/// Pixelify's capitals that read as other letters or digits whatever the digits are: "Z" as "2" ("2urück"), "B" as "8"
/// or "G" on a key cap, "C" as "O" ("SELEOT", "Oountry"), "S" as "8" (two pixels apart). Retro paints these from here,
/// in `LCD`'s manner, at Pixelify's widths.
pub fn lcd_letter(ch: char) -> Option<&'static [u8; 7]> {
    match ch {
        'S' => Some(&[0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
        'C' => Some(&[0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
        'B' => Some(&[0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
        'Z' => Some(&[0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111]),
        _ => None,
    }
}

/// The little pictures of the Retro style (PixelLab, `assets/ui-art/retro/`, 32 x 32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Look,
    Sound,
    Playing,
    Games,
    Connections,
    System,
    Help,
    Continue,
    Save,
    Load,
    Options,
    Quick,
    Quit,
}

const FILES: [(Icon, &[u8]); 13] = [
    (Icon::Look, include_bytes!("../assets/ui-art/retro/look.png")),
    (Icon::Sound, include_bytes!("../assets/ui-art/retro/sound.png")),
    (Icon::Playing, include_bytes!("../assets/ui-art/retro/playing.png")),
    (Icon::Games, include_bytes!("../assets/ui-art/retro/games.png")),
    (Icon::Connections, include_bytes!("../assets/ui-art/retro/connections.png")),
    (Icon::System, include_bytes!("../assets/ui-art/retro/system.png")),
    (Icon::Help, include_bytes!("../assets/ui-art/retro/help.png")),
    (Icon::Continue, include_bytes!("../assets/ui-art/retro/continue.png")),
    (Icon::Save, include_bytes!("../assets/ui-art/retro/save.png")),
    (Icon::Load, include_bytes!("../assets/ui-art/retro/load.png")),
    (Icon::Options, include_bytes!("../assets/ui-art/retro/options.png")),
    (Icon::Quick, include_bytes!("../assets/ui-art/retro/quick.png")),
    (Icon::Quit, include_bytes!("../assets/ui-art/retro/quit.png")),
];

fn sprite(icon: Icon) -> Option<&'static Sprite> {
    static DECODED: [OnceLock<Option<Sprite>>; FILES.len()] = [const { OnceLock::new() }; FILES.len()];
    let i = FILES.iter().position(|(a, _)| *a == icon)?;
    DECODED[i].get_or_init(|| decode(FILES[i].1)).as_ref()
}

/// An icon's colour as the style paints it: as drawn, or on Pea's LCD one of its four greens by its lightness.
fn shade(rgb: u32) -> u32 {
    if !on() || colours() != Colours::Pea {
        return rgb;
    }
    let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
    match (r * 30 + g * 59 + b * 11) / 100 {
        0..=49 => 0x182010,
        50..=109 => 0x5d7034,
        110..=169 => 0x9cae5e,
        _ => 0xdfe8ac,
    }
}

/// The size of an icon on the screen at `k` (32 x `k`).
pub const ICON: i32 = 32;

/// `icon` at (x, y), each of its pixels `k` x `k`; half-clear pixels count as clear, so the art stays crisp.
pub fn icon(c: &mut Canvas, icon: Icon, x: i32, y: i32, k: i32) {
    let Some(s) = sprite(icon) else { return };
    for sy in 0..s.h as i32 {
        let mut sx = 0;
        while sx < s.w as i32 {
            let p = s.px[(sy * s.w as i32 + sx) as usize];
            if p >> 24 < 128 {
                sx += 1;
                continue;
            }
            let mut end = sx + 1;
            while end < s.w as i32 && s.px[(sy * s.w as i32 + end) as usize] == p {
                end += 1;
            }
            c.rect(x + sx * k, y + sy * k, (end - sx) * k, k, shade(p & 0x00ff_ffff));
            sx = end;
        }
    }
}

/// `icon` `size` px square at (x, y): `icon` at a whole multiple of `ICON`, else each of its pixels on the nearest
/// screen pixels (Settings' category symbols grow with the text size by halves of their art, `type_scale::symbol`).
pub fn icon_sized(c: &mut Canvas, icon: Icon, x: i32, y: i32, size: i32) {
    if size % ICON == 0 {
        return self::icon(c, icon, x, y, size / ICON);
    }
    let Some(s) = sprite(icon) else { return };
    let (sw, sh) = (s.w as i32, s.h as i32);
    let edge = |i: i32, n: i32| i * size / n.max(1);
    for sy in 0..sh {
        let (y0, y1) = (edge(sy, sh), edge(sy + 1, sh));
        let mut sx = 0;
        while sx < sw {
            let p = s.px[(sy * sw + sx) as usize];
            if p >> 24 < 128 {
                sx += 1;
                continue;
            }
            let mut end = sx + 1;
            while end < sw && s.px[(sy * sw + end) as usize] == p {
                end += 1;
            }
            let (x0, x1) = (edge(sx, sw), edge(end, sw));
            c.rect(x + x0, y + y0, x1 - x0, y1 - y0, shade(p & 0x00ff_ffff));
            sx = end;
        }
    }
}

use crate::palette::Palette;

/// The era rooms in Retro: the colours and room of Barlow's (`palette::EIGHTIES` and on), with a selection bar of the
/// room's own colour where Barlow's is near-white paper (its dark pages, the 80s light page): Retro's flat bar in that
/// paper would vanish on the page (`retro_palettes_are_readable_wcag_aa_in_dark_and_light`). 80s: honey amber, as the
/// lamp; 90s: a banker's-lamp green; 2000s: aqua. The 90s and 2000s light pages keep their own dark bar with white ink.
pub const OLED_BLACK: Scheme = Scheme {
    dark: Palette { select: 0xe39b4a, ink: 0x120d08, label_dust: 0x261a0e, ..crate::palette::OLED_BLACK.dark },
    ..crate::palette::OLED_BLACK
};

/// Console themes in Retro: keep each theme's surfaces, wood, plates and lamp, paired with a bold Retro selection bar
/// in both dark and light appearances so the flat bar reads cleanly against the page.
pub const INDIGO_CUBE: Scheme = Scheme {
    dark: Palette { select: 0xa796ff, ink: 0x120c30, label_dust: 0x241a54, ..crate::palette::INDIGO_CUBE.dark },
    light: Palette { label: 0x4b38a6, select: 0x4b38a6, ink: 0xfbf9ff, label_dust: 0xdcd4ff, ..crate::palette::INDIGO_CUBE.light },
    ..crate::palette::INDIGO_CUBE
};

pub const GREY_BRICK: Scheme = Scheme {
    dark: Palette { select: 0x9bbc0f, ink: 0x10140a, label_dust: 0x202a10, ..crate::palette::GREY_BRICK.dark },
    light: Palette { label: 0x2b5626, select: 0x2b5626, ink: 0xf3f7e4, label_dust: 0xd0e3b8, ..crate::palette::GREY_BRICK.light },
    ..crate::palette::GREY_BRICK
};

pub const GREEN_X: Scheme = Scheme {
    dark: Palette { select: 0x7ede58, ink: 0x071207, label_dust: 0x153010, ..crate::palette::GREEN_X.dark },
    light: Palette { label: 0x146314, select: 0x146314, ink: 0xffffff, label_dust: 0xd2f5cc, ..crate::palette::GREEN_X.light },
    ..crate::palette::GREEN_X
};

pub const BLUE_STATION: Scheme = Scheme {
    dark: Palette { select: 0x62a8ff, ink: 0x081020, label_dust: 0x122242, ..crate::palette::BLUE_STATION.dark },
    light: Palette { label: 0x194aa8, select: 0x194aa8, ink: 0xf7f9fc, label_dust: 0xd3e3ff, ..crate::palette::BLUE_STATION.light },
    ..crate::palette::BLUE_STATION
};

pub const EIGHTIES: Scheme = Scheme {
    dark: Palette { select: 0xe99d44, label_dust: 0x2a1d10, ..crate::palette::EIGHTIES.dark },
    light: Palette { select: 0xae6d28, pill: 0xeee0c7, ink: 0x0a0603, label_dust: 0x0c0804, ..crate::palette::EIGHTIES.light },
    ..crate::palette::EIGHTIES
};

pub const NINETIES: Scheme = Scheme {
    dark: Palette { select: 0x6fbe96, label_dust: 0x18222e, ..crate::palette::NINETIES.dark },
    ..crate::palette::NINETIES
};

pub const TWO_THOUSANDS: Scheme = Scheme {
    dark: Palette { select: 0x64b4ed, label_dust: 0x16243a, ..crate::palette::TWO_THOUSANDS.dark },
    ..crate::palette::TWO_THOUSANDS
};

/// The soft colour themes in Retro: Barlow's colours, wood, plates and lamp (`palette::ROSE` and on), with Retro's flat
/// selection bar in the theme's own hue instead of the near-white paper Barlow selects with: a light bar with dark ink
/// on the dark page, and on the light page a deep bar with pale ink, as the console themes have it, so the bar stands
/// out from the page and the window's lines alike.
pub const ROSE: Scheme = Scheme {
    dark: Palette { select: 0xe88aab, label_dust: 0x4c2836, ..crate::palette::ROSE.dark },
    light: Palette { label: 0x9c3a5e, select: 0x9c3a5e, ink: 0xfff7fa, label_dust: 0xf6d8e3, ..crate::palette::ROSE.light },
    ..crate::palette::ROSE
};

pub const BERRY: Scheme = Scheme {
    dark: Palette { select: 0xec7f72, label_dust: 0x46201d, ..crate::palette::BERRY.dark },
    light: Palette { label: 0x8e2433, select: 0x8e2433, ink: 0xfff6f4, label_dust: 0xf6d6d2, ..crate::palette::BERRY.light },
    ..crate::palette::BERRY
};

pub const LAGOON: Scheme = Scheme {
    dark: Palette { select: 0x55cdb8, label_dust: 0x183d36, ..crate::palette::LAGOON.dark },
    light: Palette { label: 0x13695e, select: 0x13695e, ink: 0xf4fffc, label_dust: 0xcdeee6, ..crate::palette::LAGOON.light },
    ..crate::palette::LAGOON
};

pub const HONEY: Scheme = Scheme {
    dark: Palette { select: 0xe8b84a, label_dust: 0x463612, ..crate::palette::HONEY.dark },
    light: Palette { label: 0x7a5a0c, select: 0x7a5a0c, ink: 0xfffaeb, label_dust: 0xf4e6bf, ..crate::palette::HONEY.light },
    ..crate::palette::HONEY
};

/// Cocoa: dark chocolate and cream, a tangerine selection, and warm walnut or honey oak.
pub const COCOA: Scheme = Scheme {
    dark: Palette {
        void: 0x1d1412,
        spine: 0x31221b,
        label: 0xf5dfb9,
        ink: 0x22160f,
        chalk: 0xf2e6cc,
        dust: 0xc9aa89,
        keycap: 0x3a2d24,
        alert: 0xf06a50,
        on_alert: 0x22160f,
        label_dust: 0x402619,
        off: 0x6c5a4b,
        text: 0xfbf1de,
        soft: 0xeadcc1,
        quiet: 0xc7b398,
        pill: 0x30221c,
        chip: 0xf2ce9c,
        band: 0x5b4535,
        select: 0xfa994e,
        amber: 0xf2b04a,
        star: 0xffcf4d,
        split_bg: 0x231a15,
        split_dim: 0xcbb79c,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xf7eedb,
        spine: 0xe6d3b1,
        label: 0xfff8e8,
        ink: 0x1a0f08,
        chalk: 0x2e2118,
        dust: 0x654933,
        keycap: 0xdcc8a2,
        alert: 0xa8381f,
        on_alert: 0xfff8e8,
        label_dust: 0x241309,
        off: 0xa89478,
        text: 0x2a1d14,
        soft: 0x3d2d21,
        quiet: 0x5e4a38,
        pill: 0xfff4da,
        chip: 0x5e3d2c,
        band: 0xd8c39c,
        select: 0xcd6e34,
        amber: 0x8f5a0c,
        star: 0xa8700f,
        split_bg: 0xeadcbf,
        split_dim: 0x5e4a38,
        on_wash: 0x2a1d14,
        t: 255,
    },
    wood: [0x99572e, 0xf2bc7e],
    stain: 94,
    holder: 0x94613d,
    card: 0xf8e2bc,
    card_ink: 0x3a3026,
    lamp: 0xffd9a8,
};

/// Pea: the four greens of a monochrome LCD, darkest as the page.
pub const PEA: Scheme = Scheme {
    dark: Palette {
        void: 0x182010,
        spine: 0x2f3d1c,
        label: 0xcdd89a,
        ink: 0x182010,
        chalk: 0xcdd89a,
        dust: 0x9cae5e,
        keycap: 0x2f3d1c,
        alert: 0xe0a050,
        on_alert: 0x182010,
        label_dust: 0x333f1e,
        off: 0x5d7034,
        text: 0xdfe8ac,
        soft: 0xcdd89a,
        quiet: 0x9cae5e,
        pill: 0x222d15,
        chip: 0x9cae5e,
        band: 0x4a5a2a,
        select: 0x9cae5e,
        amber: 0xcdd89a,
        star: 0xdfe8ac,
        split_bg: 0x1d2614,
        split_dim: 0x9cae5e,
        on_wash: 0xdfe8ac,
        t: 0,
    },
    light: Palette {
        void: 0xe2eab4,
        spine: 0xb5c27e,
        label: 0xdde6ac,
        ink: 0x0c1008,
        chalk: 0x182010,
        dust: 0x3e4d24,
        keycap: 0xaebb76,
        alert: 0x6b2a10,
        on_alert: 0xdde6ac,
        label_dust: 0x0f140a,
        off: 0x7f8e52,
        text: 0x141b0c,
        soft: 0x24301a,
        quiet: 0x34421f,
        pill: 0xdbe6a6,
        chip: 0x2f3d1c,
        band: 0xa9b770,
        select: 0x758443,
        amber: 0x2f3d1c,
        star: 0x2f3d1c,
        split_bg: 0xbfcb8a,
        split_dim: 0x34421f,
        on_wash: 0x141b0c,
        t: 255,
    },
    wood: [0x3b4a22, 0x9cae5e],
    stain: 210,
    holder: 0x5d7034,
    card: 0xcdd89a,
    card_ink: 0x182010,
    lamp: 0xdfe8ac,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retro_focus_reads_against_the_window_as_well_as_the_page() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::palette::contrast;
        let _style = for_this_thread(FontStyle::Retro, RetroLetters::Departure);
        let mut faults = Vec::new();
        for theme in Colours::ALL {
            set_colours(theme);
            for t in [0, 255] {
                crate::palette::scoped(t, || {
                    let p = pal();
                    let mut pixels = vec![p.void; 320 * 180];
                    let mut c = Canvas::new(&mut pixels, 320, 180);
                    frame(&mut c, 0, 0, 316, 176, p.pill);
                    for edge in [c.get(0, 88), c.get(315, 88), c.get(160, 0), c.get(160, 175)] {
                        assert!(contrast(edge, p.pill) >= 3.0 && contrast(edge, p.void) >= 3.0,
                            "{theme:?} t={t}: faint window edge {edge:06x}");
                    }
                    bar(&mut c, 16, 56, 284, 64);
                    let focus = c.get(160, 88);
                    // Include the scanlines under unselected rows on either side of the focus.
                    for y in 16..48 {
                        let ground = c.get(160, y);
                        if contrast(focus, ground) < 3.0 || [p.text, p.dust].into_iter().any(|ink| contrast(ink, ground) < 4.5) {
                            faults.push(format!("{theme:?} t={t}: focus {focus:06x} on {ground:06x} ({:.2}:1)", contrast(focus, ground)));
                            break;
                        }
                    }
                    assert!(contrast(focus, p.ink) >= 4.5 && contrast(focus, p.label_dust) >= 4.5);
                });
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }

    #[test]
    fn retro_system_stripes_leave_the_focus_cursor_intact() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        let _style = for_this_thread(FontStyle::Retro, RetroLetters::Departure);
        for n in [1, 2] {
            for theme in Colours::ALL {
                set_colours(theme);
                for t in [0, 255] {
                    crate::palette::scoped(t, || {
                        let stripe = 0x4488ee;
                        let mut pixels = vec![pal().void; 240 * 100];
                        let mut c = Canvas::screen(&mut pixels, (240, 100), n);
                        crate::kit::selection(&mut c, 0, 0, 240, 80);
                        let plain = c.pixels().to_vec();
                        crate::kit::selection_striped(&mut c, 0, 0, 240, 80, stripe);
                        assert!(c.pixels().contains(&stripe));
                        assert!(plain.contains(&pal().ink));
                        assert!(plain.iter().zip(c.pixels()).all(|(&a, &b)| a != pal().ink || b == a),
                            "{theme:?} t={t}, scale {n}: the system colour covered the cursor");
                    });
                }
            }
        }
    }

    #[test]
    fn every_icon_decodes() {
        for (icon, _) in FILES {
            let s = sprite(icon).unwrap_or_else(|| panic!("{icon:?}"));
            assert_eq!((s.w, s.h), (32, 32), "{icon:?}");
        }
    }

    #[test]
    fn retro_and_barlow_share_the_same_sixteen_themes() {
        let mut seen = vec![Colours::Cocoa];
        let mut c = Colours::Cocoa;
        for _ in 1..Colours::ALL.len() {
            c = c.step(true);
            seen.push(c);
        }
        assert_eq!(seen, Colours::ALL.to_vec());
        assert_eq!(Colours::ALL.len(), 16);
        assert_eq!(c.step(true), Colours::Cocoa);
        assert_eq!(Colours::Cocoa.step(false), Colours::NightExpress);
        let labels: Vec<&str> = Colours::ALL.iter().map(|c| c.label()).collect();
        assert_eq!(
            labels,
            ["Cocoa", "Pea", "OLED Black", "Indigo Cube", "Grey Brick", "Green X", "Blue Station", "Rose", "Berry", "Lagoon", "Honey", "80s", "90s", "2000s", "Firefly", "Night Express"]
        );
        use crate::era_room::Era;
        let eras: Vec<_> = Colours::ALL.iter().map(|c| c.era()).collect();
        assert_eq!(
            eras,
            [None, None, None, None, None, None, None, None, None, None, None, Some(Era::Eighties), Some(Era::Nineties), Some(Era::TwoThousands), Some(Era::Firefly), Some(Era::NightExpress)]
        );
        for c in Colours::ALL {
            assert!(!c.label().is_empty() && !c.blurb().is_empty(), "{c:?}");
        }
        // Every non-Cocoa theme shares its page tone, wood, plates and lamp across Barlow and Retro; only the chrome and selection bar adapt.
        for c in Colours::ALL.into_iter().filter(|&c| c != Colours::Cocoa) {
            let (r, b) = (scheme(c), c.scheme());
            assert_eq!(
                (r.wood, r.stain, r.holder, r.card, r.lamp, r.dark.void, r.light.void, r.light.text),
                (b.wood, b.stain, b.holder, b.card, b.lamp, b.dark.void, b.light.void, b.light.text),
                "{c:?}"
            );
        }
        // The Mobile view paints no room: it leaves the five rooms out, also when one was chosen in the handheld view.
        assert_eq!(Colours::Pea.step_on(true, true), Colours::OledBlack);
        assert_eq!(Colours::BlueStation.step_on(true, true), Colours::Rose);
        assert_eq!(Colours::Honey.step_on(true, true), Colours::Cocoa);
        assert_eq!(Colours::Nineties.step_on(true, true), Colours::Cocoa);
        // Saved values round-trip and legacy "warm" maps to Cocoa.
        assert_eq!(serde_json::to_string(&Colours::TwoThousands).unwrap(), r#""two-thousands""#);
        assert_eq!(serde_json::from_str::<Colours>(r#""pea""#).unwrap(), Colours::Pea);
        assert_eq!(serde_json::from_str::<Colours>(r#""warm""#).unwrap(), Colours::Cocoa);
        // Switching Style between Retro and Barlow keeps the chosen theme and room active without jumping.
        for chosen in Colours::ALL {
            crate::palette::set_colours(chosen);
            {
                let _s = crate::font_style::for_this_thread(crate::font_style::FontStyle::Retro, crate::font_style::RetroLetters::Departure);
                assert_eq!(colours(), chosen, "Retro keeps {chosen:?}");
                assert_eq!(crate::palette::era_now(), chosen.era(), "Retro era for {chosen:?}");
                assert_eq!(wall_block(), U);
                assert_eq!(crate::palette::scheme().dark.select, scheme(chosen).dark.select, "Retro scheme for {chosen:?}");
            }
            {
                let _b = crate::font_style::for_this_thread(crate::font_style::FontStyle::Barlow, crate::font_style::RetroLetters::Departure);
                assert_eq!(colours(), chosen, "Barlow keeps {chosen:?} after leaving Retro");
                assert_eq!(crate::palette::era_now(), chosen.era(), "Barlow era for {chosen:?}");
                assert_eq!(wall_block(), 2);
                assert_eq!(crate::palette::scheme().dark.select, chosen.scheme().dark.select, "Barlow scheme for {chosen:?}");
            }
        }
        crate::palette::set_colours(Colours::Cocoa);
    }

    #[test]
    fn retro_follows_the_style_row_and_keeps_the_active_theme() {
        assert_eq!(Colours::default(), Colours::Cocoa);
        assert_eq!(Colours::Cocoa.step(true), Colours::Pea);
        assert_eq!(Colours::Cocoa.step(false), Colours::NightExpress);
        set_colours(Colours::IndigoCube);
        assert!(!on());
        crate::font_style::set(crate::font_style::FontStyle::Retro);
        assert!(on());
        assert_eq!(colours(), Colours::IndigoCube);
        crate::font_style::set(crate::font_style::FontStyle::Barlow);
        assert!(!on());
        assert_eq!(colours(), Colours::IndigoCube);
        set_colours(Colours::Cocoa);
    }
}
