//! The games' cases as they stand on a shelf: a pixel-art template per kind of case (`assets/media`, drawn by
//! `assets/media/tools/draw_media.py`), painted with the colour of the game's cover, its title and its cover. Shared by
//! the Shelf look (every entry a spine on one shelf, the selected one shown with its front, `app_cabinet.rs` "the Shelf
//! look") and the Cabinet look (cases standing on a cabinet's shelves). Every game stands as a case, never as a bare
//! cartridge: a cartridge system's games as their cardboard boxes (0.1.4). What is inside (`Game`: the cartridge, game
//! card, disc or UMD) comes out when the box is opened (`game_box`) and goes into the console at the start.
//!
//! A template pixel is `SHELF_SCALE` screen pixels at the Cabinet's size (`Medium::size`, `k` = 1); the Shelf look
//! picks its own scale for the screen. Scaling is by nearest pixel, so pixel art stays pixel art. Templates are
//! decoded once, on first use.

/// The consoles' logos on their systems' spines, for pocket-ui and pocket-ui mini.
#[path = "system_spine.rs"]
pub mod system_spine;

use crate::cabinet::{ink_on, luma, Size};
use crate::cabinet_art::{self as art, Look, Pic};
use crate::gfx::mix;
use crate::image::Image;
use crate::room_deco::Figure;
use crate::room_props::{Breath, Pet};
use crate::trophies::Tier;
use crate::system_art::Sprite;
use crate::text::Text;

/// The kinds of case, each with a template of its own.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Medium {
    /// The cardboard boxes of the cartridge systems: the SNES's and N64's lie wide, the NES's stands.
    Snes,
    N64,
    Nes,
    /// Game Boy and Game Boy Color.
    Gb,
    Gba,
    /// pocket-ui's own case for every other cartridge system: one size, a band in the system's colour with its console
    /// and name (`front_band`), a generic cartridge inside.
    GenericCart,
    /// The Mega Drive's clamshell case.
    MegaDrive,
    /// The Master System's and Game Gear's case with the white grid.
    MasterSystem,
    /// The thin PlayStation jewel case.
    Ps1,
    /// The Saturn's, Dreamcast's and Mega-CD's light disc case.
    SegaDisc,
    /// pocket-ui's own case for every other disc system: DVD-sized, a generic disc inside.
    GenericDisc,
    /// The tall black DVD case.
    Ps2,
    GameCube,
    /// The white DVD case.
    Wii,
    /// A plain DVD case: other DVD systems, and Curator's boxes in Curator's colour.
    Keep,
    /// The PSP's slim UMD case.
    Umd,
    Ds,
    N3ds,
    /// The original Xbox's black DVD case with its green top band.
    Xbox,
    /// The PS Vita's small case with the blue top band.
    Vita,
    /// pocket-ui's own small case for what has no medium (Ports, PICO-8, TIC-80…): a memory card inside.
    GenericDigital,
}

/// Where things are on a template (template pixels): the spine's label and its band at the top (cases whose band
/// takes the cover's accent colour), the front's cover, and the spine's two ends that are not stretched.
struct Template {
    spine: (i32, i32),
    front: (i32, i32),
    spine_label: (i32, i32, i32, i32),
    front_label: (i32, i32, i32, i32),
    band: Option<(i32, i32, i32, i32)>,
    /// The front's band in the system's colour with its console and name (pocket-ui's own cases).
    front_band: Option<(i32, i32, i32, i32)>,
    /// The spine's two ends (template rows) that a stretched spine would keep: printed by `draw_media.py` with the
    /// rest, checked by the tests; nothing stretches a spine at the moment.
    #[allow(dead_code)]
    caps: (i32, i32),
    /// Drawn in neutral grey, coloured with the cover's colour (a cardboard box's printed card).
    tint: bool,
    /// Its pictures are this many times the template's size (a photo converted by PixelLab: 2), its rectangles in their
    /// pixels.
    res: i32,
}

impl Template {
    /// One of its rectangles on a picture made `f` screen pixels a template pixel.
    fn at(&self, r: (i32, i32, i32, i32), f: f32) -> (i32, i32, i32, i32) {
        scale_rect(r, f / self.res as f32)
    }
}

/// Screen pixels a template pixel on the Cabinet's shelf (`k` = 1 everywhere below): two and a half, so a shelf of
/// a few games still fills the cabinet and the titles on the spines are 30 px.
pub const SHELF_SCALE: f32 = 2.5;

/// Under this many lines the shelf is drawn smaller (`shelf_scale_for`).
pub const SHORT_SCREEN_H: i32 = 900;
/// The template pixel on a screen under `SHORT_SCREEN_H` lines that has no scaled layout (1024x768, 1280x800): the shelf
/// then leaves room for a case and a TV in the showcase and its spines keep their whole titles.
pub const SHORT_SHELF_SCALE: f32 = 1.7;

/// The scale `set_shelf_scale` said last, one for the whole app.
#[cfg(not(feature = "test-shelf-scale"))]
static SCALE_NOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SHELF_SCALE.to_bits());

// With `test-shelf-scale` (pocket-ui mini's tests) each thread keeps its own: a test on a large screen leaves the cases
// of the tests painting beside it at their size.
#[cfg(feature = "test-shelf-scale")]
thread_local! {
    static SCALE_NOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SHELF_SCALE.to_bits());
}

fn scale_now<R>(with: impl FnOnce(&std::sync::atomic::AtomicU32) -> R) -> R {
    #[cfg(not(feature = "test-shelf-scale"))]
    return with(&SCALE_NOW);
    #[cfg(feature = "test-shelf-scale")]
    return SCALE_NOW.with(with);
}

/// Screen pixels a template pixel on the Cabinet's shelf on a screen `h` lines high.
pub fn shelf_scale_for(h: i32) -> f32 {
    if h < SHORT_SCREEN_H { SHORT_SHELF_SCALE } else { SHELF_SCALE }
}

thread_local! {
    /// The scale of the thread this one paints for (`with_shelf_scale`).
    static SCALE_HERE: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

/// Runs `paint` with `shelf_scale()` at `scale` on this thread only (`shelf_bake::PaintEnv`).
pub fn with_shelf_scale<R>(scale: f32, paint: impl FnOnce() -> R) -> R {
    struct Guard(Option<f32>);
    impl Drop for Guard {
        fn drop(&mut self) {
            SCALE_HERE.with(|s| s.set(self.0));
        }
    }
    let _guard = Guard(SCALE_HERE.with(|s| s.replace(Some(scale))));
    paint()
}

/// The scale in use (`SHELF_SCALE` unless `set_shelf_scale` said otherwise): every size the shelf and its cases are
/// drawn at is measured from it.
pub fn shelf_scale() -> f32 {
    if let Some(scale) = SCALE_HERE.with(|s| s.get()) {
        return scale;
    }
    f32::from_bits(scale_now(|s| s.load(std::sync::atomic::Ordering::Relaxed)))
}

/// Sets the scale for a screen `h` lines high; true when it changed (what was made at the old one is stale).
pub fn set_shelf_scale(h: i32) -> bool {
    let bits = shelf_scale_for(h).to_bits();
    scale_now(|s| s.swap(bits, std::sync::atomic::Ordering::Relaxed)) != bits
}

/// The template's neutral plastic grey (`draw_media.py`'s GREY).
const GREY: u32 = 156;

// BEGIN CASE TABLE (assets/media/case/tools/table.py)
/// The cases, in the order of `Medium::ALL`: drawn by `assets/media/tools/draw_media.py` (res 1) or converted from photos
/// (`assets/media/case/SOURCES.md`, their pictures `res` times the size, their rectangles in their pixels).
#[rustfmt::skip]
const TEMPLATES: [Template; 21] = [
    // snes
    Template { spine: (24, 116), front: (116, 84), spine_label: (2, 19, 20, 91), front_label: (1, 1, 114, 82), band: Some((2, 5, 20, 12)), front_band: None, caps: (19, 6), tint: true, res: 1 },
    // n64
    Template { spine: (24, 116), front: (116, 82), spine_label: (2, 19, 20, 91), front_label: (1, 1, 114, 80), band: Some((2, 5, 20, 12)), front_band: None, caps: (19, 6), tint: true, res: 1 },
    // nes
    Template { spine: (24, 116), front: (84, 116), spine_label: (2, 19, 20, 91), front_label: (1, 1, 82, 114), band: Some((2, 5, 20, 12)), front_band: None, caps: (19, 6), tint: true, res: 1 },
    // gb
    Template { spine: (20, 81), front: (76, 81), spine_label: (2, 16, 16, 59), front_label: (1, 1, 74, 79), band: Some((2, 5, 16, 9)), front_band: None, caps: (16, 6), tint: true, res: 1 },
    // gba
    Template { spine: (20, 74), front: (74, 74), spine_label: (2, 15, 16, 53), front_label: (1, 1, 72, 72), band: Some((2, 5, 16, 8)), front_band: None, caps: (15, 6), tint: true, res: 1 },
    // generic-cart
    Template { spine: (22, 113), front: (82, 113), spine_label: (5, 38, 34, 183), front_label: (6, 38, 152, 182), band: Some((5, 5, 34, 30)), front_band: Some((6, 6, 152, 30)), caps: (1, 1), tint: false, res: 2 },
    // md
    Template { spine: (20, 120), front: (85, 120), spine_label: (2, 16, 16, 102), front_label: (3, 3, 79, 114), band: Some((2, 2, 16, 13)), front_band: None, caps: (16, 3), tint: false, res: 1 },
    // sms
    Template { spine: (20, 120), front: (85, 120), spine_label: (2, 15, 16, 103), front_label: (8, 8, 69, 104), band: None, front_band: None, caps: (15, 3), tint: false, res: 1 },
    // ps1
    Template { spine: (13, 79), front: (90, 79), spine_label: (4, 8, 18, 142), front_label: (5, 5, 170, 148), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // segadisc
    Template { spine: (16, 80), front: (90, 80), spine_label: (5, 8, 22, 144), front_label: (19, 5, 156, 150), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // generic-disc
    Template { spine: (19, 120), front: (85, 120), spine_label: (5, 38, 28, 197), front_label: (6, 40, 158, 194), band: Some((5, 5, 28, 30)), front_band: Some((6, 6, 158, 32)), caps: (1, 1), tint: false, res: 2 },
    // ps2
    Template { spine: (19, 120), front: (85, 120), spine_label: (5, 40, 28, 195), front_label: (6, 6, 158, 228), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // gc
    Template { spine: (18, 116), front: (85, 116), spine_label: (5, 40, 26, 187), front_label: (6, 6, 158, 220), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // wii
    Template { spine: (19, 120), front: (85, 120), spine_label: (5, 40, 28, 195), front_label: (6, 6, 158, 228), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // keep
    Template { spine: (19, 120), front: (85, 120), spine_label: (2, 17, 15, 101), front_label: (3, 3, 79, 114), band: Some((2, 2, 15, 14)), front_band: None, caps: (17, 3), tint: false, res: 1 },
    // umd
    Template { spine: (15, 110), front: (66, 110), spine_label: (5, 36, 20, 179), front_label: (6, 6, 120, 208), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // ds
    Template { spine: (16, 86), front: (79, 86), spine_label: (5, 32, 22, 135), front_label: (6, 6, 146, 160), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // 3ds
    Template { spine: (15, 86), front: (79, 86), spine_label: (5, 32, 20, 135), front_label: (6, 6, 146, 160), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // xbox
    Template { spine: (19, 120), front: (85, 120), spine_label: (5, 40, 28, 195), front_label: (6, 6, 158, 228), band: None, front_band: None, caps: (1, 1), tint: false, res: 2 },
    // vita
    Template { spine: (14, 86), front: (66, 86), spine_label: (1, 15, 12, 70), front_label: (3, 15, 60, 68), band: None, front_band: None, caps: (15, 2), tint: false, res: 1 },
    // generic-digital
    Template { spine: (14, 86), front: (66, 86), spine_label: (5, 32, 18, 135), front_label: (6, 32, 120, 134), band: Some((5, 5, 18, 24)), front_band: Some((6, 6, 120, 24)), caps: (1, 1), tint: false, res: 2 },
];
// END CASE TABLE

/// The templates' pictures: (spine, front) per medium, in the order of `Medium::ALL`.
const PNGS: [(&[u8], &[u8]); 21] = [
    (include_bytes!("../assets/media/snes-spine.png"), include_bytes!("../assets/media/snes-front.png")),
    (include_bytes!("../assets/media/n64-spine.png"), include_bytes!("../assets/media/n64-front.png")),
    (include_bytes!("../assets/media/nes-spine.png"), include_bytes!("../assets/media/nes-front.png")),
    (include_bytes!("../assets/media/gb-spine.png"), include_bytes!("../assets/media/gb-front.png")),
    (include_bytes!("../assets/media/gba-spine.png"), include_bytes!("../assets/media/gba-front.png")),
    (include_bytes!("../assets/media/generic-cart-spine.png"), include_bytes!("../assets/media/generic-cart-front.png")),
    (include_bytes!("../assets/media/md-spine.png"), include_bytes!("../assets/media/md-front.png")),
    (include_bytes!("../assets/media/sms-spine.png"), include_bytes!("../assets/media/sms-front.png")),
    (include_bytes!("../assets/media/ps1-spine.png"), include_bytes!("../assets/media/ps1-front.png")),
    (include_bytes!("../assets/media/segadisc-spine.png"), include_bytes!("../assets/media/segadisc-front.png")),
    (include_bytes!("../assets/media/generic-disc-spine.png"), include_bytes!("../assets/media/generic-disc-front.png")),
    (include_bytes!("../assets/media/ps2-spine.png"), include_bytes!("../assets/media/ps2-front.png")),
    (include_bytes!("../assets/media/gc-spine.png"), include_bytes!("../assets/media/gc-front.png")),
    (include_bytes!("../assets/media/wii-spine.png"), include_bytes!("../assets/media/wii-front.png")),
    (include_bytes!("../assets/media/keep-spine.png"), include_bytes!("../assets/media/keep-front.png")),
    (include_bytes!("../assets/media/umd-spine.png"), include_bytes!("../assets/media/umd-front.png")),
    (include_bytes!("../assets/media/ds-spine.png"), include_bytes!("../assets/media/ds-front.png")),
    (include_bytes!("../assets/media/3ds-spine.png"), include_bytes!("../assets/media/3ds-front.png")),
    (include_bytes!("../assets/media/xbox-spine.png"), include_bytes!("../assets/media/xbox-front.png")),
    (include_bytes!("../assets/media/vita-spine.png"), include_bytes!("../assets/media/vita-front.png")),
    (include_bytes!("../assets/media/generic-digital-spine.png"), include_bytes!("../assets/media/generic-digital-front.png")),
];

impl Medium {
    pub const ALL: [Medium; 21] = [
        Medium::Snes,
        Medium::N64,
        Medium::Nes,
        Medium::Gb,
        Medium::Gba,
        Medium::GenericCart,
        Medium::MegaDrive,
        Medium::MasterSystem,
        Medium::Ps1,
        Medium::SegaDisc,
        Medium::GenericDisc,
        Medium::Ps2,
        Medium::GameCube,
        Medium::Wii,
        Medium::Keep,
        Medium::Umd,
        Medium::Ds,
        Medium::N3ds,
        Medium::Xbox,
        Medium::Vita,
        Medium::GenericDigital,
    ];

    /// What a ROCKNIX system's games come in; a generic cartridge or disc case for the rest.
    pub fn of(system: &str) -> Medium {
        use crate::cabinet::FormFactor;
        match system {
            "snes" | "snesh" | "sfc" | "satellaview" | "sufami" => Medium::Snes,
            "n64" | "64dd" => Medium::N64,
            "nes" | "nesh" | "famicom" | "fds" => Medium::Nes,
            "gb" | "gbh" | "gbc" | "gbch" => Medium::Gb,
            "gba" | "gbah" => Medium::Gba,
            "megadrive" | "genesis" | "megadrive-japan" | "megadriveh" | "genh" | "sega32x" => Medium::MegaDrive,
            "mastersystem" | "gamegear" | "ggh" | "sg-1000" | "sg1000" => Medium::MasterSystem,
            "psx" | "ps1" | "playstation" => Medium::Ps1,
            "saturn" | "dreamcast" | "segacd" | "megacd" | "megacdjp" => Medium::SegaDisc,
            "ps2" => Medium::Ps2,
            "gamecube" | "gc" => Medium::GameCube,
            "wii" => Medium::Wii,
            "psp" => Medium::Umd,
            "nds" => Medium::Ds,
            "3ds" | "n3ds" => Medium::N3ds,
            "xbox" => Medium::Xbox,
            "psvita" => Medium::Vita,
            // Every other system: pocket-ui's own case, by what its games come on.
            _ if is_digital(system) => Medium::GenericDigital,
            _ => match FormFactor::of(system) {
                FormFactor::HandheldCart | FormFactor::ConsoleCart | FormFactor::CardBox => Medium::GenericCart,
                FormFactor::JewelCase | FormFactor::DvdCase | FormFactor::UmdCase => Medium::GenericDisc,
            },
        }
    }

    /// pocket-ui's own case (every system without a case of its own): its front has a band in the system's colour.
    pub fn is_generic(self) -> bool {
        matches!(self, Medium::GenericCart | Medium::GenericDisc | Medium::GenericDigital)
    }

    /// The real case's front, width x height in millimetres (docs/DESIGN.md "Media"); the templates are drawn from
    /// these at one scale (`MM_PX`).
    pub fn mm(self) -> (f32, f32) {
        match self {
            Medium::Snes => (184.0, 133.0),
            Medium::N64 => (184.0, 130.0),
            Medium::Nes => (133.0, 184.0),
            Medium::Gb => (120.0, 128.0),
            Medium::Gba => (118.0, 118.0),
            Medium::GenericCart => (130.0, 180.0),
            Medium::Ps1 => (142.0, 125.0),
            Medium::SegaDisc => (142.0, 127.0),
            Medium::GameCube => (135.0, 184.0),
            Medium::Umd => (104.0, 175.0),
            Medium::Ds | Medium::N3ds => (125.0, 137.0),
            Medium::Vita | Medium::GenericDigital => (105.0, 136.0),
            Medium::MegaDrive | Medium::MasterSystem | Medium::GenericDisc | Medium::Ps2 | Medium::Wii | Medium::Keep | Medium::Xbox => (135.0, 190.0),
        }
    }

    fn index(self) -> usize {
        Medium::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    fn template(self) -> &'static Template {
        &TEMPLATES[self.index()]
    }

    /// Its size on the Cabinet's shelf, in screen pixels: the template at `SHELF_SCALE`.
    pub fn size(self) -> Size {
        let t = self.template();
        let s = |v: i32| (v as f32 * shelf_scale()).round() as i32;
        Size {
            spine: s(t.spine.0),
            front: s(t.front.0),
            h: s(t.spine.1),
            front_h: s(t.front.1),
        }
    }

    /// The template's own size, one pixel a template pixel: the Shelf look scales it to the screen.
    pub fn template_size(self) -> Size {
        let t = self.template();
        Size {
            spine: t.spine.0,
            front: t.front.0,
            h: t.spine.1,
            front_h: t.front.1,
        }
    }

    /// A cartridge system's cardboard box (no clear sleeve, the card in the cover's colour).
    pub fn is_cardboard(self) -> bool {
        self.template().tint
    }

    /// What is inside the case.
    pub fn game(self) -> Game {
        match self {
            Medium::Snes => Game::Snes,
            Medium::N64 => Game::N64,
            Medium::Nes => Game::Nes,
            Medium::Gb => Game::Gb,
            Medium::Gba => Game::Gba,
            Medium::GenericCart | Medium::MasterSystem => Game::Cart,
            Medium::MegaDrive => Game::MegaDrive,
            Medium::Ps1 | Medium::SegaDisc | Medium::GenericDisc | Medium::Ps2 | Medium::Wii | Medium::Keep | Medium::Xbox => Game::Disc,
            Medium::GameCube => Game::MiniDisc,
            Medium::Umd => Game::Umd,
            Medium::Ds | Medium::N3ds | Medium::Vita => Game::Card,
            Medium::GenericDigital => Game::Memory,
        }
    }

    /// The decoded templates, (spine, front).
    fn pics(self) -> &'static (Sprite, Sprite) {
        static DECODED: [std::sync::OnceLock<(Sprite, Sprite)>; 21] = [const { std::sync::OnceLock::new() }; 21];
        let i = self.index();
        DECODED[i].get_or_init(|| {
            let empty = || Sprite { w: 1, h: 1, px: vec![0] };
            let (s, f) = PNGS[i];
            (crate::system_art::decode(s).unwrap_or_else(empty), crate::system_art::decode(f).unwrap_or_else(empty))
        })
    }
}

/// The floppy disk an old computer's games came on, by its ROCKNIX system name: a DOS PC's, an Amiga's and an Atari ST's
/// 3.5-inch, a Commodore 64's (its 1541 drive), an Apple II's, an X68000's and a PC-98's 5.25-inch. None for every other system
/// (the CD32 is an Amiga with a disc drive; the MSX's games were mostly cartridges; the ZX Spectrum's tapes, `Game::Tape`).
pub fn floppy_of(system: &str) -> Option<Game> {
    match system {
        "pc" | "dos" | "amiga" | "amiga500" | "amiga1200" | "atarist" => Some(Game::Floppy35),
        "c64" | "c128" | "apple2" | "x68000" | "pc-9800" | "pc98" => Some(Game::Floppy525),
        _ => None,
    }
}

/// A home computer's cartridge image by its file's extension (`.car`, `.rom`, `.bin`), not its disk or tape images.
fn is_cartridge_file(rom: &str) -> bool {
    let ext = rom.rsplit_once('.').map_or("", |(_, e)| e);
    ["car", "rom", "bin"].iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// The systems whose games come on no medium of their own (ports, fantasy consoles, engines, downloads): pocket-ui's
/// small case with a memory card inside.
pub fn is_digital(system: &str) -> bool {
    matches!(
        system,
        "ports" | "android" | "j2me" | "pico-8" | "pico8" | "tic-80" | "tic80" | "scummvm" | "openbor" | "easyrpg" | "solarus" | "lutro" | "love" | "pygame" | "wiiware" | "pspminis" | "steam" | "moonlight" | "streaming"
    )
}

/// Decodes the `i`th of all templates and props (one by one on a thread of the caller's: the Cabinet's reader), so no
/// frame decodes one; false past the last.
pub fn warm_one(i: usize) -> bool {
    let (media, props, games) = (Medium::ALL.len(), Prop::ALL.len(), Game::DRAWN.len());
    if let Some(m) = Medium::ALL.get(i) {
        m.pics();
    } else if let Some(p) = Prop::ALL.get(i - media) {
        p.pic();
    } else if let Some(g) = Game::DRAWN.get(i - media - props) {
        g.pic();
    } else if let Some(d) = DiscKind::ALL.get(i - media - props - games) {
        d.template();
    } else {
        return false;
    }
    true
}

/// A template pixel in the cover's colour (cardboard), the system's plastic (a cartridge) or as drawn (cases).
#[inline]
fn colour(p: u32, tint: Option<u32>) -> u32 {
    let Some(plastic) = tint else { return p & 0xffffff };
    // The grey's brightness, relative to the template's plastic grey, laid over the plastic.
    let l = luma(p & 0xffffff);
    let ch = |shift: u32| (((plastic >> shift & 0xff) * l / GREY).min(255)) << shift;
    ch(16) | ch(8) | ch(0)
}

/// Screen pixels of a template's span `from .. from + len` scaled by `f` (the pixels whose template pixel is in it).
fn span(from: i32, len: i32, f: f32) -> (i32, i32) {
    let a = (from as f32 * f).ceil() as i32;
    let b = ((from + len) as f32 * f).ceil() as i32;
    (a, (b - a).max(1))
}

fn scale_rect((x, y, w, h): (i32, i32, i32, i32), f: f32) -> (i32, i32, i32, i32) {
    let (x, w) = span(x, w, f);
    let (y, h) = span(y, h, f);
    (x, y, w, h)
}

/// A template scaled by `f`, nearest pixel (pixel art stays pixel art), coloured.
fn scaled(s: &Sprite, f: f32, tint: Option<u32>) -> Pic {
    let (w, h) = ((s.w as f32 * f).round() as i32, (s.h as f32 * f).round() as i32);
    let mut p = Pic::new(w, h, 0);
    // The template column of each screen column, worked out once (a front is half a million pixels at the Shelf look's
    // size).
    let cols: Vec<u32> = (0..w).map(|x| ((x as f32 / f) as u32).min(s.w - 1)).collect();
    for y in 0..h {
        let sy = ((y as f32 / f) as u32).min(s.h - 1);
        let src = &s.px[(sy * s.w) as usize..((sy + 1) * s.w) as usize];
        let dst = &mut p.px[(y * w) as usize..((y + 1) * w) as usize];
        for (d, &sx) in dst.iter_mut().zip(&cols) {
            let px = src[sx as usize];
            if px >> 24 != 0 {
                *d = 0xff00_0000 | colour(px, tint);
            }
        }
    }
    p
}

type Made = Vec<((usize, u32, Option<u32>), Pic)>;

thread_local! {
    /// The templates `template_scaled` keeps.
    static MADE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Lets go of the scaled templates this thread keeps (`template_scaled`); the next case of a kind makes its own again.
/// For a host that needs the memory for something else now (a game about to start).
pub fn forget_templates() {
    MADE.with(|m| m.borrow_mut().clear());
}

/// How many scaled templates this thread keeps, for tests and diagnostics.
pub fn templates_kept() -> usize {
    MADE.with(|m| m.borrow().len())
}

/// `scaled` for a case's own template (`Medium::pics`, decoded once for the program's life): every case of a kind at
/// one size and tint starts from the same picture, so the last few are kept and copied (the Cabinet made it anew for
/// each case it pulled out: 2-3 ms of a move on the H700 at 720x720, 14.11.). Only `'static` templates: the key is
/// where the template lives.
fn template_scaled(s: &'static Sprite, f: f32, tint: Option<u32>) -> Pic {
    let key = (s as *const Sprite as usize, f.to_bits(), tint);
    if let Some(p) = MADE.with(|m| m.borrow().iter().find(|(k, _)| *k == key).map(|(_, p)| p.clone())) {
        return p;
    }
    let p = scaled(s, f, tint);
    MADE.with(|m| {
        let mut m = m.borrow_mut();
        // A spine and a front of a few kinds and sizes: the Shelf look's and the Cabinet's, out and on the shelf.
        if m.len() >= 8 {
            m.remove(0);
        }
        m.push((key, p.clone()));
    });
    p
}

/// A picture scaled by `k`, nearest pixel (pixel art stays pixel art): the props at the Shelf look's scale.
pub fn rescaled(p: &Pic, k: f32) -> Pic {
    let (w, h) = ((p.w as f32 * k).round() as i32, (p.h as f32 * k).round() as i32);
    let mut out = Pic::new(w, h, 0);
    for y in 0..out.h {
        let sy = ((y as f32 / k) as i32).min(p.h - 1);
        for x in 0..out.w {
            out.px[(y * out.w + x) as usize] = p.px[(sy * p.w + ((x as f32 / k) as i32).min(p.w - 1)) as usize];
        }
    }
    out
}

/// A label's paper in `color`: a little lighter at the top, darker at the bottom, its edges catching the light.
fn paper(p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32), color: u32) {
    for row in 0..h {
        let k = 1.05 - 0.13 * row as f32 / (h - 1).max(1) as f32;
        let c = scale(color, k);
        p.fill(x, y + row, w, 1, 0xff00_0000 | c);
    }
    // A printed label's edge: a thin darker line around it, its top catching the light.
    p.tint(x, y, w, 1, 0x000000, 70);
    p.tint(x, y + h - 1, w, 1, 0x000000, 80);
    p.tint(x, y, 1, h, 0x000000, 60);
    p.tint(x + w - 1, y, 1, h, 0x000000, 80);
    p.tint(x + 1, y + 1, w - 2, 1, 0xffffff, 50);
}

fn scale(c: u32, k: f32) -> u32 {
    let ch = |s: u32| (((c >> s & 0xff) as f32 * k).round().clamp(0.0, 255.0) as u32) << s;
    ch(16) | ch(8) | ch(0)
}

fn tint_of(m: Medium, look: Look) -> Option<u32> {
    m.is_cardboard().then_some(look.color)
}

/// The spine of a game's case standing on the shelf, `k` times its shelf size: the template, the label in the
/// cover's colour with the title read top to bottom, the band (on cases that have one) in the cover's accent.
pub fn spine(text: &mut Text, m: Medium, k: f32, look: Look, title: &str) -> Pic {
    // 24 px, or 21 on a narrow label (the Game Boy's, the thin jewel case's): the two sizes the shelf has always used,
    // so a new spine finds its letters drawn already. Bigger (a case out of the shelf) at the nearest size the app
    // paints anyway, never past the label.
    spine_with(text, m, k, look, title, spine_size(m, k))
}

/// The width and height of the picture `spine` and `photo_spine` make at `k` times the shelf size, worked out the way
/// they scale the template's picture, without decoding the PNGs.
pub fn spine_pic_size(m: Medium, k: f32) -> (i32, i32) {
    let t = m.template();
    let f = shelf_scale() * k;
    let png = PNGS[m.index()].0;
    let (w, h) = if png.len() >= 24 && &png[..8] == b"\x89PNG\r\n\x1a\n" && &png[12..16] == b"IHDR" {
        (u32::from_be_bytes([png[16], png[17], png[18], png[19]]), u32::from_be_bytes([png[20], png[21], png[22], png[23]]))
    } else {
        let (spine, _) = m.pics();
        (spine.w, spine.h)
    };
    let at = f / t.res as f32;
    ((w as f32 * at).round() as i32, (h as f32 * at).round() as i32)
}

/// The title size `spine` writes at for `k` times the shelf size (the photo spines write at the same).
pub fn spine_size(m: Medium, k: f32) -> f32 {
    let (_, _, w, _) = m.template().at(m.template().spine_label, shelf_scale() * k);
    (if (w as f32 / k) < 25.0 { 21.0 } else { 24.0 }) * k
}

/// The sizes a spine's title is written in: the ones the app paints anyway, so a spine made in a frame draws no
/// letters of its own (tests/shelf_moves.rs).
const SPINE_PX: [u32; 8] = [21, 24, 28, 30, 37, 44, 50, 67];
/// Below them, in every font, when a title fits no other way (`spine_fit`): one size step and a second before a name is
/// cut. Barlow Condensed and the pixel font read at both (the Brick's Nintendo 64 spines, 2026-11-07: "Conker's B…",
/// "Super Sma…" with room for the whole name two steps down).
const STEP_DOWN_PX: [u32; 2] = [18, 16];

/// The title size for a spine label `w` pixels across: the largest of `SPINE_PX` up to `want` whose letters, capitals
/// to descenders, still fit across the label with a little paper on both sides; 21 at the least.
pub fn spine_px(w: i32, want: f32) -> u32 {
    SPINE_PX
        .into_iter()
        .rev()
        .find(|&s| s as f32 <= want + 0.5 && (s as f32 * 0.86).round() as i32 <= w - 6)
        .unwrap_or(SPINE_PX[0])
}

/// `spine` with the title at `want` pixels or the nearest size below it that fits the label (`spine_px`): the Shelf
/// look's spines, whose title follows Settings → Text size.
pub fn spine_with(text: &mut Text, m: Medium, k: f32, look: Look, title: &str, want: f32) -> Pic {
    text.literal(|text| {
    // A home-made case has no printed spine: its own plain colour, the name on tape (or on the insert of a disc case).
    let look = if look.tape { look } else { spine_print(m).map_or(look, |(paper, band)| Look { color: paper.unwrap_or(look.color), band, ..look }) };
    let t = m.template();
    let f = shelf_scale() * k;
    let (spine, _) = m.pics();
    let mut p = template_scaled(spine, f / t.res as f32, tint_of(m, look));
    card_edge(&mut p, m, f);
    if let Some(band) = t.band {
        let (x, y, w, h) = t.at(band, f);
        paper(&mut p, (x, y, w, h), look.band);
        if m == Medium::N64 {
            n64_badge(&mut p, (x, y, w, h));
        }
    }
    let (x, y, w, h) = t.at(t.spine_label, f);
    paper(&mut p, (x, y, w, h), look.color);
    let pad = (4.0 * k).round() as i32;
    let (lines, px, face) = spine_fit(text, title, w, h - 2 * pad, want);
    note_spine(m, title, &lines, px);
    if look.tape {
        crate::tape_label::on_spine(text, &mut p, (x, y, w, h), title, &lines, (px, face), !is_disc_case(m));
        return p;
    }
    let ink = ink_on(look.color);
    match lines.as_slice() {
        [one] => art::spine_title(text, &mut p, face, one, px, x, w, y + pad, h - 2 * pad, ink),
        // Two lines across a thick spine: the first at the right (the top of the letters faces right), as printed.
        // The halves of a name are not words to translate.
        [first, second] => {
            let translating = text.translating();
            text.set_translate(false);
            art::spine_title(text, &mut p, face, first, px, x + w / 2, w - w / 2, y + pad, h - 2 * pad, ink);
            art::spine_title(text, &mut p, face, second, px, x, w / 2, y + pad, h - 2 * pad, ink);
            text.set_translate(translating);
        }
        _ => {}
    }
    p
    })
}

// ---- real spines (ScreenScraper's `box-2D-side`, docs/SCREENSCRAPER.md) -----------------------------------------------

/// The longest side a spine photo is kept at once read (`upright_spine`): the largest spine the app paints (a
/// selected case's, a few hundred pixels long) needs no more, and a frame that makes a spine reads at most this much.
pub const SPINE_PHOTO_EDGE: u32 = 400;

/// The colour of the cardboard round a real spine photo (`photo_spine`): a dark neutral grey.
const PHOTO_FRAME: u32 = 0x2c2c2e;

/// A spine photo standing as the shelf's spines stand, its title read top to bottom: one that lies (ScreenScraper keeps
/// the SNES's and the N64's lying, their title left to right) turned a quarter clockwise, then box-filtered to at most
/// [`SPINE_PHOTO_EDGE`] long. None for a picture that is no spine (less than three times as long as it is thick).
pub fn upright_spine(img: &Image) -> Option<Image> {
    if img.w == 0 || img.h == 0 {
        return None;
    }
    let (long, thick) = (img.w.max(img.h), img.w.min(img.h));
    if long < thick * 3 {
        return None;
    }
    let turned;
    let img = if img.w > img.h {
        // A quarter clockwise: the photo's left end goes to the top, its top to the right (where the letters' tops face).
        let (w, h) = (img.h, img.w);
        let mut px = vec![0u32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                px[(y * w + x) as usize] = img.px[((img.h - 1 - x) * img.w + y) as usize];
            }
        }
        turned = Image { w, h, px };
        &turned
    } else {
        img
    };
    if img.h <= SPINE_PHOTO_EDGE {
        return Some(Image { w: img.w, h: img.h, px: img.px.clone() });
    }
    let h = SPINE_PHOTO_EDGE;
    let w = ((img.w as u64 * h as u64).div_ceil(img.h as u64) as u32).max(1);
    Some(resample(img, (0.0, 0.0, img.w as f32, img.h as f32), w, h))
}

/// The part `(x, y, w, h)` of `img` (in its pixels, fractions allowed) box-filtered to `tw` x `th`.
fn resample(img: &Image, (sx, sy, sw, sh): (f32, f32, f32, f32), tw: u32, th: u32) -> Image {
    let (tw, th) = (tw.max(1), th.max(1));
    let mut px = Vec::with_capacity((tw * th) as usize);
    let span = |o: f32, len: f32, n: u32, i: u32, max: u32| {
        let a = (o + len * i as f32 / n as f32).floor().max(0.0) as u32;
        let b = ((o + len * (i + 1) as f32 / n as f32).ceil() as u32).clamp(a + 1, max.max(a + 1));
        (a.min(max - 1), b.min(max))
    };
    for ty in 0..th {
        let (y0, y1) = span(sy, sh, th, ty, img.h);
        for tx in 0..tw {
            let (x0, x1) = span(sx, sw, tw, tx, img.w);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                for &p in &img.px[(y * img.w + x0) as usize..(y * img.w + x1) as usize] {
                    r += p >> 16 & 0xff;
                    g += p >> 8 & 0xff;
                    b += p & 0xff;
                    n += 1;
                }
            }
            let n = n.max(1);
            px.push((r / n) << 16 | (g / n) << 8 | b / n);
        }
    }
    Image { w: tw, h: th, px }
}

/// Where a spine photo goes on a spine made at `k` times its shelf size: the printed part, band and label together,
/// below the top a case sticker uses; on pocket-ui's own cases only the label (their band in the system's colour stays).
pub fn spine_photo_rect(m: Medium, k: f32) -> (i32, i32, i32, i32) {
    let t = m.template();
    let f = shelf_scale() * k;
    let (lx, ly, lw, lh) = t.at(t.spine_label, f);
    match t.band {
        // pocket-ui's own case: only its label (its band in the system's colour stays).
        _ if m.is_generic() => (lx, ly, lw, lh),
        Some(band) => {
            let (bx, by, bw, bh) = t.at(band, f);
            let (x0, y0) = (lx.min(bx), ly.min(by));
            (x0, y0, (lx + lw).max(bx + bw) - x0, (ly + lh).max(by + bh) - y0)
        }
        // A plastic case whose paper insert runs the spine's whole height (DS, 3DS, PlayStation, DVD cases): from as
        // near the top as the sides, so the case's own drawn head never stands over the real one.
        None => {
            let top = lx.min(ly);
            (lx, top, lw, ly + lh - top)
        }
    }
}

/// An upright spine photo fitted whole into `w` x `h` (never cut, never stretched): as large as fits
/// with its shape kept, centred, the rest of the spine carrying on the photo's own edge tones (each row's at the sides,
/// each column's above and below, [`edge_tones`]), so it reads as the box's printed card. None only for an empty picture
/// or spine.
pub fn spine_photo_fit(img: &Image, w: i32, h: i32) -> Option<Image> {
    if img.w == 0 || img.h == 0 || w <= 0 || h <= 0 {
        return None;
    }
    let (iw, ih) = (img.w as u64, img.h as u64);
    let (fw, fh) = if iw * h as u64 > ih * w as u64 {
        (w as u32, ((ih * w as u64) / iw).clamp(1, h as u64) as u32)
    } else {
        (((iw * h as u64) / ih).clamp(1, w as u64) as u32, h as u32)
    };
    let body = resample(img, (0.0, 0.0, img.w as f32, img.h as f32), fw, fh);
    if (fw, fh) == (w as u32, h as u32) {
        return Some(body);
    }
    // The room beside (or above and below) the photo carries on each row's (column's) own edge tone: a two-tone spine
    // (a light logo band over a dark body, a disc case's) keeps its tones out to the slot's sides instead of one grey
    // averaged from all its edges (a look at the disc spines, 03.12.2026). Nothing of the photo is stretched.
    let (ox, oy) = ((w as u32 - fw) / 2, (h as u32 - fh) / 2);
    let sideways = fw < w as u32;
    let (near, far) = if sideways { edge_tones(img, fh, false) } else { edge_tones(img, fw, true) };
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h as u32 {
        for x in 0..w as u32 {
            let (bx, by) = (x.wrapping_sub(ox), y.wrapping_sub(oy));
            px[(y * w as u32 + x) as usize] = if bx < fw && by < fh {
                body.px[(by * fw + bx) as usize]
            } else if sideways {
                if x < ox { near[by.min(fh - 1) as usize] } else { far[by.min(fh - 1) as usize] }
            } else if y < oy {
                near[bx.min(fw - 1) as usize]
            } else {
                far[bx.min(fw - 1) as usize]
            };
        }
    }
    Some(Image { w: w as u32, h: h as u32, px })
}

/// The tones a spine photo's edges carry on beside it, `n` of them along each edge (left and right, or with `across`
/// top and bottom). A real photo's outermost pixels are often a cut line or a sliver of the front cover's art
/// (ScreenScraper's Animal Crossing: two green columns beside a black band, Patapon: an orange one beside white), and a
/// logo's box can end a pixel or two short of the edge (the PS2's PlayStation box); at the size the shelf keeps a photo
/// ([`SPINE_PHOTO_EDGE`], a 55 px spine is 33 px there) no fixed inset misses both. So of the four pixels nearest the
/// edge, each tone comes from the two neighbours that agree best (the inner pair on a tie), then the middle of the tones
/// around it along the edge (about a seventh of its length), so a logo that runs to the edge or its box ending a pixel
/// short of it doesn't pull out into streaks or blocks while a band's edge stays sharp (real disc spines, a look,
/// 04.12.2026).
fn edge_tones(img: &Image, n: u32, across: bool) -> (Vec<u32>, Vec<u32>) {
    let (thick, long) = if across { (img.h, img.w) } else { (img.w, img.h) };
    // Each side looks only at its own half of a very thin photo.
    let k = (thick / 2).clamp(1, 4);
    let side = |from: u32, inward: bool| {
        let strip = if across {
            resample(img, (0.0, from as f32, long as f32, k as f32), n, k)
        } else {
            resample(img, (from as f32, 0.0, k as f32, long as f32), k, n)
        };
        let tones: Vec<u32> = (0..n)
            .map(|i| {
                // The k pixels across the edge at i, from the edge inward.
                let at = |d: u32| {
                    let d = if inward { d } else { k - 1 - d };
                    strip.px[if across { d * n + i } else { i * k + d } as usize]
                };
                let diff = |d: u32| -> u32 { [16, 8, 0].iter().map(|s| (at(d) >> s & 0xff).abs_diff(at(d + 1) >> s & 0xff)).sum() };
                // The innermost pair within a small step of the best agreement (two blacks a shade apart are a tie).
                let pairs = k.saturating_sub(1);
                let least = (0..pairs).map(diff).min().unwrap_or(0);
                let d = (0..pairs).rev().find(|&d| diff(d) <= least + 24).unwrap_or(0);
                let (a, b) = (at(d), at((d + 1).min(k - 1)));
                [16, 8, 0].iter().map(|s| ((a >> s & 0xff) + (b >> s & 0xff)) / 2 << s).sum::<u32>()
            })
            .collect();
        // Over about a seventh of the spine's length: a logo's box (the PS2's PlayStation box, some 6 % of it) reaching
        // within a pixel of the edge is outvoted beside the photo, a longer band keeps its sharp step.
        median_along(&tones, (n as usize * 7 / 100).max(3))
    };
    (side(0, true), side(thick - k, false))
}

/// Each tone replaced by the middle one, by brightness, of the `2k + 1` around it (fewer only when there are fewer): always
/// a tone the photo has, never a blend of several (a per-channel middle of red, blue and white rows made a violet one beside
/// Gran Turismo 4's stripes). At the ends the window moves inward instead of shrinking, so a
/// mark near an end is outvoted as well as one in the middle.
fn median_along(tones: &[u32], k: usize) -> Vec<u32> {
    const MAX: usize = 63;
    let n = tones.len();
    if n == 0 {
        return Vec::new();
    }
    let mut len = k.min(MAX / 2).saturating_mul(2).saturating_add(1).min(n);
    if len % 2 == 0 {
        len -= 1;
    }
    let luma = |c: u32| (c >> 16 & 0xff) * 299 + (c >> 8 & 0xff) * 587 + (c & 0xff) * 114;
    (0..n)
        .map(|i| {
            let lo = i.saturating_sub(len / 2).min(n - len);
            let mut win = [(0u32, 0u32); MAX];
            for (d, &c) in win.iter_mut().zip(&tones[lo..lo + len]) {
                *d = (luma(c), c);
            }
            let win = &mut win[..len];
            win.sort_unstable();
            win[len / 2].1
        })
        .collect()
}

/// A spine with ScreenScraper's photo of the real one (`photo`, from [`upright_spine`]) in its printed part
/// ([`spine_photo_rect`]), whole ([`spine_photo_fit`]): the case's template, edge and top as on a painted spine, the photo
/// instead of the print, and nothing written over it (the real spine has its own printed title; ours
/// over it read as text on text; the selected game's name stands large above the shelf anyway).
pub fn photo_spine(m: Medium, k: f32, look: Look, photo: &Image) -> Option<Pic> {
    let (px_, py, pw, ph) = spine_photo_rect(m, k);
    let fitted = spine_photo_fit(photo, pw, ph)?;
    // The case round a real spine in a neutral dark grey, not the cover's colour (a red or yellow
    // frame round a green spine has nothing to do with the box); a plastic case keeps its own plastic.
    let look = Look { color: PHOTO_FRAME, band: PHOTO_FRAME, ..look };
    let t = m.template();
    let f = shelf_scale() * k;
    let (spine, _) = m.pics();
    let mut p = template_scaled(spine, f / t.res as f32, tint_of(m, look));
    card_edge(&mut p, m, f);
    p.changed();
    for y in 0..ph.min(p.h - py) {
        for x in 0..pw.min(p.w - px_) {
            let (dx, dy) = (px_ + x, py + y);
            if dx >= 0 && dy >= 0 {
                p.px[(dy * p.w + dx) as usize] = 0xff00_0000 | fitted.px[(y * pw + x) as usize];
            }
        }
    }
    Some(p)
}

/// See [`note_spine`]: with it set the spines are made one after the other (`shelf_bake::helpers`), its lines have an order.
pub const SPINE_LINES_ENV: &str = "POCKETUI_SPINE_LINES";

/// What a spine shows of a title, for tests/spine_names.rs: `POCKETUI_SPINE_LINES` names the file the spines made go to
/// (title, size, lines, case), appended to.
fn note_spine(m: Medium, title: &str, lines: &[String], px: u32) {
    use std::io::Write;
    let Some(path) = std::env::var_os(SPINE_LINES_ENV) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{title}\t{px}\t{}\t{m:?}", lines.join("|"));
    }
}

/// What a front without a cover shows of its title, for tests/spine_names.rs: `POCKETUI_FRONT_LINES` names the file the
/// fronts made go to (title, size, lines), appended to.
pub(crate) fn note_front(title: &str, lines: &[String], px: u32) {
    use std::io::Write;
    let Some(path) = std::env::var_os("POCKETUI_FRONT_LINES") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{title}\t{px}\t{}", lines.join("|"));
    }
}

/// The cut edge of a cardboard box: one template pixel all round in the same warm grey on every box, whatever its
/// print. A box in the cover's colour has its edge in that colour otherwise, so a dark one melted into the dark page and
/// looked smaller than a white one beside it ("same platform, different sizes?").
const CARD_EDGE: u32 = 0x8a8074;

fn card_edge(p: &mut Pic, m: Medium, f: f32) {
    if !m.is_cardboard() {
        return;
    }
    let e = (f.round() as i32).max(1);
    let (w, h) = (p.w, p.h);
    for (x, y, ew, eh) in [(0, 0, w, e), (0, h - e, w, e), (0, 0, e, h), (w - e, 0, e, h)] {
        p.fill(x, y, ew, eh, 0xff00_0000 | CARD_EDGE);
    }
}

/// The printed spine a system's cases share, whatever the game (paper, band; no paper = the cover's own colour): the
/// band at the top reads the same on every box of the system. The Super Nintendo's, the Game Boy's and the Game Boy
/// Advance's spine in the cover's colour under the system's band (they were printed grey and white on every box, as the
/// real ones; a shelf of them was a white or grey wall, on the R36S); the Nintendo 64's the same
/// with the red block at its top that carries the white logo square (US boxes; `n64_badge`); the NES's black box; and
/// the PS2 case's black insert spine.
fn spine_print(m: Medium) -> Option<(Option<u32>, u32)> {
    match m {
        Medium::Snes => Some((None, 0x7a6cb0)),
        Medium::N64 => Some((None, 0xd0101a)),
        Medium::Nes => Some((Some(0x101012), 0xb3141c)),
        Medium::Gb => Some((None, 0x2d2f6e)),
        Medium::Gba => Some((None, 0x463f96)),
        // The PS2's insert: a black spine whatever the cover, a neutral block at its top (no logo).
        Medium::Ps2 => Some((Some(0x111114), 0x2a2a2e)),
        // The 3DS's retail insert: crisp white paper under the white case's red-accented header.
        Medium::N3ds => Some((Some(0xf2f2f0), 0xce2828)),
        _ => None,
    }
}

/// The white square in the red block of an N64 box's spine (where the logo is printed; plain here), `band` its block.
fn n64_badge(p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32)) {
    let side = (h * 3 / 4).min(w - 2).max(2);
    let (sx, sy) = (x + (w - side) / 2, y + (h - side) / 2);
    p.fill(sx, sy, side, side, 0xfff4f4f0);
    // The logo's colours as two blocks (green and blue), no lettering.
    let q = (side / 3).max(1);
    p.fill(sx + q / 2, sy + side - q - q / 2, q, q, 0xff1f9a3a);
    p.fill(sx + side - q - q / 2, sy + side - q - q / 2, q, q, 0xff2742b0);
}

/// A cardboard box's front over its cover: the tuck flap's fold a little in from the top edge and the corners rubbed
/// light, `f` screen pixels a template pixel.
fn box_wear(p: &mut Pic, f: f32) {
    let e = (f.round() as i32).max(1);
    let fold = 2 * e + e / 2;
    p.tint(e, fold, p.w - 2 * e, (e / 2).max(1), 0xffffff, 70);
    p.tint(e, fold + (e / 2).max(1), p.w - 2 * e, (e / 2).max(1), 0x000000, 50);
    for (cx, cy) in [(0, 0), (p.w - 1, 0), (0, p.h - 1), (p.w - 1, p.h - 1)] {
        for i in 0..3 * e {
            for j in 0..3 * e - i {
                let x = if cx == 0 { i } else { cx - i };
                let y = if cy == 0 { j } else { cy - j };
                p.blend(x, y, 0xe8e2d8, 90);
            }
        }
    }
}

/// A title's main part and its subtitle (" - ", ": "), None when it has none.
fn main_title(title: &str) -> Option<(&str, &str)> {
    let (cut, sep) = [" - ", ": "].iter().filter_map(|sep| title.find(sep).map(|i| (i, sep.len()))).min()?;
    let (main, sub) = (title[..cut].trim(), title[cut + sep..].trim());
    (main.len() >= 3 && !sub.is_empty()).then_some((main, sub))
}

/// A title's main part is the one that tells games apart when it ends in a number ("Donkey Kong Country 3", "Final
/// Fantasy VII"); otherwise the subtitle does ("Ocarina of Time", "Super Circuit").
fn main_is_numbered(main: &str) -> bool {
    let last = main.split_whitespace().next_back().unwrap_or("");
    last.chars().all(|c| c.is_ascii_digit()) && !last.is_empty()
        || last.len() >= 2 && last.chars().all(|c| matches!(c, 'I' | 'V' | 'X'))
}

/// The parts of a "Series - Subtitle" name that tell the games apart, best first (`spine_fit` rung 5, and a search
/// result's row, `title_block::row`): the subtitle, or the main part when it ends in a number (then the subtitle
/// after it). A main part alone would stand for every game of its series, so it is not shown for a subtitle that does
/// not fit: that is cut instead. Empty for a name without a subtitle.
pub fn telling_parts(title: &str) -> Vec<&str> {
    main_title(title)
        .map(|(main, sub)| {
            let sub_bare = sub.strip_prefix("The ").map(str::trim).filter(|r| !r.is_empty());
            let numbered = main_is_numbered(main);
            let mut v = if numbered { vec![main, sub] } else { vec![sub] };
            v.extend(sub_bare);
            // A numbered main part that fits no way loses its first words, not its number: "Kong Country 3", "Mario
            // Advance 4" (cut it, and "Donkey Kong Countr…" would stand for two games).
            if numbered {
                v.extend(main.match_indices(' ').map(|(i, _)| main[i + 1..].trim()).filter(|t| t.contains(' ')));
            }
            v
        })
        .unwrap_or_default()
}

/// A candidate for the spine: its text and, for the whole title with a subtitle, the main part and the subtitle (they
/// may stand on two lines of their own, without the dash).
type Cand<'a> = (&'a str, Option<(&'a str, &'a str)>);

/// How a title goes on a spine label `thick` pixels across and `len` long, at most `want` pixels: its lines (one, or
/// two across a spine thick enough) and their size. Until it fits, in this order (a title cut short on the Brick's
/// Nintendo 64 shelf, 2026-11-07: "Conker's B…", "Super Sma…", "The Legend…" twice, "Mario Kar…" three times):
/// 1. the whole title: a little smaller (seven tenths of `want`); on two lines, a subtitle on a line of its own without
///    its dash; smaller still, down to 21 px (it still reads);
/// 2. in a font wider than Barlow Condensed (Theme → Font: Pixel), the same in Barlow Condensed (`Face::Narrow`);
/// 3. the whole title one size step down and another (`STEP_DOWN_PX`, 18 and 16);
/// 4. the title without its leading "The";
/// 5. the part of a "Series - Subtitle" or "Series: Subtitle" name that tells the games apart (the subtitle, "Ocarina
///    of Time"; the main part when it ends in a number, "Donkey Kong Country 3", then the subtitle, then the main part
///    without its first words, "Kong Country 3"), each by the same steps;
/// 6. only then cut short with "…", at 16 px, the first of those parts, in the narrowest face (trailer frames, 2026-10-29: "Donkey Kon…" on a spine with room).
///
/// The face is the third value.
pub fn spine_fit(text: &mut Text, title: &str, thick: i32, len: i32, want: f32) -> (Vec<String>, u32, crate::text::Face) {
    use crate::text::Face;
    // As thick as the case: the design's sizes whatever Settings → Text size says (`type_scale`).
    let _fixed = crate::type_scale::fixed();
    let wide = text.style() != crate::font_style::FontStyle::Barlow;
    let faces: &[Face] = if wide { &[Face::Title, Face::Narrow] } else { &[Face::Title] };
    let split = main_title(title);
    let bare = title.strip_prefix("The ").map(str::trim).filter(|r| !r.is_empty());
    let parts = telling_parts(title);
    let mut stages: Vec<Vec<Cand>> = vec![vec![(title, split)]];
    stages.extend(bare.map(|b| vec![(b, None)]));
    stages.push(parts.iter().map(|&t| (t, None)).collect());
    for stage in &stages {
        for &cand in stage {
            for &face in faces {
                if let Some((lines, px)) = spine_place(text, face, cand, thick, len, want, false) {
                    return (lines, px, face);
                }
            }
            for &face in faces {
                if let Some((lines, px)) = spine_place(text, face, cand, thick, len, want, true) {
                    return (lines, px, face);
                }
            }
        }
    }
    // Only then cut short: the part that tells the games apart, at the least size.
    let (s, face) = (STEP_DOWN_PX[STEP_DOWN_PX.len() - 1], faces[faces.len() - 1]);
    let short = parts.first().copied().unwrap_or(title);
    (vec![text.fit(face, s, short, len)], s, face)
}

/// `spine_fit`'s rung for one candidate in `face` without the cut: `None` when it fits no way. `down`: the sizes of
/// `STEP_DOWN_PX` (one line, or two across a spine thick enough for them), else the sizes down to 21.
#[allow(clippy::too_many_arguments)]
fn spine_place(text: &mut Text, face: crate::text::Face, (t, split): Cand, thick: i32, len: i32, want: f32, down: bool) -> Option<(Vec<String>, u32)> {
    let across = |s: u32| (s as f32 * 0.86).round() as i32;
    // The halves of a name are measured as they are (they are not words to translate, `spine_with`).
    let two_lines = |text: &mut Text, s: u32| -> Option<Vec<String>> {
        if 2 * across(s) + 2 > thick - 2 {
            return None;
        }
        // The whole title on two lines: a subtitle on a line of its own, without its dash.
        let lines = match split {
            Some((main, sub)) => vec![main.to_string(), sub.to_string()],
            // A short number at its end goes down with the word before it (`title_block::bind_number`).
            None => {
                let wrapped = text.wrap(face, s, t, len);
                crate::title_block::bind_number(text, face, s, wrapped, len)
            }
        };
        // Two lines of whole words: a word broken in pieces would not read.
        let whole = split.is_some() || lines.join(" ") == t.split_whitespace().collect::<Vec<_>>().join(" ");
        let translating = text.translating();
        text.set_translate(false);
        let fits = lines.iter().all(|l| text.width(face, s, l) <= len);
        text.set_translate(translating);
        (lines.len() == 2 && whole && fits).then_some(lines)
    };
    if down {
        // The sizes that fit across the label; on a label too narrow for any, the least.
        let mut steps: Vec<u32> = STEP_DOWN_PX.into_iter().filter(|&s| across(s) <= thick - 6).collect();
        if steps.is_empty() {
            steps.push(STEP_DOWN_PX[STEP_DOWN_PX.len() - 1]);
        }
        for s in steps {
            if text.width(face, s, t) <= len {
                return Some((vec![t.to_string()], s));
            }
            if let Some(lines) = two_lines(text, s) {
                return Some((lines, s));
            }
        }
        return None;
    }
    // The sizes that fit across the label, largest first (the smallest of all on a label too narrow for any).
    let mut sizes: Vec<u32> = SPINE_PX.into_iter().rev().filter(|&s| s as f32 <= want + 0.5 && across(s) <= thick - 6).collect();
    if sizes.is_empty() {
        sizes.push(SPINE_PX[0]);
    }
    let near = (want * 0.7).max(SPINE_PX[0] as f32);
    let (big, small): (Vec<u32>, Vec<u32>) = sizes.iter().partition(|&&s| s as f32 >= near - 0.5);
    let one = |text: &mut Text, list: &[u32]| list.iter().copied().find(|&s| text.width(face, s, t) <= len);
    if let Some(s) = one(text, &big) {
        return Some((vec![t.to_string()], s));
    }
    for &s in &sizes {
        if let Some(lines) = two_lines(text, s) {
            return Some((lines, s));
        }
    }
    one(text, &small).map(|s| (vec![t.to_string()], s))
}

/// The size a case's front is made at for `k` times its shelf size.
pub fn front_size(m: Medium, k: f32) -> (i32, i32) {
    let t = m.template();
    let f = shelf_scale() * k;
    ((t.front.0 as f32 * f).round() as i32, (t.front.1 as f32 * f).round() as i32)
}

/// Where the cover sits on the front made at `k` times the shelf size: (x, y, width, height).
pub fn label_rect(m: Medium, k: f32) -> (i32, i32, i32, i32) {
    m.template().at(m.template().front_label, shelf_scale() * k)
}

/// Where a spine made at `k` times its shelf size has its title's label: (x, y, width, height). Above it is the
/// spine's top, where a case sticker goes (`case_stickers::on_spine`).
pub fn spine_label_rect(m: Medium, k: f32) -> (i32, i32, i32, i32) {
    m.template().at(m.template().spine_label, shelf_scale() * k)
}

/// The front of a case, `k` times its shelf size: the cover (`cover`, already `cabinet_art::cover_fit` to the
/// size of `label_rect`) in the case, or a plain label with the console (`art`) and the title. pocket-ui's own case
/// (`Medium::is_generic`) has a band at the top in the system's colour (`look.band`) with its console and `system`, its
/// name.
#[allow(clippy::too_many_arguments)]
pub fn front(text: &mut Text, m: Medium, k: f32, look: Look, title: &str, cover: Option<&Image>, console: Option<&Sprite>, system: &str) -> Pic {
    let (_, tpl) = m.pics();
    let t = m.template();
    let mut p = template_scaled(tpl, shelf_scale() * k / t.res as f32, tint_of(m, look));
    card_edge(&mut p, m, shelf_scale() * k);
    if let Some(band) = t.front_band {
        system_band(text, &mut p, t.at(band, shelf_scale() * k), look.band, console, system);
    }
    let (lx, ly, lw, lh) = label_rect(m, k);
    match cover {
        Some(img) => {
            let w = lw.min(img.w as i32).min(p.w - lx).max(0) as usize;
            for y in 0..lh.min(img.h as i32).min(p.h - ly) {
                let src = &img.px[(y as u32 * img.w) as usize..][..w];
                let dst = &mut p.px[((ly + y) * p.w + lx) as usize..][..w];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = 0xff00_0000 | s;
                }
            }
        }
        // No box art at all: a plain insert written on by hand (a disc case), or tape across the plain front.
        None if look.tape && is_disc_case(m) => {
            let (ix, iw) = if m == Medium::Ps1 {
                let hinge = (lw - lh).clamp(lw / 10, lw / 6);
                p.changed();
                art::paint_clear_jewel_hinge(&mut p.px, p.w, (lx, ly, hinge, lh), crate::tape_label::INSERT, true);
                (lx + hinge, lw - hinge)
            } else {
                (lx, lw)
            };
            paper(&mut p, (ix, ly, iw, lh), crate::tape_label::INSERT);
            let pad = iw / 10;
            crate::tape_label::write_on(text, &mut p, (ix + pad, ly + lh / 6, iw - 2 * pad, lh * 2 / 3), title, 3);
        }
        None if look.tape => {
            paper(&mut p, (lx, ly, lw, lh), look.color);
            crate::tape_label::on_label(text, &mut p, (lx, ly, lw, lh), title);
        }
        None => {
            let (ix, iw) = if m == Medium::Ps1 {
                let hinge = (lw - lh).clamp(lw / 10, lw / 6);
                p.changed();
                art::paint_clear_jewel_hinge(&mut p.px, p.w, (lx, ly, hinge, lh), look.color, true);
                (lx + hinge, lw - hinge)
            } else {
                (lx, lw)
            };
            art::plain_label(text, &mut p, (ix, ly, iw, lh), look, title, console);
        }
    }
    if m.is_cardboard() {
        box_wear(&mut p, shelf_scale() * k);
    } else {
        // The clear sleeve over the cover.
        art::sheen(&mut p, 18);
    }
    p
}

/// The band of pocket-ui's own case: the system's colour, its console small at the left and its name beside it (as
/// large as the band takes, 21 px at the least, cut with "…" when long).
fn system_band(text: &mut Text, p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32), color: u32, console: Option<&Sprite>, system: &str) {
    text.literal(|text| {
    paper(p, (x, y, w, h), color);
    let pad = (h / 6).max(2);
    let mut tx = x + pad * 2;
    if let Some(s) = console {
        // Its console, fitted to the band's height (nearest pixel, as all pixel art here).
        let ch = h - 2 * pad;
        let cw = (s.w as i32 * ch / s.h.max(1) as i32).min(w / 3);
        if cw > 4 && ch > 4 {
            for yy in 0..ch {
                let sy = (yy as u32 * s.h / ch as u32).min(s.h - 1);
                for xx in 0..cw {
                    let sx = (xx as u32 * s.w / cw as u32).min(s.w - 1);
                    let px = s.px[(sy * s.w + sx) as usize];
                    if px >> 24 != 0 {
                        p.blend(tx + xx, y + pad + yy, px & 0xffffff, px >> 24);
                    }
                }
            }
            tx += cw + pad * 2;
        }
    }
    // Printed on the case: its size follows the case, not Settings → Text size, and is one the app paints anyway (a
    // front made in a frame draws no letters of its own, tests/shelf_moves.rs).
    let _fixed = crate::type_scale::fixed();
    let size = [24u32, 28, 30, 37].into_iter().rev().find(|&s| s as f32 <= h as f32 * 0.6).unwrap_or(24);
    let room = x + w - pad * 2 - tx;
    if room > 20 && !system.is_empty() {
        let name = text.fit(crate::text::Face::Title, size, system, room);
        let ink = ink_on(color);
        let bh = size as i32 * 3 / 2;
        let mut buf = vec![0u32; (room * bh) as usize];
        {
            let mut c = crate::gfx::Canvas::new(&mut buf, room as u32, bh as u32);
            text.draw(&mut c, crate::text::Face::Title, size, 0, size as i32, 0xffffff, &name);
        }
        // The capitals in the band's middle: they are about 0.7 of the size, under 0.3 of it of room in `buf`.
        let top = y + h / 2 - size as i32 * 13 / 20;
        for ty in 0..bh {
            for tx2 in 0..room {
                p.blend(tx + tx2, top + ty, ink, buf[(ty * room + tx2) as usize] & 0xff);
            }
        }
    }
    })
}

/// The smallest a cartridge, card or disc is drawn beside its case (screen pixels).
pub const GAME_MIN: i32 = 48;

/// What is inside a case: it comes out when the case is opened (`game_box`) and goes into the console when the game
/// starts (`app_cabinet.rs`, the launch animation).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Game {
    /// The Super Famicom's and the PAL Super Nintendo's cartridge (rounded top).
    Snes,
    /// The American Super Nintendo's cartridge (the grips at its sides): for a game whose file says USA or Canada.
    SnesUs,
    N64,
    Nes,
    Gb,
    Gbc,
    Gba,
    /// Any other cartridge.
    Cart,
    MegaDrive,
    MasterSystem,
    GameGear,
    /// The PC Engine's HuCard.
    HuCard,
    /// The Neo Geo AES's big black cartridge.
    NeoGeo,
    NeoGeoPocket,
    WonderSwan,
    Lynx,
    /// The small game card of the DS and the Vita.
    Card,
    /// The 3DS's game card (the tab on its side).
    Card3ds,
    /// A memory card: what a game without a medium (a port, a fantasy console's cartridge) comes on.
    Memory,
    /// A CD or DVD, painted round (`cabinet_art::disc`).
    Disc,
    /// The GameCube's 8 cm disc.
    MiniDisc,
    /// The PSP's UMD, painted round (`cabinet_art::umd`).
    Umd,
    /// A 3.5-inch floppy disk: a DOS PC's, an Amiga's, an Atari ST's games (`Game::of`).
    Floppy35,
    /// A 5.25-inch floppy disk: a Commodore 64's (on its 1541 drive), an Apple II's, an X68000's games.
    Floppy525,
    /// A cassette tape: a ZX Spectrum's games (its +2 has the deck built in).
    Tape,
    /// The Famicom Disk System's yellow Quick Disk: it slides flat into the drive's front slot, read window first.
    QuickDisk,
}

/// A cartridge's or card's template: its size and where its label is (template pixels), and whether it is drawn in grey
/// to take the system's plastic (`tint`) or a photo's own colours (`assets/media/game/SOURCES.md`).
struct GameTemplate {
    size: (i32, i32),
    label: (i32, i32, i32, i32),
    tint: bool,
}

// BEGIN GAME TABLE (assets/media/game/tools/table.py)
/// The games' pictures, in the order of `Game::DRAWN`.
#[rustfmt::skip]
const GAME_TEMPLATES: [GameTemplate; 19] = [
    // snes
    GameTemplate { size: (150, 98), label: (10, 2, 130, 46), tint: false },
    // snes-us
    GameTemplate { size: (152, 100), label: (33, 4, 87, 30), tint: false },
    // n64
    GameTemplate { size: (152, 98), label: (40, 6, 72, 70), tint: false },
    // nes
    GameTemplate { size: (136, 152), label: (54, 2, 63, 101), tint: false },
    // gb
    GameTemplate { size: (132, 150), label: (17, 42, 98, 87), tint: false },
    // gbc
    GameTemplate { size: (132, 150), label: (18, 48, 97, 87), tint: false },
    // gba
    GameTemplate { size: (152, 92), label: (19, 20, 116, 61), tint: false },
    // cart
    GameTemplate { size: (108, 135), label: (8, 10, 90, 54), tint: true },
    // md
    GameTemplate { size: (151, 108), label: (27, 43, 99, 48), tint: false },
    // sms
    GameTemplate { size: (152, 96), label: (3, 0, 146, 22), tint: false },
    // gg
    GameTemplate { size: (132, 128), label: (11, 21, 111, 76), tint: false },
    // hucard
    GameTemplate { size: (82, 126), label: (3, 11, 76, 112), tint: false },
    // neogeo
    GameTemplate { size: (137, 101), label: (35, 0, 69, 48), tint: false },
    // ds
    GameTemplate { size: (151, 142), label: (3, 13, 138, 98), tint: false },
    // memory
    GameTemplate { size: (24, 32), label: (3, 8, 18, 21), tint: true },
    // floppy35
    GameTemplate { size: (120, 129), label: (13, 50, 94, 68), tint: false },
    // floppy525
    GameTemplate { size: (142, 142), label: (13, 4, 90, 28), tint: false },
    // tape
    GameTemplate { size: (128, 81), label: (8, 8, 112, 19), tint: false },
    // quickdisk
    GameTemplate { size: (108, 128), label: (9, 76, 85, 29), tint: false },
];

const GAME_PNGS: [&[u8]; 19] = [
    include_bytes!("../assets/media/game/snes.png"),
    include_bytes!("../assets/media/game/snes-us.png"),
    include_bytes!("../assets/media/game/n64.png"),
    include_bytes!("../assets/media/game/nes.png"),
    include_bytes!("../assets/media/game/gb.png"),
    include_bytes!("../assets/media/game/gbc.png"),
    include_bytes!("../assets/media/game/gba.png"),
    include_bytes!("../assets/media/game/cart.png"),
    include_bytes!("../assets/media/game/md.png"),
    include_bytes!("../assets/media/game/sms.png"),
    include_bytes!("../assets/media/game/gg.png"),
    include_bytes!("../assets/media/game/hucard.png"),
    include_bytes!("../assets/media/game/neogeo.png"),
    include_bytes!("../assets/media/game/ds.png"),
    include_bytes!("../assets/media/game/memory.png"),
    include_bytes!("../assets/media/game/floppy35.png"),
    include_bytes!("../assets/media/game/floppy525.png"),
    include_bytes!("../assets/media/game/tape.png"),
    include_bytes!("../assets/media/game/quickdisk.png"),
];

impl Game {
    /// The ones with a picture of their own (the rest stand in for each other, `drawn`, or are painted round).
    const DRAWN: [Game; 19] = [Game::Snes, Game::SnesUs, Game::N64, Game::Nes, Game::Gb, Game::Gbc, Game::Gba, Game::Cart, Game::MegaDrive, Game::MasterSystem, Game::GameGear, Game::HuCard, Game::NeoGeo, Game::Card, Game::Memory, Game::Floppy35, Game::Floppy525, Game::Tape, Game::QuickDisk];
}
// END GAME TABLE

impl Game {
    /// The template it is painted from: its own, or while it has none the one of the nearest kind.
    fn drawn(self) -> Option<usize> {
        let stand_in = match self {
            Game::SnesUs => Game::Snes,
            Game::Gbc => Game::Gb,
            Game::Card3ds => Game::Card,
            Game::MasterSystem | Game::GameGear | Game::HuCard | Game::NeoGeoPocket | Game::WonderSwan | Game::Lynx => Game::Cart,
            g => g,
        };
        Game::DRAWN.iter().position(|g| *g == self).or_else(|| Game::DRAWN.iter().position(|g| *g == stand_in))
    }

    /// What a game of `system` comes on, its file `rom` (a SNES game from the USA on the American cartridge, and every
    /// SNES game when the player named the console "SNES (US console)", `region_pairs::snes_us_look`): the system's own
    /// cartridge where one is drawn, else what its case holds (`Medium::game`).
    pub fn of(system: &str, rom: &str) -> Game {
        match system {
            "snes" | "snesh" | "sfc" | "satellaview" | "sufami" if rom.contains("(USA") || rom.contains("(Canada") || crate::region_pairs::snes_us_look() => Game::SnesUs,
            "gbc" | "gbch" => Game::Gbc,
            "3ds" | "n3ds" => Game::Card3ds,
            "mastersystem" | "sg-1000" | "sg1000" => Game::MasterSystem,
            "gamegear" | "ggh" => Game::GameGear,
            "pcengine" | "tg16" | "turbografx16" | "supergrafx" => Game::HuCard,
            "neogeo" | "neogeoaes" => Game::NeoGeo,
            "ngp" | "ngpc" => Game::NeoGeoPocket,
            "wonderswan" | "wonderswancolor" => Game::WonderSwan,
            "atarilynx" | "lynx" => Game::Lynx,
            "atarijaguar" | "jaguar" => Game::Cart,
            // The Atari 800's cartridge images go into its cartridge slot (`insert_rig`); its disk images and programs keep
            // what its case holds.
            "atari800" if is_cartridge_file(rom) => Game::Cart,
            // Old computers' games came on floppy disks: the size their machine's drive took (`insert_scene` puts it into
            // the drive on the machine's picture).
            "zxspectrum" => Game::Tape,
            "fds" => Game::QuickDisk,
            _ => floppy_of(system).unwrap_or_else(|| Medium::of(system).game()),
        }
    }

    /// A floppy disk (`Floppy35`, `Floppy525`).
    pub fn is_floppy(self) -> bool {
        matches!(self, Game::Floppy35 | Game::Floppy525)
    }

    /// An old computer's floppy disk or tape, or the Famicom Disk System's Quick Disk: it goes into its drive or deck all the
    /// way, and without its own label it has its name written on by hand, as a copied one had (a Quick Disk rewritten at a
    /// shop's disk writer too).
    pub fn is_disk_or_tape(self) -> bool {
        self.is_floppy() || matches!(self, Game::Tape | Game::QuickDisk)
    }

    /// A disc or a UMD: painted round, not from a template.
    pub fn is_round(self) -> bool {
        matches!(self, Game::Disc | Game::MiniDisc | Game::Umd)
    }

    /// A bare optical disc (CD, DVD, GD-ROM, GameCube mini disc) that spins slowly in an open game
    /// box; floppy disks, tapes, cartridges, cards and UMDs in their shell stay still.
    pub fn spins_in_box(self) -> bool {
        matches!(self, Game::Disc | Game::MiniDisc)
    }

    /// The real thing, width x height in millimetres (a disc's diameter).
    pub fn mm(self) -> (f32, f32) {
        match self {
            Game::Snes => (130.0, 86.0),
            Game::SnesUs => (130.0, 84.0),
            Game::N64 => (116.0, 75.0),
            Game::Nes => (120.0, 133.0),
            Game::Gb | Game::Gbc => (57.0, 65.0),
            Game::Gba => (57.0, 35.0),
            Game::Cart => (80.0, 100.0),
            Game::MegaDrive => (112.0, 84.0),
            Game::MasterSystem => (108.0, 69.0),
            Game::GameGear => (68.0, 68.0),
            Game::HuCard => (54.0, 85.0),
            Game::NeoGeo => (185.0, 136.0),
            Game::NeoGeoPocket => (40.0, 46.0),
            Game::WonderSwan => (56.0, 46.0),
            Game::Lynx => (80.0, 56.0),
            Game::Card | Game::Card3ds => (35.0, 33.0),
            Game::Memory => (24.0, 32.0),
            Game::Disc => (120.0, 120.0),
            Game::MiniDisc => (80.0, 80.0),
            Game::Umd => (64.0, 65.0),
            Game::Floppy35 => (90.0, 94.0),
            Game::Floppy525 => (133.0, 133.0),
            Game::Tape => (100.0, 64.0),
            Game::QuickDisk => (76.0, 90.0),
        }
    }

    /// Its size in pixels beside its case `m` drawn `case_h` pixels high: the case's own millimetres to the pixel, so a
    /// Game Boy cartridge is small beside its box and a SNES one big; never under `GAME_MIN` pixels high, so a DS card
    /// still shows its label on a small screen.
    pub fn size_beside(self, m: Medium, case_h: i32) -> (i32, i32) {
        let px_mm = case_h as f32 / m.mm().1;
        let (w, h) = self.mm();
        let k = (px_mm * h).max(GAME_MIN as f32) / h;
        ((w * k).round() as i32, (h * k).round() as i32)
    }

    fn pic(self) -> Option<&'static Sprite> {
        static DECODED: [std::sync::OnceLock<Sprite>; GAME_PNGS.len()] = [const { std::sync::OnceLock::new() }; GAME_PNGS.len()];
        let i = self.drawn()?;
        Some(DECODED[i].get_or_init(|| crate::system_art::decode(GAME_PNGS[i]).unwrap_or(Sprite { w: 1, h: 1, px: vec![0] })))
    }
}

/// The game itself, `h` pixels high: the cartridge or card in its system's plastic with the cover on its label
/// (`cover` is fitted to it here), or the title and the console on a plain label. None for a disc or a UMD, which are
/// painted round (`cabinet_art::disc`).
/// The top `h` pixels of a game's own picture, `w` wide: what shows of it over the top of its case on the shelf (a frozen
/// game, `app_cabinet::ajar_spine`). A cartridge or card fits the width; a disc's rim is cut from the middle of a disc
/// far larger than the case's spine, as a disc's edge looks in its case. None when the game has no picture.
/// `disc`: which disc it is, for a round one.
pub fn game_top(text: &mut Text, (g, disc): (Game, DiscKind), w: i32, h: i32, look: Look) -> Option<Pic> {
    let whole = if g.is_round() {
        disc_pic(text, disc, w * 8, look, "", None)
    } else {
        let sprite = g.pic()?;
        scaled(sprite, (w as f32 / sprite.w.max(1) as f32).max(h as f32 / sprite.h.max(1) as f32), GAME_TEMPLATES[g.drawn()?].tint.then_some(look.plastic))
    };
    let x0 = (whole.w - w).max(0) / 2;
    let first = (0..whole.h).find(|y| (x0..(x0 + w).min(whole.w)).any(|x| whole.px[(y * whole.w + x) as usize] >> 24 != 0)).unwrap_or(0);
    let mut top = Pic::new(w, h, 0);
    for y in 0..h.min(whole.h - first) {
        for x in 0..w.min(whole.w - x0) {
            top.px[(y * w + x) as usize] = whole.px[((y + first) * whole.w + x + x0) as usize];
        }
    }
    Some(top)
}

/// What is in the case of `system`'s game `rom` (`Game::of`), and which disc it is if it is one.
pub fn game_in(system: &str, rom: &std::path::Path) -> (Game, DiscKind) {
    (Game::of(system, &rom.to_string_lossy()), DiscKind::of(system))
}

/// How much of a frozen game shows over its spine at `f` screen pixels a template pixel.
pub fn ajar_peek(f: f32) -> i32 {
    (8.0 * f).round() as i32
}

/// A frozen game's spine on the shelf: the game out of the case by a little, over its top. Nothing is drawn for it: the
/// top of the game's own picture (`game_top`) over the spine's own, which keeps its width and its place.
/// `game` is what is in the case ([`game_in`]), worked out beforehand: this asks for no file name and no region.
pub fn ajar_spine(text: &mut Text, spine: Pic, game: (Game, DiscKind), f: f32, look: Look) -> Pic {
    let peek = ajar_peek(f);
    let Some(top) = game_top(text, game, spine.w - 4, peek, look) else { return spine };
    let mut pic = Pic::new(spine.w, spine.h + peek, 0);
    for y in 0..top.h {
        let row = (y * top.w) as usize;
        pic.px[(y * pic.w + 2) as usize..][..top.w as usize].copy_from_slice(&top.px[row..row + top.w as usize]);
    }
    pic.px[(peek * pic.w) as usize..].copy_from_slice(&spine.px);
    pic
}

pub fn game_pic(text: &mut Text, g: Game, h: i32, look: Look, title: &str, cover: Option<&Image>, console: Option<&Sprite>) -> Option<Pic> {
    game_pic_labelled(text, g, h, look, title, cover, console, None)
}

/// How much finer than its template a real label is made (`real_label::prepare`): four of its pixels a template pixel,
/// so it is scaled down to the screen, sharp, in the game box and the launch alike.
pub const LABEL_DETAIL: i32 = 4;

/// A cartridge's or card's template size and where its label is on it (template pixels): what a real label is made to
/// fit (`real_label::Target`, `LABEL_DETAIL` times finer). None for a disc or a UMD.
pub fn label_cell(g: Game) -> Option<((i32, i32), (i32, i32, i32, i32))> {
    let t = &GAME_TEMPLATES[g.drawn()?];
    Some((t.size, t.label))
}

/// `game_pic` with the game's own label (`real_label::prepare`, the template's label size) printed in place of the
/// cover's art: each of its pixels on one pixel of the template, so it is as coarse as the cartridge round it.
#[allow(clippy::too_many_arguments)]
pub fn game_pic_labelled(text: &mut Text, g: Game, h: i32, look: Look, title: &str, cover: Option<&Image>, console: Option<&Sprite>, label: Option<&Image>) -> Option<Pic> {
    let i = g.drawn()?;
    let sprite = g.pic()?;
    let f = h as f32 / GAME_TEMPLATES[i].size.1 as f32;
    let mut p = scaled(sprite, f, GAME_TEMPLATES[i].tint.then_some(look.plastic));
    let (lx, ly, lw, lh) = scale_rect(GAME_TEMPLATES[i].label, f);
    let (lw, lh) = (lw.min(p.w - lx), lh.min(p.h - ly));
    // Only the label's own flat grey is printed on: its rounded corners (a GBA's, the top of an N64's) stay plastic.
    // Floppy labels are rectangular textured paper, with no plastic inside the rectangle.
    let flat = p.px[((ly + lh / 2) * p.w + lx + lw / 2) as usize];
    let shell: Vec<(usize, u32)> = (ly..ly + lh)
        .flat_map(|y| (lx..lx + lw).map(move |x| (y * p.w + x) as usize))
        .filter(|&i| !g.is_floppy() && p.px[i] != flat)
        .map(|i| (i, p.px[i]))
        .collect();
    let (_, _, tlw, tlh) = GAME_TEMPLATES[i].label;
    match (label.filter(|l| l.w as i32 == tlw * LABEL_DETAIL && l.h as i32 == tlh * LABEL_DETAIL), cover) {
        // The game's own label in its own colours, scaled to the label's place at the screen's resolution (from the
        // label made at `LABEL_DETAIL` times the template, never from a coarser one): its shape is the place's.
        (Some(real), _) => {
            let fitted = real.resized(lw.max(1), lh.max(1));
            for y in 0..lh.min(fitted.h as i32) {
                for x in 0..lw.min(fitted.w as i32) {
                    p.px[((ly + y) * p.w + lx + x) as usize] = 0xff00_0000 | fitted.px[(y as u32 * fitted.w + x as u32) as usize];
                }
            }
        }
        (None, Some(img)) if img.w > 0 && img.h > 0 => {
            // Fit inside the actual recess. Rounded shoulders can cut into the bounding box.
            let img = trim_bands(img);
            let (fw, fh) = img.fit(lw, lh);
            let scale = shell.iter().fold(1.0f32, |scale, &(index, _)| {
                let x = index as i32 % p.w - lx;
                let y = index as i32 / p.w - ly;
                let dx = ((2 * x + 1 - lw).abs() - 1).max(0) as f32 / fw.max(1) as f32;
                let dy = ((2 * y + 1 - lh).abs() - 1).max(0) as f32 / fh.max(1) as f32;
                scale.min(dx.max(dy))
            });
            let fitted = img.resized((fw as f32 * scale) as i32, (fh as f32 * scale) as i32);
            let x = lx + (lw - fitted.w as i32) / 2;
            let y = ly + (lh - fitted.h as i32) / 2;
            // Tint the unused paper from the upper and lower halves of the artwork.
            let paper = fitted.resized(1, 2);
            for row in 0..lh {
                let colour = mix(paper.px[0], paper.px[1], (row * 255 / lh) as u32);
                p.fill(lx, ly + row, lw, 1, 0xff00_0000 | colour);
            }
            for (row, pixels) in fitted.px.chunks_exact(fitted.w as usize).enumerate() {
                let at = ((y + row as i32) * p.w + x) as usize;
                for (dst, src) in p.px[at..at + pixels.len()].iter_mut().zip(pixels) {
                    *dst = 0xff00_0000 | *src;
                }
            }
        }
        // A floppy disk or a tape without its own label or box art: its paper label written on by hand, as a copied one
        // was (too small for letters: a stroke of ink, as a name looks from afar).
        _ if g.is_disk_or_tape() => {
            if lh >= 24 && lw >= 40 {
                crate::tape_label::write_on(text, &mut p, (lx, ly, lw, lh), title, 2);
            } else {
                crate::tape_label::scribble(&mut p, (lx, ly, lw, lh), title);
            }
        }
        // No box art: a blank cartridge, its label recess bare, a strip of tape on it with the name in marker (too
        // small for a name: the tape alone).
        _ if look.tape => {
            let recess = mix(flat & 0xffffff, 0x000000, crate::tape_label::RECESS_DARKEN);
            paper(&mut p, (lx, ly, lw, lh), recess);
            let name = if lh < 32 || lw < 40 { "" } else { title };
            crate::tape_label::on_label(text, &mut p, (lx, ly, lw, lh), name);
        }
        // A label too small for a title (a game card at the shelf's size): the cover's colour only.
        _ if lh < 32 || lw < 40 => paper(&mut p, (lx, ly, lw, lh), look.color),
        _ => {
            let _ = console;
            label_title(text, &mut p, (lx, ly, lw, lh), look, title);
        }
    }
    for (i, c) in shell {
        p.px[i] = c;
    }
    Some(p)
}

/// The rear a cartridge turns to the player on its way into a slot at the back (`insert_rig::label_away`): its photographed
/// rear shell (`game_back`), or for the Lynx's and the WonderSwan's stand-in cartridge (no free photo of either exists) the
/// stand-in's own shell in the system's plastic with its label recess filled with that plastic: no label on its back, and
/// no change of colour as it turns.
pub fn game_rear(g: Game, plastic: u32) -> Option<Pic> {
    if let Some(p) = game_back(g) {
        return Some(p.clone());
    }
    // A plain cartridge (the Pokemon mini's) shows its shell where its label was, as the Lynx's and the WonderSwan's do.
    if !matches!(g, Game::Lynx | Game::WonderSwan | Game::Cart) {
        return None;
    }
    let i = g.drawn()?;
    let mut p = scaled(g.pic()?, 1.0, GAME_TEMPLATES[i].tint.then_some(plastic));
    let (lx, ly, lw, lh) = GAME_TEMPLATES[i].label;
    let (lw, lh) = (lw.min(p.w - lx), lh.min(p.h - ly));
    let flat = p.px[((ly + lh / 2) * p.w + lx + lw / 2) as usize];
    let shell = p.px[((ly + lh + 2).min(p.h - 1) * p.w + lx + lw / 2) as usize];
    for y in ly..ly + lh {
        for x in lx..lx + lw {
            let k = (y * p.w + x) as usize;
            if p.px[k] == flat {
                p.px[k] = shell;
            }
        }
    }
    Some(p)
}

/// Real rear shells for front-view handhelds' insert animations. The label is on the
/// opposite face. Decoded once, on the first launch frame, just like the front templates.
/// Photo sources, retouching and licences: assets/media/game/REAR-SOURCES.md.
pub fn game_back(g: Game) -> Option<&'static Pic> {
    const PNGS: [&[u8]; 6] = [
        include_bytes!("../assets/media/game/gb-back.png"),
        include_bytes!("../assets/media/game/gbc-back.png"),
        include_bytes!("../assets/media/game/gba-back.png"),
        include_bytes!("../assets/media/game/ds-back.png"),
        include_bytes!("../assets/media/game/gg-back.png"),
        include_bytes!("../assets/media/game/ngp-back.png"),
    ];
    static PICS: [std::sync::OnceLock<Pic>; 6] = [const { std::sync::OnceLock::new() }; 6];
    let i = match g { Game::Gb => 0, Game::Gbc => 1, Game::Gba => 2, Game::Card | Game::Card3ds => 3, Game::GameGear => 4, Game::NeoGeoPocket => 5, _ => return None };
    Some(PICS[i].get_or_init(|| {
        let s = crate::system_art::decode(PNGS[i]).expect("rear cartridge image");
        Pic::of(s.w as i32, s.h as i32, s.px)
    }))
}

/// The sizes a cartridge's label title is written in, smallest first.
const LABEL_PX: [u32; 9] = [14, 16, 18, 21, 24, 28, 30, 37, 44];

/// A cartridge's label without a cover: the cover's colour, the title in the middle, as large as fits (a quarter of the
/// label's height at most), on up to three lines of whole words; else without its subtitle; only then cut with "…".
fn label_title(text: &mut Text, p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32), look: Look, title: &str) {
    for row in 0..h {
        let c = mix(look.color, 0x000000, 20 + (row as u32 * 90 / h.max(1) as u32));
        p.fill(x, y + row, w, 1, 0xff00_0000 | c);
    }
    write_title(text, p, (x, y, w, h), look, title, 4);
}

/// The title written into `(x, y, w, h)` of `p` as `label_title` does, over what is painted there, at most a
/// `per_h`th of the height in size.
fn write_title(text: &mut Text, p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32), look: Look, title: &str, per_h: i32) {
    text.literal(|text| {
    let _fixed = crate::type_scale::fixed();
    // A shortened title is still a game's name, even when only its full name was learned by i18n. Keep every
    // measurement and wrap untranslated too: otherwise the fallback can turn "Black: ..." into "Schwarz".
    let face = crate::text::Face::Title;
    let max_w = w - (w / 8).max(4);
    let step = |s: u32| s as i32 * 11 / 10;
    let mut tries = vec![title];
    tries.extend(main_title(title).map(|(main, _)| main));
    let sizes: Vec<u32> = LABEL_PX.into_iter().rev().filter(|&s| s as i32 * per_h <= h.max(56)).collect();
    let fits = |text: &mut Text, t: &str, s: u32| {
        let lines = text.wrap(face, s, t, max_w);
        let whole = lines.join(" ") == t.split_whitespace().collect::<Vec<_>>().join(" ");
        (whole && lines.len() <= 3 && lines.len() as i32 * step(s) <= h - 4).then_some(lines)
    };
    let found = tries.iter().find_map(|t| sizes.iter().find_map(|&s| fits(text, t, s).map(|l| (l, s))));
    let (lines, px) = found.unwrap_or_else(|| {
        let s = *sizes.last().unwrap_or(&LABEL_PX[0]);
        let rows = ((h - 4) / step(s)).clamp(1, 3) as usize;
        (text.wrap_at_most(face, s, tries.last().copied().unwrap_or(title), max_w, rows), s)
    });
    let ink = ink_on(mix(look.color, 0x000000, 60));
    let block = lines.len() as i32 * step(px);
    let mut base = y + (h - block) / 2 + px as i32;
    for line in &lines {
        let lw = text.width(face, px, line);
        let bh = px as i32 * 3 / 2;
        let mut buf = vec![0u32; (w * bh) as usize];
        {
            let mut c = crate::gfx::Canvas::new(&mut buf, w as u32, bh as u32);
            text.draw(&mut c, face, px, (w - lw) / 2, px as i32, 0xffffff, line);
        }
        for ty in 0..bh {
            for tx in 0..w {
                p.blend(x + tx, base - px as i32 + ty, ink, buf[(ty * w + tx) as usize] & 0xff);
            }
        }
        base += step(px);
    }
    })
}

/// The printed side of a system's disc, or the PSP's UMD: a pixel-art template from a photo of the real one
/// (`assets/media/disc/SOURCES.md`), every logo painted out, its print one flat magenta (`PRINT`) that `disc_pic`
/// fills with the game's cover and title.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DiscKind {
    /// The PlayStation's black disc.
    Ps1,
    Ps2,
    /// The 8 cm mini disc.
    GameCube,
    Wii,
    /// The GD-ROM with its ring.
    Dreamcast,
    Saturn,
    Xbox,
    /// A plain silver CD: every other disc system.
    Cd,
    /// The UMD's shell, its label on the front.
    Umd,
}

/// The colour of a disc template's print (`DiscKind`).
const PRINT: u32 = 0xff00ff;

const DISC_PNGS: [&[u8]; 9] = [
    include_bytes!("../assets/media/disc/ps1.png"),
    include_bytes!("../assets/media/disc/ps2.png"),
    include_bytes!("../assets/media/disc/gamecube.png"),
    include_bytes!("../assets/media/disc/wii.png"),
    include_bytes!("../assets/media/disc/dreamcast.png"),
    include_bytes!("../assets/media/disc/saturn.png"),
    include_bytes!("../assets/media/disc/xbox.png"),
    include_bytes!("../assets/media/disc/cd.png"),
    include_bytes!("../assets/media/disc/umd.png"),
];

/// A decoded disc template and where its print is, in template pixels: the rectangle round it, and for a disc its
/// inner and outer radius from the middle.
struct DiscTemplate {
    sprite: Sprite,
    print: (i32, i32, i32, i32),
    /// The print's middle and its inner and outer edge (a UMD's label has no hole: inner 0).
    centre: (f32, f32),
    radii: (f32, f32),
    /// A disc's centre hole and outer edge, from the middle of the picture.
    hole: f32,
    edge: f32,
    /// A disc's colours outside its print by distance from its middle, in steps of `PROFILE_STEP` template pixels:
    /// its hub rings and rim drawn as true circles at any size.
    profile: Vec<u32>,
}

/// The step of `DiscTemplate::profile`, in template pixels.
const PROFILE_STEP: f32 = 0.25;

impl DiscKind {
    pub const ALL: [DiscKind; 9] = [DiscKind::Ps1, DiscKind::Ps2, DiscKind::GameCube, DiscKind::Wii, DiscKind::Dreamcast, DiscKind::Saturn, DiscKind::Xbox, DiscKind::Cd, DiscKind::Umd];

    /// The disc a game of `system` comes on.
    pub fn of(system: &str) -> DiscKind {
        match system {
            "psx" | "ps1" | "playstation" => DiscKind::Ps1,
            "ps2" => DiscKind::Ps2,
            "gamecube" | "gc" => DiscKind::GameCube,
            "wii" => DiscKind::Wii,
            "dreamcast" => DiscKind::Dreamcast,
            "saturn" => DiscKind::Saturn,
            "xbox" => DiscKind::Xbox,
            "psp" => DiscKind::Umd,
            _ => DiscKind::Cd,
        }
    }

    /// Decoded once (`warm`, on the cabinet's reader thread), its print found.
    fn template(self) -> &'static DiscTemplate {
        static DECODED: [std::sync::OnceLock<DiscTemplate>; 9] = [const { std::sync::OnceLock::new() }; 9];
        let i = DiscKind::ALL.iter().position(|k| *k == self).unwrap_or(0);
        DECODED[i].get_or_init(|| {
            let sprite = crate::system_art::decode(DISC_PNGS[i]).unwrap_or(Sprite { w: 1, h: 1, px: vec![0] });
            let (w, h) = (sprite.w as i32, sprite.h as i32);
            let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
            let (mut sx, mut sy, mut n) = (0f32, 0f32, 0f32);
            let (mut hole, mut edge) = (f32::MAX, 0f32);
            let dist = |x: i32, y: i32, (cx, cy): (f32, f32)| ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            for y in 0..h {
                for x in 0..w {
                    let px = sprite.px[(y * w + x) as usize];
                    if px >> 24 == 0 {
                        continue;
                    }
                    let d = dist(x, y, (cx, cy));
                    (hole, edge) = (hole.min(d), edge.max(d));
                    if px & 0xffffff == PRINT {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                        (sx, sy, n) = (sx + x as f32 + 0.5, sy + y as f32 + 0.5, n + 1.0);
                    }
                }
            }
            // A round print's middle is the disc's; a label's (the UMD's) where its pixels are.
            let centre = if self.is_round() || n == 0.0 { (cx, cy) } else { (sx / n, sy / n) };
            let (mut r0, mut r1) = (f32::MAX, 0f32);
            for y in y0..y1 {
                for x in x0..x1 {
                    if sprite.px[(y * w + x) as usize] == 0xff00_0000 | PRINT {
                        let d = dist(x, y, centre);
                        (r0, r1) = (r0.min(d), r1.max(d));
                    }
                }
            }
            let print = if x1 > x0 { (x0, y0, x1 - x0, y1 - y0) } else { (0, 0, 0, 0) };
            // Edges half a pixel past the outermost pixel centres; a print reaching its middle has no inner edge.
            let r0 = if r0 < 1.5 { 0.0 } else { r0 - 0.5 };
            // The colours by distance: every solid pixel outside the print in the step its centre falls in; a step
            // no pixel falls in takes its nearest neighbour's.
            let steps = (edge / PROFILE_STEP) as usize + 2;
            let mut sum = vec![[0u32; 4]; steps];
            for y in 0..h {
                for x in 0..w {
                    let px = sprite.px[(y * w + x) as usize];
                    if px >> 24 != 0 && px & 0xffffff != PRINT {
                        let b = &mut sum[((dist(x, y, (cx, cy)) / PROFILE_STEP) as usize).min(steps - 1)];
                        (b[0], b[1], b[2], b[3]) = (b[0] + (px >> 16 & 0xff), b[1] + (px >> 8 & 0xff), b[2] + (px & 0xff), b[3] + 1);
                    }
                }
            }
            let filled: Vec<usize> = (0..steps).filter(|&i| sum[i][3] > 0).collect();
            let profile = (0..steps)
                .map(|i| {
                    let Some(&j) = filled.iter().min_by_key(|&&j| j.abs_diff(i)) else { return 0 };
                    let b = sum[j];
                    (b[0] / b[3]) << 16 | (b[1] / b[3]) << 8 | b[2] / b[3]
                })
                .collect();
            DiscTemplate { sprite, print, centre, radii: (r0.min(r1), r1 + 0.5), hole: (hole - 0.5).max(0.0), edge: edge + 0.5, profile }
        })
    }

    fn is_round(self) -> bool {
        self != DiscKind::Umd
    }

    /// Whether the print leaves a ring at the rim for the title. A PlayStation's and a Saturn's labels are printed to
    /// within a millimetre of the edge, as the scans of real discs show: the cover's art runs to the rim and the disc
    /// stays as thin as it is (a black ring there made it a puck).
    fn has_ring(self) -> bool {
        !matches!(self, DiscKind::Ps1 | DiscKind::Saturn)
    }

    /// The ring at the rim where it is the system's own: the PlayStation's black disc showing past its label, the
    /// PS2's blue, the Dreamcast's silver GD-ROM area, the Wii's white disc, the dark rims of the Saturn's and the
    /// Xbox's labels; the rest take the cover's colour.
    fn ring(self) -> Option<u32> {
        match self {
            DiscKind::Ps1 => Some(0x0e0e10),
            DiscKind::Ps2 => Some(0x26408c),
            DiscKind::Dreamcast => Some(0xc8ccd2),
            DiscKind::Wii => Some(0xf0f0ee),
            DiscKind::Saturn => Some(0x1c1c22),
            DiscKind::Xbox => Some(0x16201a),
            _ => None,
        }
    }
}

/// Fit a rectangular cover between hub and title ring. The far corners bound its size.
/// A tall cover goes beside the hub, a wide one above it. A UMD has no hole in its label.
fn disc_cover(img: &Image, centre: (f32, f32), inner: f32, outer: f32) -> (Image, i32, i32, u32) {
    let (cx, cy) = centre;
    let (w, h) = (img.w as f32, img.h as f32);
    let r = (outer - 2.0).max(1.0);
    let side = h > w;
    let (scale, x, y) = if inner <= 0.0 {
        let scale = 2.0 * r / w.hypot(h);
        (scale, cx - w * scale / 2.0, cy - h * scale / 2.0)
    } else {
        let hub = inner + 1.0;
        let (depth, half) = if side { (w, h / 2.0) } else { (h, w / 2.0) };
        // (hub + depth * scale)^2 + (half * scale)^2 = r^2
        let a = depth * depth + half * half;
        let b = hub * depth;
        let scale = (((b * b + a * (r * r - hub * hub)).max(0.0).sqrt() - b) / a).max(0.0);
        if side {
            (scale, cx + hub, cy - h * scale / 2.0)
        } else {
            (scale, cx - w * scale / 2.0, cy - hub - h * scale)
        }
    };
    let art = img.resized((w * scale) as i32, (h * scale) as i32);
    let paper = art.resized(1, 1).px[0];
    (art, x.round() as i32, y.round() as i32, paper)
}

/// The game's disc (or UMD) `h` pixels high, printed as a real one is: the cover fits inside
/// the print, and a clean ring at its rim carries the title along its lower arc where the disc is large
/// enough to read it. Without a cover the print is the cover's colour with the title above the hole. Made once per
/// case and size (`App::box_game`, the launch's first frame), never per frame.
pub fn disc_pic(text: &mut Text, kind: DiscKind, h: i32, look: Look, title: &str, cover: Option<&Image>) -> Pic {
    disc_pic_labelled(text, kind, h, look, title, cover, None)
}

/// A round disc's diameter in its template's pixels: the size its real face is made at (`real_label::Target::Disc`).
/// None for the UMD, whose circular label sits inside its plastic caddy (`umd_label_cell`).
pub fn disc_diameter(kind: DiscKind) -> Option<i32> {
    kind.is_round().then(|| (kind.template().edge * 2.0).round() as i32)
}

/// The PSP UMD template's size and circular label print rect in template pixels (`real_label::Target::Umd`).
pub fn umd_label_cell() -> ((i32, i32), (i32, i32, i32, i32)) {
    let t = DiscKind::Umd.template();
    ((t.sprite.w as i32, t.sprite.h as i32), t.print)
}

/// `disc_pic` with the disc's own face (`real_label::prepare`, a square `LABEL_DETAIL` times `disc_diameter`, or for
/// a PSP UMD `LABEL_DETAIL` times its circular print rect) as its print: the real print between the template's hub and
/// its rim, in its own colours at the screen's resolution, cut round by the disc's own circles, so its hole and its
/// clear hub (or the UMD's white shell) stay; no title written on it, the real one is printed there.
pub fn disc_pic_labelled(text: &mut Text, kind: DiscKind, h: i32, look: Look, title: &str, cover: Option<&Image>, label: Option<&Image>) -> Pic {
    let label = label.filter(|l| {
        if kind.is_round() {
            disc_diameter(kind).map(|d| d * LABEL_DETAIL) == Some(l.w as i32) && l.h == l.w
        } else {
            let (_, (_, _, lw, lh)) = umd_label_cell();
            l.w as i32 == lw * LABEL_DETAIL && l.h as i32 == lh * LABEL_DETAIL
        }
    });
    // No box art: a burned disc. A CD-R or DVD-R's plain silver (the GameCube's mini disc and the UMD keep their
    // shape), nothing printed, the name written on it in marker.
    let blank = look.tape && label.is_none() && cover.is_none_or(|c| c.w == 0 || c.h == 0);
    let kind = if blank && !matches!(kind, DiscKind::GameCube | DiscKind::Umd) { DiscKind::Cd } else { kind };
    // Made at the size it is shown: the template's colours sampled smoothly between its pixels, every edge (the rim,
    // the hole, the print, the ring) worked out as a circle and anti-aliased, the cover and the title at full
    // resolution. A pixel-art template scaled by whole pixels looked blocky beside the smooth case and cover.
    let t = kind.template();
    let s = &t.sprite;
    let f = h as f32 / s.h.max(1) as f32;
    let w = ((s.w as f32 * f).round() as i32).max(1);
    let mut p = Pic::new(w, h, 0);
    let (bx, by, bw, bh) = scale_rect(t.print, f);
    let (bx, by) = (bx.clamp(0, p.w), by.clamp(0, p.h));
    let (bw, bh) = (bw.min(p.w - bx).max(0), bh.min(p.h - by).max(0));
    let (cx, cy) = (s.w as f32 * f / 2.0, s.h as f32 * f / 2.0);
    let (pcx, pcy) = (t.centre.0 * f, t.centre.1 * f);
    let (r_in, r_out) = (t.radii.0 * f, t.radii.1 * f);
    let (r_hole, r_edge) = (t.hole * f, t.edge * f);
    // How much of a pixel `d` from a centre lies inside a circle of radius `r`.
    let inside = |d: f32, r: f32| (r - d + 0.5).clamp(0.0, 1.0);
    let cover = cover.filter(|c| c.w > 0 && c.h > 0);
    // The real face at the disc's size on the screen, its middle on the disc's (or in the UMD's label window).
    let face = label.map(|l| {
        if kind.is_round() {
            let d = ((l.w as f32 / LABEL_DETAIL as f32) * f).round().max(1.0) as i32;
            (l.resized(d, d), cx - d as f32 / 2.0, cy - d as f32 / 2.0)
        } else {
            (l.resized(bw.max(1), bh.max(1)), bx as f32, by as f32)
        }
    });
    // The ring at the rim, in the cover's colour darkened: an eighth of the disc's radius, never more than a third of
    // the print (the GameCube's hub is large).
    let ring = (kind.is_round() && kind.has_ring() && !blank && label.is_none()).then(|| r_out - (r_out * 0.13).min((r_out - r_in) / 3.0)).filter(|r| r_out - r > 3.0);
    let ring_c = kind.ring().unwrap_or(mix(look.color, 0x000000, 110));
    let fitted = cover.filter(|_| face.is_none()).map(|img| disc_cover(&trim_bands(img), (pcx, pcy), r_in, ring.unwrap_or(r_out)));
    let (sw, sh) = (s.w as i32, s.h as i32);
    let k = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // The template's colour here: the solid pixels round the spot that are not print, weighted by nearness.
            let (u, v) = (fx / f - 0.5, fy / f - 0.5);
            let (u0, v0) = (u.floor() as i32, v.floor() as i32);
            let (du, dv) = (u - u0 as f32, v - v0 as f32);
            let (mut acc, mut wsum, mut alpha) = ([0f32; 3], 0f32, 0f32);
            for (ox, oy, wt) in [(0, 0, (1.0 - du) * (1.0 - dv)), (1, 0, du * (1.0 - dv)), (0, 1, (1.0 - du) * dv), (1, 1, du * dv)] {
                let (sx, sy) = ((u0 + ox).clamp(0, sw - 1), (v0 + oy).clamp(0, sh - 1));
                let q = s.px[(sy * sw + sx) as usize];
                if q >> 24 == 0 {
                    continue;
                }
                alpha += wt;
                if q & 0xffffff != PRINT {
                    for (c, sh) in acc.iter_mut().zip([16, 8, 0]) {
                        *c += wt * (q >> sh & 0xff) as f32;
                    }
                    wsum += wt;
                }
            }
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let a = if kind.is_round() { inside(d, r_edge) * (1.0 - inside(d, r_hole)) } else { alpha };
            if a <= 0.0 {
                continue;
            }
            // How much of it is print, and what is printed there.
            let dp = ((fx - pcx).powi(2) + (fy - pcy).powi(2)).sqrt();
            let pc = inside(dp, r_out) * if r_in > 0.0 { 1.0 - inside(dp, r_in) } else { 1.0 };
            // A burned disc has no print: its silver all the way (a UMD's label stays, as paper).
            let printed = (pc > 0.0 && !(blank && kind.is_round())).then(|| {
                let ay = (y - by).clamp(0, bh.max(1) - 1);
                // The real face here.
                if let Some((l, ox, oy)) = &face {
                    let (lx, ly) = ((fx - ox).floor() as i32, (fy - oy).floor() as i32);
                    let (lx, ly) = (lx.clamp(0, l.w as i32 - 1) as u32, ly.clamp(0, l.h as i32 - 1) as u32);
                    return l.px[(ly * l.w + lx) as usize] & 0xffffff;
                }
                let mut c = match &fitted {
                    Some((art, ox, oy, paper)) => {
                        let (u, v) = ((x - ox) as u32, (y - oy) as u32);
                        if u < art.w && v < art.h { art.px[(v * art.w + u) as usize] } else { *paper }
                    }
                    // Without a cover: the cover's colour, darker down the disc.
                    None => mix(look.color, 0x000000, 20 + (ay as u32 * 90 / bh.max(1) as u32)),
                };
                if let Some(r) = ring {
                    c = mix(c, ring_c, k(dp - r + 0.5));
                    // A darker line where the ring begins; the GD-ROM's line between its two areas, halfway out.
                    c = mix(c, mix(ring_c, 0x000000, 90), k(1.0 - (dp - r - 0.5).abs()));
                    if kind == DiscKind::Dreamcast {
                        c = mix(c, 0x8a8e96, k(1.25 - (dp - (r + r_out) / 2.0).abs()));
                    }
                }
                c
            });
            let base = if kind.is_round() {
                // A disc: its colour at this distance (`DiscTemplate::profile`), between two steps.
                let at = (d / f / PROFILE_STEP - 0.5).max(0.0);
                let i = (at as usize).min(t.profile.len() - 1);
                let j = (i + 1).min(t.profile.len() - 1);
                mix(t.profile[i], t.profile[j], k(at - i as f32))
            } else if wsum > 0.0 {
                let ch = |i: usize| ((acc[i] / wsum).round() as u32).min(255);
                ch(0) << 16 | ch(1) << 8 | ch(2)
            } else {
                printed.unwrap_or(0)
            };
            let rgb = match printed {
                Some(c) => mix(base, c, k(pc)),
                // A burned disc's top: plain bright silver where a pressed one has its print.
                None if blank => mix(base, 0xd6d9dd, k(pc * 0.6)),
                None => base,
            };
            p.px[(y * w + x) as usize] = k(a) << 24 | rgb;
        }
    }
    if blank {
        if kind.is_round() {
            // Above the hole and below it, where a marker writes on a disc: between the hub and the rim.
            let chord = |yy: f32| (r_out * r_out - (yy - cy).powi(2)).max(0.0).sqrt();
            let (t0, t1) = (cy - r_out * 0.86, cy - r_in - 2.0);
            let half = chord(t0 + (t1 - t0) * 0.35) * 0.9;
            let top = ((cx - half) as i32, t0 as i32, (2.0 * half) as i32, (t1 - t0) as i32);
            let (b0, b1) = (cy + r_in + 2.0, cy + r_out * 0.86);
            let half = chord(b0 + (b1 - b0) * 0.65) * 0.9;
            let bottom = ((cx - half) as i32, b0 as i32, (2.0 * half) as i32, (b1 - b0) as i32);
            crate::tape_label::on_disc(text, &mut p, top, bottom, title);
        } else if bh >= 24 && bw >= 40 {
            crate::tape_label::write_on(text, &mut p, (bx + bw / 8, by + bh / 5, bw * 3 / 4, bh * 3 / 5), title, 2);
        }
        return p;
    }
    if label.is_some() {
        return p;
    }
    match (cover, ring) {
        (Some(_), Some(r)) => ring_title(text, &mut p, (cx, cy), (r + 1.0, r_out), ink_on(ring_c), title),
        (Some(_), None) => {}
        // No cover: the title above the hole, where the print is wide enough for it; on a UMD's label.
        (None, ring) if kind.is_round() => {
            let r = ring.unwrap_or(r_out - 1.0);
            let top = cy - r * 0.8;
            let half = (r * r - (cy - top).powi(2)).max(0.0).sqrt() * 0.95;
            let room = ((cx - half) as i32, top as i32, (2.0 * half) as i32, (cy - r_in - 3.0 - top) as i32);
            if room.3 >= 24 && room.2 >= 40 {
                write_title(text, &mut p, room, look, title, 2);
            }
        }
        (None, _) => write_title(text, &mut p, (bx, by, bw, bh), look, title, 4),
    }
    p
}

/// The smallest a title is written along a disc's ring (screen pixels): smaller, the ring stays plain.
const RING_PX: u32 = 12;

/// `title` along the lower arc of the ring from radius `r0` to `r1` round `c`, upright, in the middle of it; as large
/// as the ring allows, without its subtitle when it is too long for the arc, only then cut with "…".
fn ring_title(text: &mut Text, p: &mut Pic, (cx, cy): (f32, f32), (r0, r1): (f32, f32), ink: u32, title: &str) {
    text.literal(|text| {
    let px = ((r1 - r0) * 0.78) as u32;
    if px < RING_PX {
        return;
    }
    let _fixed = crate::type_scale::fixed();
    let face = crate::text::Face::Title;
    let mid = (r0 + r1) / 2.0;
    // Up to 70 degrees either side of the bottom.
    let max_w = (mid * 2.0 * 70f32.to_radians()) as i32;
    let line = std::iter::once(title)
        .chain(main_title(title).map(|(main, _)| main))
        .find(|t| text.width(face, px, t) <= max_w)
        .map(str::to_string)
        .unwrap_or_else(|| text.fit(face, px, main_title(title).map_or(title, |(m, _)| m), max_w));
    let tw = text.width(face, px, &line).max(1);
    let bh = px as i32 * 3 / 2;
    let mut buf = vec![0u32; (tw * bh) as usize];
    {
        let mut c = crate::gfx::Canvas::new(&mut buf, tw as u32, bh as u32);
        text.draw(&mut c, face, px, 0, px as i32, 0xffffff, &line);
    }
    // The text's middle (its capitals' middle) on the ring's middle; its top towards the disc's middle.
    let top = mid - px as f32 * 0.62;
    let alpha = |x: f32, y: f32| {
        let (x0, y0) = (x.floor() as i32, y.floor() as i32);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= tw || y >= bh { 0.0 } else { (buf[(y * tw + x) as usize] & 0xff) as f32 };
        at(x0, y0) * (1.0 - fx) * (1.0 - fy) + at(x0 + 1, y0) * fx * (1.0 - fy) + at(x0, y0 + 1) * (1.0 - fx) * fy + at(x0 + 1, y0 + 1) * fx * fy
    };
    let (y_from, y_to) = ((cy + r0 * 0.3) as i32, ((cy + r1).ceil() as i32).min(p.h));
    let (x_from, x_to) = (((cx - r1).floor() as i32).max(0), ((cx + r1).ceil() as i32).min(p.w));
    for y in y_from.max(0)..y_to {
        for x in x_from..x_to {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d < r0 || d > r1 {
                continue;
            }
            // Along the arc from left to right; at the bottom the angle is 0.
            let s = (-dx).atan2(dy) * -mid + tw as f32 / 2.0;
            let a = alpha(s - 0.5, d - top - 0.5);
            if a >= 1.0 {
                p.blend(x, y, ink, a as u32);
            }
        }
    }
    })
}

/// Where a system's box art has its printed side strip, as a part of the picture's width or height to look in: the
/// left edge of a Game Boy (Color) or GBA box ("GAME BOY ADVANCE" up its side), the right one of an American SNES box (the
/// black band), the left one or the top of a Genesis box (the red "GENESIS" strip, or the black band over the art).
/// (side, from, to, usual): side 0 left, 1 right, 2 top; `usual` is where to cut when no edge shows (a dark strip
/// running into dark art), for the boxes that always carry the strip.
fn band_zones(g: Game) -> &'static [(u8, f32, f32, Option<f32>)] {
    match g {
        Game::Gb | Game::Gbc => &[(0, 0.06, 0.30, Some(0.20))],
        // The strip is a fifth of the box's width; its GAME BOY ADVANCE lettering's straight edge (an eighth in) is not it.
        Game::Gba => &[(0, 0.16, 0.30, Some(0.22))],
        Game::SnesUs => &[(1, 0.06, 0.30, Some(0.20))],
        Game::Snes => &[(1, 0.06, 0.30, None)],
        // An American N64 box's red strip with the logo down its right side (a box without it keeps its art).
        Game::N64 => &[(1, 0.06, 0.30, None)],
        Game::MegaDrive => &[(0, 0.05, 0.25, None), (2, 0.05, 0.22, None)],
        _ => &[],
    }
}

/// `img` without its system's printed side strip (`band_zones`): cut at the straightest edge across the picture in the
/// strip's zone, when there is one (a European or Japanese box without the strip keeps its art whole).
pub fn trim_system_band(img: &Image, g: Game) -> Image {
    trim_zones(img, band_zones(g))
}

/// Dominant cover colours after trimming `g`'s system band, skipping any full-image clone when no band is present.
pub fn cover_colors_trimmed(img: &Image, g: Game) -> Option<(u32, u32)> {
    let (w, h) = (img.w as i32, img.h as i32);
    let (left, right, top) = trim_zones_bounds(img, band_zones(g));
    if (left, right, top) == (0, w, 0) {
        return cover_colors(&img.px);
    }
    let (nw, nh) = (right - left, h - top);
    let mut out = Vec::with_capacity((nw * nh) as usize);
    for y in top..h {
        out.extend_from_slice(&img.px[(y * w + left) as usize..(y * w + right) as usize]);
    }
    cover_colors(&out)
}

/// Bounds `(left, right, top)` of `img` after trimming each of `zones` (`band_zones`).
fn trim_zones_bounds(img: &Image, zones: &[(u8, f32, f32, Option<f32>)]) -> (i32, i32, i32) {
    let (w, h) = (img.w as i32, img.h as i32);
    if w < 24 || h < 24 {
        return (0, w, 0);
    }
    let px = |x: i32, y: i32| img.px[(y * w + x) as usize];
    let d = |a: u32, b: u32| {
        let c = |s: u32| ((a >> s & 0xff) as i32 - (b >> s & 0xff) as i32).abs();
        c(16) + c(8) + c(0)
    };
    // How much of the picture's height (width) a straight edge at column (row) `i` runs along: the step between two
    // pixels apart (a strip's edge is often a pixel of blend).
    let col = |x: i32| (0..h).filter(|&y| d(px(x - 2, y), px(x, y)) > 70).count() as f32 / h as f32;
    let row = |y: i32| (0..w).filter(|&x| d(px(x, y - 2), px(x, y)) > 70).count() as f32 / w as f32;
    let (mut left, mut right, mut top) = (0, w, 0);
    for &(side, from, to, usual) in zones {
        let len = if side == 2 { h } else { w };
        let (a, b) = (((len as f32 * from) as i32).max(2), (len as f32 * to) as i32);
        let best = (a..b)
            .map(|i| if side == 1 { len - i } else { i })
            .map(|i| (i, if side == 2 { row(i) } else { col(i) }))
            .max_by(|p, q| p.1.total_cmp(&q.1));
        let at = match (best, usual) {
            (Some((i, score)), _) if score > 0.35 => Some(i),
            (_, Some(f)) => Some(if side == 1 { len - (len as f32 * f) as i32 } else { (len as f32 * f) as i32 }),
            _ => None,
        };
        match (side, at) {
            (0, Some(i)) => left = i,
            (1, Some(i)) => right = i,
            (_, Some(i)) => top = i,
            _ => {}
        }
    }
    (left, right, top)
}

/// `img` cut at the straightest edge in each of `zones` (`band_zones`).
fn trim_zones(img: &Image, zones: &[(u8, f32, f32, Option<f32>)]) -> Image {
    let (w, h) = (img.w as i32, img.h as i32);
    let (left, right, top) = trim_zones_bounds(img, zones);
    if (left, right, top) == (0, w, 0) {
        return img.clone();
    }
    let (nw, nh) = (right - left, h - top);
    let mut out = Vec::with_capacity((nw * nh) as usize);
    for y in top..h {
        out.extend_from_slice(&img.px[(y * w + left) as usize..(y * w + right) as usize]);
    }
    Image { w: nw as u32, h: nh as u32, px: out }
}

/// Remove only matching solid margins from the case insert. Even a single printed
/// pixel on either edge stops the trim, so thin titles and system bands survive.
pub fn trim_bands(img: &Image) -> Image {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 {
        return img.clone();
    }
    let colour = img.px[0];
    let blank = |x, y| img.px[(y * w + x) as usize] == colour;
    let dx = (0..w / 2).take_while(|&x| (0..h).all(|y| blank(x, y) && blank(w - 1 - x, y))).count() as u32;
    let dy = (0..h / 2).take_while(|&y| (0..w).all(|x| blank(x, y) && blank(x, h - 1 - y))).count() as u32;
    if dx == w / 2 || dy == h / 2 {
        return img.clone();
    }
    img.part((dx, dy, w - 2 * dx, h - 2 * dy)).unwrap()
}

/// The cover printed on a front made at `k` times the shelf size, as a picture of its own (to put on the game inside).
pub fn cover_of(front: &Pic, m: Medium, k: f32) -> Image {
    let (x, y, w, h) = label_rect(m, k);
    let (w, h) = (w.min(front.w - x).max(1), h.min(front.h - y).max(1));
    let mut px = Vec::with_capacity((w * h) as usize);
    for row in y..y + h {
        px.extend(front.px[(row * front.w + x) as usize..][..w as usize].iter().map(|p| p & 0xffffff));
    }
    Image { w: w as u32, h: h as u32, px }
}

/// The two colours of a cover: the one it is mostly (`cabinet::spine_color`) and an accent, a clear colour of the
/// cover that is far from the first (the red of a logo on a blue cover); the first again when there is none.
pub fn cover_colors(px: &[u32]) -> Option<(u32, u32)> {
    let main = crate::cabinet::spine_color(px)?;
    let mut count = vec![0u32; 512];
    let mut sum = vec![[0u32; 3]; 512];
    let every = (px.len() / 40_000).max(1);
    let mut n = 0u32;
    for &p in px.iter().step_by(every) {
        let (r, g, b) = (p >> 16 & 0xff, p >> 8 & 0xff, p & 0xff);
        let k = ((r >> 5) << 6 | (g >> 5) << 3 | b >> 5) as usize;
        count[k] += 1;
        sum[k][0] += r;
        sum[k][1] += g;
        sum[k][2] += b;
        n += 1;
    }
    let dist = |a: u32, b: u32| {
        let d = |s: u32| (a >> s & 0xff) as i32 - (b >> s & 0xff) as i32;
        ((d(16).pow(2) + d(8).pow(2) + d(0).pow(2)) as f32).sqrt()
    };
    let accent = (0..512)
        // At least 1.5 % of the cover: a colour you see, not a stray pixel.
        .filter(|&k| count[k] * 66 >= n.max(1))
        .map(|k| {
            let c = count[k].max(1);
            let (r, g, b) = (sum[k][0] / c, sum[k][1] / c, sum[k][2] / c);
            let rgb = (r << 16) | (g << 8) | b;
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            let sat = (hi - lo) as f32 / hi.max(1) as f32;
            let score = sat * dist(rgb, main).min(200.0) * (count[k] as f32).sqrt() * if (40..235).contains(&hi) { 1.0 } else { 0.3 };
            (rgb, score)
        })
        .filter(|(rgb, _)| dist(*rgb, main) > 70.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(main, |(rgb, _)| rgb);
    Some((main, accent))
}

/// A case's colours: its label and band from its cover's `colors` (the main colour and an accent, `cover_colors`), the
/// system's `stripe` otherwise; a cartridge's plastic is its system's. The Cabinet and the picture of the shelf to
/// share (`share_shelf`) make their cases the same way.
pub fn case_look(system: &str, stripe: u32, m: Medium, colors: Option<(u32, u32)>) -> Look {
    let fallback = (mix(stripe, 0x101010, 70), stripe);
    let (color, accent) = colors.unwrap_or(fallback);
    // The plastic of the cartridge or card inside the case (a cardboard box itself takes the cover's colour).
    let plastic = if m.game().is_round() { 0x141416 } else { art::plastic(system) };
    Look {
        color,
        // pocket-ui's own case wears the system's colour in its band, whatever the cover.
        band: if m.is_generic() { stripe } else { apart(accent, color) },
        plastic,
        tape: false,
    }
}

/// The case of a game without any box art (`look`, its `case_look` without a cover) made home-made: a plain kraft box
/// with a strip of masking tape for a cartridge system, a plain insert of white paper written on by hand in a disc case
/// (`tape_label`). pocket-ui's own case keeps its band in the system's colour.
pub fn homemade(look: Look, m: Medium) -> Look {
    let color = if is_disc_case(m) { crate::tape_label::INSERT } else { crate::tape_label::KRAFT };
    Look { color, band: if m.is_generic() { look.band } else { mix(color, 0x000000, 70) }, plastic: look.plastic, tape: true }
}

/// A case that holds a disc or a UMD: its home-made label is written on its paper insert, not on tape.
pub fn is_disc_case(m: Medium) -> bool {
    matches!(m.game(), Game::Disc | Game::MiniDisc | Game::Umd)
}

/// A title's main part, without its subtitle (" - ", ": "): None when it has none.
pub fn main_part(title: &str) -> Option<&str> {
    main_title(title).map(|(main, _)| main)
}

/// A lighter or darker shade of `c` that stands apart from `bg` (a band in the cover's own colour, say).
pub fn apart(c: u32, bg: u32) -> u32 {
    if luma(c).abs_diff(luma(bg)) > 40 {
        c
    } else if luma(bg) > 128 {
        mix(c, 0x000000, 110)
    } else {
        mix(c, 0xffffff, 90)
    }
}

/// The trophies' cups and plaques (`trophies`) against the other props: their pixel art is bigger, so a pixel of theirs is
/// this much of a prop's.
pub const CUP_SCALE: f32 = 0.6;

/// The empty paper in `frame_100.png` (x, y, w, h in its pixels) and the picture's width: where the app paints "100 %".
pub const FRAME_PAPER: (i32, i32, i32, i32, i32) = (3, 4, 19, 16, 26);

/// The few things that stand on the Cabinet's shelves beside the games, at most two in view (`app_cabinet.rs`):
/// pixel art from PixelLab (`assets/media/props`, how each was made in its `pixellab-assets.json`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Prop {
    Plant,
    Lamp,
    Cactus,
    /// Stands right after the last case of a shelf, holding the row up.
    Bookend,
    // Decorations that grow with play (`room_deco`): the plant's other stages, a trophy, a framed "100 %" (its paper
    // empty: the app paints the words, `FRAME_PAPER`) and the figurines.
    PlantSprout,
    PlantSmall,
    PlantBig,
    Trophy,
    Hundred,
    Figure(crate::room_deco::Figure),
    // The 80s room's own pieces (`era_room`; Settings → Look → Theme → 80s): its lamp, a record player, a crate of
    // records. They stand where the plant, the lamp or the cactus would.
    Era80Lamp,
    Era80Turntable,
    Era80Records,
    // The 90s room's: a desk lamp, a mini hi-fi, headphones.
    Era90Lamp,
    Era90Hifi,
    Era90Headphones,
    // The 2000s room's: a lava lamp, a silver micro stereo, a white ceramic planter.
    Era00Lava,
    Era00Stereo,
    Era00Planter,
    ExpressLamp,
    ExpressLampOff,
    Lantern,
    LanternOff,
    Pet(Pet, Breath),
    CocoaMug,
    /// A game's cup for its RetroAchievements progress (`trophies`, Cozy extras → Trophies).
    Cup(crate::trophies::Tier),
}

impl Prop {
    pub const ALL: [Prop; 41] = [
        Prop::Plant,
        Prop::Lamp,
        Prop::Cactus,
        Prop::Bookend,
        Prop::PlantSprout,
        Prop::PlantSmall,
        Prop::PlantBig,
        Prop::Trophy,
        Prop::Hundred,
        Prop::Figure(Figure::Robot),
        Prop::Figure(Figure::Knight),
        Prop::Figure(Figure::Dragon),
        Prop::Figure(Figure::Cat),
        Prop::Figure(Figure::Rocket),
        Prop::Figure(Figure::Owl),
        Prop::Era80Lamp,
        Prop::Era80Turntable,
        Prop::Era80Records,
        Prop::Era90Lamp,
        Prop::Era90Hifi,
        Prop::Era90Headphones,
        Prop::Era00Lava,
        Prop::Era00Stereo,
        Prop::Era00Planter,
        Prop::ExpressLamp,
        Prop::ExpressLampOff,
        Prop::Lantern,
        Prop::LanternOff,
        Prop::Pet(Pet::Cat, Breath::Rest), Prop::Pet(Pet::Cat, Breath::Rise), Prop::Pet(Pet::Cat, Breath::Full),
        Prop::Pet(Pet::JackRussell, Breath::Rest), Prop::Pet(Pet::JackRussell, Breath::Rise), Prop::Pet(Pet::JackRussell, Breath::Full),
        Prop::Pet(Pet::Maltese, Breath::Rest), Prop::Pet(Pet::Maltese, Breath::Rise), Prop::Pet(Pet::Maltese, Breath::Full),
        Prop::CocoaMug,
        Prop::Cup(Tier::Bronze),
        Prop::Cup(Tier::Silver),
        Prop::Cup(Tier::Gold),
    ];

    /// The picture at the Cabinet's size (`SHELF_SCALE` screen pixels a pixel), decoded on first use.
    pub fn pic(self) -> &'static Pic {
        static DECODED: [std::sync::OnceLock<Pic>; Prop::ALL.len()] = [const { std::sync::OnceLock::new() }; Prop::ALL.len()];
        let i = Prop::ALL.iter().position(|p| *p == self).unwrap_or(0);
        // The cups are drawn finer than the other props (their pixel art is bigger): a gold cup about half a case's height.
        let k = if matches!(self, Prop::Cup(_)) { CUP_SCALE } else { 1.0 };
        DECODED[i].get_or_init(|| crate::system_art::decode(self.png()).map_or_else(|| Pic::new(1, 1, 0), |s| scaled(&s, SHELF_SCALE * k, None)))
    }

    /// The desk uses one pixel grid for the room lamp and the animated decorations.
    pub fn desk_pic(self, scale: i32, max_width: i32) -> Pic {
        crate::system_art::decode(self.png()).map_or_else(|| Pic::new(1, 1, 0), |s| {
            let k = scale.min(max_width / s.w.max(1) as i32).max(1);
            scaled(&s, k as f32, None)
        })
    }

    pub(crate) fn png(self) -> &'static [u8] {
        match self {
            Prop::Plant => include_bytes!("../assets/media/props/plant.png"),
            Prop::Lamp => include_bytes!("../assets/media/props/lamp.png"),
            Prop::Cactus => include_bytes!("../assets/media/props/cactus.png"),
            Prop::Bookend => include_bytes!("../assets/media/props/bookend.png"),
            Prop::PlantSprout => include_bytes!("../assets/media/props/plant_sprout.png"),
            Prop::PlantSmall => include_bytes!("../assets/media/props/plant_small.png"),
            Prop::PlantBig => include_bytes!("../assets/media/props/plant_big.png"),
            Prop::Trophy => include_bytes!("../assets/media/props/trophy.png"),
            Prop::Hundred => include_bytes!("../assets/media/props/frame_100.png"),
            Prop::Figure(Figure::Robot) => include_bytes!("../assets/media/props/figure_robot.png"),
            Prop::Figure(Figure::Knight) => include_bytes!("../assets/media/props/figure_knight.png"),
            Prop::Figure(Figure::Dragon) => include_bytes!("../assets/media/props/figure_dragon.png"),
            Prop::Figure(Figure::Cat) => include_bytes!("../assets/media/props/figure_cat.png"),
            Prop::Figure(Figure::Rocket) => include_bytes!("../assets/media/props/figure_rocket.png"),
            Prop::Figure(Figure::Owl) => include_bytes!("../assets/media/props/figure_owl.png"),
            Prop::Era80Lamp => include_bytes!("../assets/media/room/era80-lamp.png"),
            Prop::Era80Turntable => include_bytes!("../assets/media/room/era80-turntable.png"),
            Prop::Era80Records => include_bytes!("../assets/media/room/era80-vinyl.png"),
            Prop::Era90Lamp => include_bytes!("../assets/media/room/era90-lamp.png"),
            Prop::Era90Hifi => include_bytes!("../assets/media/room/era90-hifi.png"),
            Prop::Era90Headphones => include_bytes!("../assets/media/room/era90-headphones.png"),
            Prop::Era00Lava => include_bytes!("../assets/media/room/era00-lava.png"),
            Prop::Era00Stereo => include_bytes!("../assets/media/room/era00-stereo.png"),
            Prop::Era00Planter => include_bytes!("../assets/media/room/era00-planter.png"),
            Prop::ExpressLampOff => include_bytes!("../assets/media/room/express/lamp-day-33.png"),
            Prop::ExpressLamp => include_bytes!("../assets/media/room/express/lamp-night-33.png"),
            Prop::Lantern => include_bytes!("../assets/media/props/lantern.png"),
            Prop::LanternOff => include_bytes!("../assets/media/props/lantern_off.png"),
            Prop::Pet(pet, frame) => pet.sleeping(frame),
            Prop::CocoaMug => include_bytes!("../assets/media/props/cocoa.png"),
            Prop::Cup(Tier::Bronze) => include_bytes!("../assets/media/props/cup_bronze.png"),
            Prop::Cup(Tier::Silver) => include_bytes!("../assets/media/props/cup_silver.png"),
            Prop::Cup(Tier::Gold) => include_bytes!("../assets/media/props/cup_gold.png"),
        }
    }

    /// The plant at stage `stage` (`room_deco::Earned::plant`: 2 is the plant as it always was); any other prop as it is.
    pub fn grown(self, stage: u8) -> Prop {
        match (self, stage) {
            (Prop::Plant, 0) => Prop::PlantSprout,
            (Prop::Plant, 1) => Prop::PlantSmall,
            (Prop::Plant, 3..) => Prop::PlantBig,
            (p, _) => p,
        }
    }

    /// The lamp on the Cabinet and the matching console deck.
    pub fn room_lamp(era: crate::era_room::Era, light_page: bool) -> Prop {
        use crate::era_room::Era;
        match era {
            Era::Eighties => Prop::Era80Lamp,
            Era::Nineties => Prop::Era90Lamp,
            Era::TwoThousands => Prop::Era00Lava,
            Era::NightExpress if light_page => Prop::ExpressLampOff,
            Era::NightExpress => Prop::ExpressLamp,
            Era::Firefly if light_page => Prop::LanternOff,
            Era::Firefly => Prop::Lantern,
        }
    }

    /// Centre of the light as a fraction of the sprite height, measured from the top.
    /// The lantern's flame sits below the handle and vent. Its cold wick casts no light.
    pub fn light_height(self) -> Option<f32> {
        match self {
            Prop::Lantern => Some(0.58),
            Prop::Lamp | Prop::ExpressLamp | Prop::Era80Lamp | Prop::Era90Lamp | Prop::Era00Lava => Some(0.28),
            _ => None,
        }
    }

    pub fn glows(self) -> bool {
        self.light_height().is_some()
    }

    /// `beside` in an era theme's room (`era_room`): one of that room's own pieces instead of the plant, the lamp or the
    /// cactus, the same for a shelf every time.
    pub fn beside_in(era: Option<crate::era_room::Era>, seed: u32, room_h: i32, pet: Pet, breath: Breath) -> Option<Prop> {
        let Some(era) = era else { return Prop::beside(seed, room_h) };
        // The room's lamp stands on the top board (`app_cabinet::era_lamp_spot`), once: the shelves get its other pieces.
        let pieces = match era {
            crate::era_room::Era::NightExpress => return None,
            crate::era_room::Era::Firefly => [pet.visible().map_or(Prop::CocoaMug, |p| Prop::Pet(p, breath)), Prop::CocoaMug],
            crate::era_room::Era::Eighties => [Prop::Era80Turntable, Prop::Era80Records],
            crate::era_room::Era::Nineties => [Prop::Era90Hifi, Prop::Era90Headphones],
            crate::era_room::Era::TwoThousands => [Prop::Era00Stereo, Prop::Era00Planter],
        };
        let h = seed.wrapping_mul(2654435761) >> 7;
        let first = (h % 2) as usize;
        (0..2).map(|i| pieces[(first + i) % 2]).find(|p| p.pic().h <= room_h)
    }

    pub fn beside(seed: u32, room_h: i32) -> Option<Prop> {
        let h = seed.wrapping_mul(2654435761) >> 7;
        let pick = [Prop::Plant, Prop::Lamp, Prop::Cactus, Prop::Plant][(h % 4) as usize];
        [pick, Prop::Plant, Prop::Cactus].into_iter().find(|p| p.pic().h <= room_h)
    }

}

#[cfg(test)]
mod tests {
    #[test]
    fn a_kept_template_is_the_scaled_template_at_every_size_and_tint_also_after_it_was_let_go() {
        // More sizes and tints than are kept (8): asked again, each is the same picture as scaled on the spot.
        let asks: Vec<(Medium, f32, Option<u32>)> = [Medium::Gb, Medium::Ps1, Medium::Gba]
            .into_iter()
            .flat_map(|m| [0.5f32, 0.75, 1.0, 1.3].into_iter().map(move |f| (m, f, None)))
            .chain([(Medium::Gb, 1.0, Some(0x3a2a6a)), (Medium::Gb, 1.0, Some(0x123456))])
            .collect();
        for round in 0..2 {
            for &(m, f, tint) in &asks {
                let (spine, front) = m.pics();
                for s in [spine, front] {
                    assert_eq!(template_scaled(s, f, tint).px, scaled(s, f, tint).px, "{m:?} {f} {tint:?}, round {round}");
                }
            }
        }
    }

    #[test]
    fn what_shows_of_a_frozen_game_is_its_own_picture_for_every_system_and_as_wide_as_asked() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        for system in ["gb", "gbc", "gba", "snes", "nes", "n64", "megadrive", "nds", "3ds", "psx", "ps2", "gamecube", "wii", "psp", "dreamcast", "xbox"] {
            let top = game_top(&mut text, game_in(system, std::path::Path::new("/roms/Game (USA).rom")), 30, 12, look).unwrap_or_else(|| panic!("{system}: no picture"));
            assert_eq!((top.w, top.h), (30, 12), "{system}");
            let solid = top.px.iter().filter(|p| **p >> 24 != 0).count();
            assert!(solid * 2 >= top.px.len(), "{system}: only {solid} of {} pixels show", top.px.len());
            assert!(!top.px.iter().any(|p| p & 0xffffff == 0xff00ff), "{system}: a template's magenta showed");
        }
    }

    use super::*;

    #[test]
    fn every_template_is_the_size_its_table_says_and_its_rectangles_are_inside() {
        for m in Medium::ALL {
            let t = m.template();
            let (s, f) = m.pics();
            assert_eq!((s.w as i32, s.h as i32), (t.spine.0 * t.res, t.spine.1 * t.res), "{m:?} spine");
            assert_eq!((f.w as i32, f.h as i32), (t.front.0 * t.res, t.front.1 * t.res), "{m:?} front");
            let x2 = |(w, h): (i32, i32)| (w * t.res, h * t.res);
            for (what, (x, y, w, h), (pw, ph)) in [("spine label", t.spine_label, x2(t.spine)), ("front label", t.front_label, x2(t.front))]
                .into_iter()
                .chain(t.band.map(|b| ("band", b, x2(t.spine))))
            {
                assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= pw && y + h <= ph, "{m:?} {what}");
            }
            assert!(t.caps.0 + t.caps.1 < t.spine.1, "{m:?} caps");
        }
    }

    #[test]
    fn systems_get_their_own_media_and_the_rest_a_generic_one() {
        for (system, want) in [
            ("snes", Medium::Snes),
            ("sfc", Medium::Snes),
            ("n64", Medium::N64),
            ("famicom", Medium::Nes),
            ("gbc", Medium::Gb),
            ("gba", Medium::Gba),
            ("genesis", Medium::MegaDrive),
            ("gamegear", Medium::MasterSystem),
            ("psx", Medium::Ps1),
            ("dreamcast", Medium::SegaDisc),
            ("saturn", Medium::SegaDisc),
            ("ps2", Medium::Ps2),
            ("gamecube", Medium::GameCube),
            ("wii", Medium::Wii),
            ("psp", Medium::Umd),
            ("nds", Medium::Ds),
            ("3ds", Medium::N3ds),
            ("atari2600", Medium::GenericCart),
            ("ngp", Medium::GenericCart),
            ("pcengine", Medium::GenericCart),
            ("3do", Medium::GenericDisc),
            ("wiiu", Medium::GenericDisc),
            ("ports", Medium::GenericDigital),
            ("pico-8", Medium::GenericDigital),
            ("xbox", Medium::Xbox),
            ("psvita", Medium::Vita),
            ("something-new", Medium::GenericDisc),
        ] {
            assert_eq!(Medium::of(system), want, "{system}");
        }
    }

    #[test]
    fn heights_keep_their_real_order() {
        let h = |m: Medium| m.size().h;
        // On the shelf: the GBA box, the Game Boy's, the NES box standing; the SNES and N64 boxes stand on their short
        // side as collectors keep them, as tall as the NES box (184 mm).
        assert!(h(Medium::Gba) < h(Medium::Gb) && h(Medium::Gb) < h(Medium::Nes));
        assert!(h(Medium::Snes) == h(Medium::Nes) && h(Medium::N64) == h(Medium::Nes));
        assert!(h(Medium::Ds) < h(Medium::Nes) && h(Medium::Nes) < h(Medium::Ps2));
        assert!(h(Medium::Ds) < h(Medium::Umd) && h(Medium::Umd) < h(Medium::Ps2));
        assert!(h(Medium::GameCube) < h(Medium::Ps2) && h(Medium::Ps1) < h(Medium::GameCube));
        let wide = |m: Medium| m.template_size().front > m.template_size().front_h;
        assert!(wide(Medium::Snes) && wide(Medium::N64) && !wide(Medium::Nes), "the SNES and N64 boxes lie wide");
        assert_eq!(Medium::Snes.template_size().h, Medium::Snes.template_size().front, "its spine as long as it is wide");
    }

    /// 0.1.4: every game stands as a case; a cartridge is what is inside a cartridge system's box.
    #[test]
    fn every_system_stands_as_a_case_with_its_game_inside() {
        for system in ["snes", "n64", "nes", "gb", "gbc", "gba", "atari2600", "ngp", "megadrive", "gamegear", "psx", "ps2", "psp", "nds", "3ds", "xbox", "psvita", "something-new"] {
            let m = Medium::of(system);
            let g = m.game();
            let cart_system = crate::cabinet::FormFactor::of(system).is_cart();
            assert_eq!(cart_system, !g.is_round() && g != Game::Card && g != Game::Memory, "{system}: {m:?} holds {g:?}");
            if matches!(m, Medium::Snes | Medium::N64 | Medium::Nes | Medium::Gb | Medium::Gba) {
                assert!(m.is_cardboard(), "{system}: a cardboard box");
            }
        }
        assert_eq!(Medium::of("nds").game(), Game::Card);
        assert_eq!(Medium::of("psp").game(), Game::Umd);
        assert_eq!(Medium::of("xbox").game(), Game::Disc);
        assert_eq!(Medium::of("megadrive").game(), Game::MegaDrive);
        assert_eq!(Medium::of("ports").game(), Game::Memory);
        assert_eq!(Medium::of("atari7800").game(), Game::Cart);
    }

    /// 2026-10-29: the popular systems have cases of their own, every other one pocket-ui's one generic case,
    /// in one size per kind of medium.
    #[test]
    fn popular_systems_have_their_own_case_and_the_rest_one_generic_one() {
        for system in ["gb", "gbc", "gba", "nes", "snes", "n64", "megadrive", "genesis", "psx", "ps2", "psp", "nds", "gamecube", "wii", "dreamcast", "xbox"] {
            assert!(!Medium::of(system).is_generic(), "{system}");
        }
        for system in ["atari2600", "atarilynx", "ngpc", "wonderswan", "pcengine", "neogeo", "3do", "pcenginecd", "wiiu", "ps3", "ports", "pico-8", "tic-80", "scummvm"] {
            assert!(Medium::of(system).is_generic(), "{system}");
        }
        let size = |s: &str| Medium::of(s).template_size();
        assert_eq!(size("atari2600"), size("ngpc"), "one size per medium");
        assert_eq!(size("3do"), size("wiiu"));
    }

    /// One scale for everything (0.63 template pixels a millimetre): the templates are the real cases' sizes, within a
    /// pixel or two of rounding, and what is inside keeps its real size to its case.
    #[test]
    fn cases_and_games_keep_their_real_sizes_to_each_other() {
        for m in Medium::ALL {
            let (w, h) = m.mm();
            let t = m.template_size();
            assert!((t.front_h as f32 - h * 0.63).abs() <= 2.0, "{m:?}: {} px high, {h} mm", t.front_h);
            assert!((t.front as f32 - w * 0.63).abs() <= 3.0, "{m:?}: {} px wide, {w} mm", t.front);
        }
        let beside = |s: &str| {
            let m = Medium::of(s);
            m.game().size_beside(m, 400)
        };
        assert!(beside("gb").1 < beside("snes").1 && beside("gba").1 < beside("gb").1, "a GBA cartridge is smaller than a GB one, a SNES one big");
        assert!(beside("n64").0 > beside("gb").0 * 3 / 2);
        assert!(beside("nds").1 < 400 / 3, "a DS card is tiny beside its case");
        assert!(Game::Card.size_beside(Medium::Ds, 60).1 >= GAME_MIN, "never under the minimum");
        for m in Medium::ALL {
            let (gw, gh) = m.game().size_beside(m, 300);
            assert!(gh <= 300 && gw <= m.template_size().front * 300 / m.template_size().front_h + 2, "{m:?}: its game fits in it");
        }
    }

    #[test]
    fn every_game_template_is_its_size_and_its_label_inside() {
        for (i, g) in Game::DRAWN.into_iter().enumerate() {
            let t = &GAME_TEMPLATES[i];
            let s = g.pic().unwrap();
            assert_eq!((s.w as i32, s.h as i32), t.size, "{g:?}");
            let (x, y, w, h) = t.label;
            assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= t.size.0 && y + h <= t.size.1, "{g:?} label");
        }
        assert!(Game::Disc.pic().is_none() && Game::Umd.pic().is_none());
    }

    /// The game inside shows its cover, or without one its name, never an empty label.
    #[test]
    fn the_game_inside_shows_its_cover_or_its_name() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        let cover = Image { w: 40, h: 30, px: vec![0xd02020; 1200] };
        for g in Game::DRAWN {
            let h = if g == Game::Card { 120 } else { 200 };
            let with = game_pic(&mut text, g, h, look, "Chrono Trigger", Some(&cover), None).unwrap();
            assert_eq!(with.h, h, "{g:?}");
            let i = g.drawn().unwrap();
            let f = h as f32 / GAME_TEMPLATES[i].size.1 as f32;
            let (x, y, w, lh) = scale_rect(GAME_TEMPLATES[i].label, f);
            let (cx, cy) = (x + w / 2, y + lh / 2);
            assert_eq!(with.get(cx, cy) & 0xffffff, 0xd02020, "{g:?}: the cover in the middle of its label");
            let plain = game_pic(&mut text, g, h, look, "Chrono Trigger", None, None).unwrap();
            let colours: std::collections::HashSet<u32> = (y..y + lh).flat_map(|r| (x..x + w).map(move |c| (c, r))).map(|(c, r)| plain.get(c, r) & 0xffffff).collect();
            assert!(colours.len() > 3, "{g:?}: a plain label, not a hole");
        }
        assert!(game_pic(&mut text, Game::Disc, 200, look, "x", None, None).is_none());
    }

    /// Every disc template has its print in one flat colour, inside it, round about its middle for a disc; nothing
    /// is half transparent (pixel art).
    #[test]
    fn every_disc_template_has_a_print() {
        for k in DiscKind::ALL {
            let t = k.template();
            let (x, y, w, h) = t.print;
            assert!(w > t.sprite.w as i32 / 3 && h > t.sprite.h as i32 / 4, "{k:?}: print {:?}", t.print);
            assert!(x + w <= t.sprite.w as i32 && y + h <= t.sprite.h as i32, "{k:?}");
            assert!(t.sprite.px.iter().all(|p| matches!(p >> 24, 0 | 255)), "{k:?}: half transparent pixels");
            if k.is_round() {
                assert_eq!(t.sprite.w, t.sprite.h, "{k:?}: a disc is square");
                assert!(t.radii.0 > 4.0 && t.radii.1 <= t.sprite.w as f32 / 2.0 + 0.5, "{k:?}: {:?}", t.radii);
                // The hole is clear.
                let c = t.sprite.w / 2;
                assert_eq!(t.sprite.px[(c * t.sprite.w + c) as usize] >> 24, 0, "{k:?}: the hole");
            }
        }
    }

    /// The disc of each system: a GameCube's is the 8 cm one, the rest 12 cm, a UMD smaller still; Saturn, Dreamcast
    /// and Mega-CD keep their own (one case, three discs).
    #[test]
    fn each_system_has_its_disc() {
        assert_eq!(Game::of("gamecube", "F-Zero GX (USA).rvz"), Game::MiniDisc);
        assert_eq!(Game::of("ps2", "x.iso"), Game::Disc);
        let beside = |s: &str| Game::of(s, "x").size_beside(Medium::of(s), 300).1;
        assert!(beside("gamecube") < beside("ps2") && beside("psp") < beside("gamecube"), "UMD < 8 cm < 12 cm");
        assert_eq!((DiscKind::of("saturn"), DiscKind::of("dreamcast"), DiscKind::of("segacd")), (DiscKind::Saturn, DiscKind::Dreamcast, DiscKind::Cd));
        assert_eq!((DiscKind::of("psx"), DiscKind::of("psp"), DiscKind::of("3do")), (DiscKind::Ps1, DiscKind::Umd, DiscKind::Cd));
        for k in DiscKind::ALL {
            assert!(DiscKind::ALL.iter().filter(|o| o.template().sprite.px == k.template().sprite.px).count() == 1, "{k:?}: its own picture");
        }
    }

    /// 15.11. (tester and Lead; the photos of real UMDs, Commons "Pursuit Force UMD (front)" and "Cars UMD"): with its label upright a
    /// UMD is straight at the top (its chamfered corner) and rounded at the bottom, where PSP and the controller symbol are printed.
    /// Ours was the other way up: round end on top, which is a UMD upside down.
    /// Missed before: the tests checked that the print was filled, never the shell's shape.
    #[test]
    fn a_umd_is_straight_at_the_top_and_rounded_at_the_bottom_as_with_its_label_upright() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x141416, tape: false };
        let p = disc_pic(&mut text, DiscKind::Umd, 300, look, "Burnout Dominator", None);
        let row = |y: i32| (0..p.w).filter(|&x| p.get(x, y) >> 24 != 0).count();
        let (top, bottom) = (row(0), row(p.h - 1));
        assert!(top > bottom + p.w as usize / 10, "straight end up ({top} px wide), rounded end down ({bottom} px wide)");
    }

    /// 0.9: a floppy disk or a tape without its own label or box art has its name written on its paper label by hand, and
    /// at a size too small for letters a stroke of ink (the Spectrum's tape showed a blank label in the
    /// Cabinet); its label is never blank paper.
    #[test]
    fn a_disk_or_tape_without_art_has_its_name_written_on_its_label() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x141416, tape: false };
        for g in [Game::Floppy35, Game::Floppy525, Game::Tape] {
            let ((_, th), (lx, ly, lw, lh)) = label_cell(g).unwrap();
            for h in [40, 70, 140, 300] {
                // Against the same disk with no name on it: what the writing (or its stroke) put on the paper.
                let (p, bare) = (game_pic(&mut text, g, h, look, "Turrican II", None, None).unwrap(), game_pic(&mut text, g, h, look, "", None, None).unwrap());
                let f = p.h as f32 / th as f32;
                let (x0, y0, x1, y1) = ((lx as f32 * f) as i32, (ly as f32 * f) as i32, ((lx + lw) as f32 * f) as i32, ((ly + lh) as f32 * f) as i32);
                let ink = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| {
                    let (a, b) = (p.get(x, y), bare.get(x, y));
                    let d = |s: u32| ((a >> s & 0xff) as i32 - (b >> s & 0xff) as i32).abs();
                    d(16) + d(8) + d(0) > 150
                });
                assert!(ink.count() >= 3, "{g:?} {h} px high: a blank label");
            }
        }
    }

    /// A printed disc shows the cover in its print and the title on its ring when large enough; no cover, the title
    /// on the cover's colour; nothing of the template's print colour is left, and the hole stays clear.
    #[test]
    fn a_disc_is_printed_with_its_cover_or_its_title() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x141416, tape: false };
        // Red art with some texture (a flat colour would be trimmed as a margin, `trim_bands`).
        let (cw, ch) = (140u32, 200u32);
        let cover = Image { w: cw, h: ch, px: (0..cw * ch).map(|i| 0xd00000 | ((i % cw * 37 + i / cw * 11) % 64) << 8 | (i % cw * 5 % 48)).collect() };
        let is_red = |p: u32| p >> 24 == 255 && p >> 16 & 0xff == 0xd0 && p >> 8 & 0xff < 64 && p & 0xff < 48;
        for k in DiscKind::ALL {
            for h in [80, 160, 300] {
                let with = disc_pic(&mut text, k, h, look, "Castlevania: Symphony of the Night", Some(&cover));
                assert_eq!(with.h, h, "{k:?}");
                assert!(with.px.iter().all(|p| p >> 24 == 0 || p & 0xffffff != PRINT), "{k:?} {h}: print colour left");
                let red = with.px.iter().filter(|p| is_red(**p)).count();
                assert!(red > (h * h) as usize / 20, "{k:?} {h}: the cover's art shows ({red})");
                let plain = disc_pic(&mut text, k, h, look, "Castlevania: Symphony of the Night", None);
                assert!(plain.px.iter().all(|p| p >> 24 == 0 || p & 0xffffff != PRINT), "{k:?} {h}: print colour left");
                if k.is_round() {
                    assert_eq!(with.get(with.w / 2, with.h / 2) >> 24, 0, "{k:?}: the hole");
                }
                if h == 300 {
                    // The title: light pixels on the ring (with a cover) or above the hole (without).
                    let light = |p: &Pic, y0: i32, y1: i32| (y0..y1).flat_map(|y| (0..p.w).map(move |x| (x, y))).filter(|&(x, y)| luma(p.get(x, y) & 0xffffff) > 180 && p.get(x, y) >> 24 == 255).count();
                    // (A PlayStation's and a Saturn's label is printed to the rim: the art runs out there, no ring for a title.)
                    if k.is_round() && k.has_ring() {
                        assert!(light(&with, h * 3 / 4, h) > 40, "{k:?}: the title on the ring");
                    }
                    assert!(light(&plain, 0, h) > 40, "{k:?}: the title without a cover");
                }
            }
        }
    }

    /// Every disc and the UMD, with a cover from `DISC_COVERS` (`<kind>.png`) and without, to look at
    /// (`cargo test --release disc_prints_to_look_at -- --ignored`, PNGs in `DISC_OUT`).
    #[test]
    #[ignore]
    fn disc_prints_to_look_at() {
        let (Some(covers), Some(out)) = (std::env::var_os("DISC_COVERS"), std::env::var_os("DISC_OUT")) else { return };
        let (covers, out) = (std::path::PathBuf::from(covers), std::path::PathBuf::from(out));
        let mut text = Text::new();
        for k in DiscKind::ALL {
            let name = format!("{k:?}").to_lowercase();
            let cover = crate::image::load_image(&covers.join(format!("{name}.png")));
            let look = cover.as_ref().and_then(|c| cover_colors(&c.px)).map_or(Look { color: 0x2a3a6a, band: 0x7a6cb0, plastic: 0x141416, tape: false }, |(c, a)| Look { color: c, band: a, plastic: 0x141416, tape: false });
            let title = std::fs::read_to_string(covers.join(format!("{name}.txt"))).unwrap_or_else(|_| "Game Title".into());
            for (tag, h) in [("big", 300), ("small", 126)] {
                for (with, c) in [("cover", cover.as_ref()), ("plain", None)] {
                    let p = disc_pic(&mut text, k, h, look, title.trim(), c);
                    let rgba: Vec<u8> = p.px.iter().flat_map(|q| [(q >> 16) as u8, (q >> 8) as u8, *q as u8, (q >> 24) as u8]).collect();
                    let f = std::fs::File::create(out.join(format!("{name}-{tag}-{with}.png"))).unwrap();
                    let mut e = png::Encoder::new(f, p.w as u32, p.h as u32);
                    e.set_color(png::ColorType::Rgba);
                    e.set_depth(png::BitDepth::Eight);
                    e.write_header().unwrap().write_image_data(&rgba).unwrap();
                }
            }
        }
    }

    /// A PlayStation's and a Saturn's label is printed to within a millimetre of the rim: the cover's art runs out to the
    /// edge, no black ring round it (which made a tipped disc look like a thick puck).
    #[test]
    fn a_playstation_or_saturn_disc_is_printed_almost_to_its_rim() {
        let mut text = Text::new();
        let look = Look { color: 0x2a3a6a, band: 0x7a6cb0, plastic: 0x141416, tape: false };
        let (w, h) = (64u32, 64u32);
        let cover = Image { w, h, px: (0..w * h).map(|i| (((i % w) * 5 + (i / w) * 3) % 24) | 0xd02000).collect() };
        for kind in [DiscKind::Ps1, DiscKind::Saturn] {
            let p = disc_pic(&mut text, kind, 300, look, "Game", Some(&cover));
            let (cx, cy, r) = (p.w as f32 / 2.0, p.h as f32 / 2.0, p.h as f32 / 2.0);
            // Along six directions below the middle, just inside the rim: still the cover's red.
            for deg in [100.0f32, 130.0, 160.0, 200.0, 230.0, 260.0] {
                let (s, c) = deg.to_radians().sin_cos();
                let (x, y) = ((cx + c * r * 0.93) as i32, (cy + s * r * 0.93) as i32);
                let px = p.get(x, y);
                assert!(px >> 16 & 0xff > 0x90 && px >> 24 == 0xff, "{kind:?} at {deg} degrees, 93 % out: {px:08x} is not the cover's art");
            }
        }
    }

    /// Distinct ink at the four corners and centre must survive both the fit and the shell mask.
    #[test]
    fn every_sticker_keeps_the_whole_cover() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        let ink = [0xf01020, 0x10f020, 0x1020f0, 0xf0f020, 0x10f0f0];
        let mut lost = Vec::new();
        for (w, h) in [(100, 100), (80, 140), (150, 90)] {
            let px = (0..w * h).map(|i| {
                let (x, y) = (i % w * 10 / w, i / w * 10 / h);
                match (x, y) {
                    (0, 0) => ink[0], (9, 0) => ink[1], (0, 9) => ink[2], (9, 9) => ink[3],
                    (4..=5, 4..=5) => ink[4], _ => 0x342858,
                }
            }).collect();
            let cover = Image { w, h, px };
            let mut check = |name: String, p: Pic| {
                for colour in ink {
                    if !p.px.contains(&(0xff00_0000 | colour)) {
                        lost.push(format!("{name} {w}x{h} lost {colour:06x}"));
                    }
                }
            };
            for g in Game::DRAWN.into_iter().chain([Game::Card3ds, Game::NeoGeoPocket, Game::WonderSwan, Game::Lynx]) {
                check(format!("{g:?}"), game_pic(&mut text, g, 240, look, "Game", Some(&cover), None).unwrap());
            }
            for k in DiscKind::ALL {
                check(format!("{k:?}"), disc_pic(&mut text, k, 240, look, "Game", Some(&cover)));
            }
        }
        assert!(lost.is_empty(), "{}", lost.join("\n"));
    }

    /// A GBA cartridge's label keeps its rounded corners (plastic there, cover or not), and shows the top of the box art,
    /// where its title is; an N64 label keeps the rounded top of its recess.
    #[test]
    fn cartridge_labels_keep_their_shape_and_show_the_title_end() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        // Square box art: a red top half (the title), a blue bottom half, both with some texture (a flat area at an
        // edge would be taken for a case's margin, `trim_bands`).
        let (w, h) = (100u32, 100u32);
        let px = (0..w * h).map(|i| (((i % w) * 7 + (i / w) * 3) % 32) | if i / w < h / 2 { 0xd02000 } else { 0x2020c0 }).collect();
        let cover = Image { w, h, px };
        for g in [Game::Gba, Game::N64] {
            let i = g.drawn().unwrap();
            let f = 300.0 / GAME_TEMPLATES[i].size.1 as f32;
            let (x, y, lw, lh) = scale_rect(GAME_TEMPLATES[i].label, f);
            for cover in [Some(&cover), None] {
                let pic = game_pic(&mut text, g, 300, look, "Golden Sun", cover, None).unwrap();
                // The label's top left corner is the shell's plastic: a neutral grey, not art or paper.
                let c = pic.get(x, y) & 0xffffff;
                let (r, gg, b) = (c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff);
                assert!(r.abs_diff(gg) < 12 && gg.abs_diff(b) < 12, "{g:?}: the label's corner stays plastic ({c:06x})");
            }
            let pic = game_pic(&mut text, g, 300, look, "Golden Sun", Some(&cover), None).unwrap();
            // Both the title and the foot of the cover stay inside the rounded shell.
            let middle = |row| pic.get(x + lw / 2, y + row) & 0xffffff;
            assert!(middle(lh / 4) >> 16 > 0xb0, "{g:?}: missing title");
            assert!(middle(lh * 3 / 4) & 0xff > 0xb0, "{g:?}: missing foot");
        }
    }

    /// An N64 box's spine is printed in its cover's colour with the red block at its top (US boxes), not black.
    #[test]
    fn an_n64_spine_is_its_cover_with_the_red_block() {
        let mut text = Text::new();
        let look = Look { color: 0x2a6ab0, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        let s = spine(&mut text, Medium::N64, 1.0, look, "Super Mario 64");
        let t = Medium::N64.template();
        let (bx, by, bw, bh) = t.at(t.band.unwrap(), shelf_scale());
        let reds = (by..by + bh).flat_map(|r| (bx..bx + bw).map(move |c| (c, r))).filter(|&(c, r)| {
            let p = s.get(c, r);
            (p >> 16 & 0xff) > 150 && (p >> 8 & 0xff) < 60
        });
        assert!(reds.count() > (bw * bh / 4) as usize, "the red block");
        let (lx, ly, lw, lh) = t.at(t.spine_label, shelf_scale());
        let blue = (ly..ly + lh).flat_map(|r| (lx..lx + lw).map(move |c| (c, r))).filter(|&(c, r)| {
            let p = s.get(c, r);
            (p & 0xff) > (p >> 16 & 0xff) + 40
        });
        assert!(blue.count() > (lw * lh / 2) as usize, "the spine in the cover's colour");
    }

    /// ScreenScraper's spine photos (live run 26.11.2026): the SNES's and the N64's lie, title left to right; on the
    /// shelf a spine stands with its title top to bottom. A lying photo is turned a quarter clockwise: its left end
    /// (where the title starts) at the top.
    #[test]
    fn a_lying_spine_photo_stands_up_reading_top_to_bottom() {
        let (w, h) = (300u32, 40u32);
        let px = (0..w * h).map(|i| if i % w < 30 { 0xff0000 } else if i / w < 4 { 0x00ff00 } else { 0x202020 }).collect();
        let up = upright_spine(&Image { w, h, px }).unwrap();
        assert_eq!((up.w, up.h), (40, 300));
        assert_eq!(up.px[(5 * up.w + 20) as usize], 0xff0000, "the left end on top");
        assert_eq!(up.px[(150 * up.w + up.w - 2) as usize], 0x00ff00, "the photo's top edge on the right, where the letters' tops face");
        // A standing one stays as it is; a long one is kept at most SPINE_PHOTO_EDGE long.
        let tall = Image { w: 90, h: 900, px: vec![0x123456; 81_000] };
        let kept = upright_spine(&tall).unwrap();
        assert_eq!((kept.w, kept.h), (40, SPINE_PHOTO_EDGE));
        assert_eq!(kept.px[0], 0x123456);
    }

    /// A square or nearly square picture is no spine (a wrong file, a box front): the painted spine stays.
    #[test]
    fn a_picture_that_is_no_spine_stays_off_the_shelf() {
        assert!(upright_spine(&Image { w: 200, h: 180, px: vec![0; 36_000] }).is_none());
        assert!(upright_spine(&Image { w: 0, h: 0, px: Vec::new() }).is_none());
    }

    /// 26.11.2026 (something overlapped the spine): a real spine shows whole, never cut and never stretched, and
    /// nothing is written over it. Every case, with a photo far thinner than its spine and one far thicker: the photo's
    /// four edges (marked in their own colours) are all on the spine, its shape is kept, the rest is the photo's edge
    /// colour, and the case's top (where a sticker goes) stays the template's.
    #[test]
    fn a_real_spine_shows_whole_never_cut_or_stretched_and_nothing_over_it() {
        let mut text = Text::new();
        let look = Look { color: 0x2a6ab0, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        // Body grey; the top quarter red, the bottom quarter blue, the left and right quarters green and yellow.
        let photo = |w: u32, h: u32| {
            let px = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    if y < h / 4 { 0xd02020 } else if y >= h - h / 4 { 0x2020d0 } else if x < w / 4 { 0x20d020 } else if x >= w - w / 4 { 0xd0d020 } else { 0x808080 }
                })
                .collect();
            Image { w, h, px }
        };
        for m in Medium::ALL {
            let (rx, ry, rw, rh) = spine_photo_rect(m, 1.0);
            for (pw, ph) in [(64u32, 1600u32), (200, 400)] {
                let p = photo_spine(m, 1.0, look, &photo(pw, ph)).unwrap_or_else(|| panic!("{m:?}: a photo always shows"));
                let plain = spine_with(&mut text, m, 1.0, look, "", 24.0);
                assert_eq!((p.w, p.h), (plain.w, plain.h), "{m:?}: as big as the painted spine");
                assert_eq!(p.get(rx + rw / 2, 0), plain.get(rx + rw / 2, 0), "{m:?}: the case's own top stays");
                let inside = |c: u32| (ry..ry + rh).any(|y| (rx..rx + rw).any(|x| p.get(x, y) & 0xffffff == c));
                for (c, edge) in [(0xd02020, "top"), (0x2020d0, "bottom"), (0x20d020, "left"), (0xd0d020, "right")] {
                    assert!(inside(c), "{m:?} {pw}x{ph}: the photo's {edge} edge is on the spine, not cut off");
                }
                // Its shape: the photo's grey middle (half its width, half its height; the room beside the photo carries on
                // the edges' colours, never this grey) drawn in the photo's proportions.
                let rows: Vec<i32> = (ry..ry + rh).filter(|&y| (rx..rx + rw).any(|x| p.get(x, y) & 0xffffff == 0x808080)).collect();
                let cols: Vec<i32> = (rx..rx + rw).filter(|&x| (ry..ry + rh).any(|y| p.get(x, y) & 0xffffff == 0x808080)).collect();
                let (dh, dw) = (rows.len() as f32, cols.len() as f32);
                let want = pw as f32 / ph as f32;
                assert!((dw - dh * want).abs() <= 3.0, "{m:?} {pw}x{ph}: shape kept, not stretched ({dw}x{dh} drawn for {pw}x{ph})");
            }
        }
    }

    /// 26.11.2026 (the spine colours looked off): a real spine keeps the photo's own colours (nothing tints, dulls or
    /// palettes it; its mean colour is the photo's), and the case round it is a neutral grey, never the cover's colour.
    #[test]
    fn a_real_spine_keeps_its_colours_and_stands_in_a_neutral_case() {
        let red = Look { color: 0xd02020, band: 0xe0c020, plastic: 0x333333, tape: false };
        for m in [Medium::N64, Medium::Snes, Medium::Gba, Medium::Nes, Medium::Gb] {
            let (rx, ry, rw, rh) = spine_photo_rect(m, 1.0);
            // A green and blue photo of exactly the print's shape (no edge fill).
            let (w, h) = (rw as u32 * 4, rh as u32 * 4);
            let photo = Image { w, h, px: (0..w * h).map(|i| if (i / w) % 40 < 20 { 0x30a040 } else { 0x2050c0 }).collect() };
            let p = photo_spine(m, 1.0, red, &photo).unwrap();
            let mean = |px: &[u32]| {
                let n = px.len().max(1) as u64;
                [16, 8, 0].map(|s| px.iter().map(|&c| (c >> s & 0xff) as u64).sum::<u64>() / n)
            };
            let drawn: Vec<u32> = (ry..ry + rh).flat_map(|y| (rx..rx + rw).map(move |x| (x, y))).map(|(x, y)| p.get(x, y) & 0xffffff).collect();
            let (a, b) = (mean(&drawn), mean(&photo.px));
            assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 4), "{m:?}: the photo's own colours ({a:?} drawn, {b:?} in the photo)");
            // Round it (sides and top of the case): grey, no red or yellow of the cover.
            let frame: Vec<u32> = (0..p.h).flat_map(|y| (0..p.w).map(move |x| (x, y))).filter(|&(x, y)| !(rx..rx + rw).contains(&x) || !(ry..ry + rh).contains(&y)).map(|(x, y)| p.get(x, y)).filter(|c| c >> 24 != 0).map(|c| c & 0xffffff).collect();
            let coloured = frame.iter().filter(|&&c| {
                let (r, g, b) = ((c >> 16 & 0xff) as i32, (c >> 8 & 0xff) as i32, (c & 0xff) as i32);
                r.max(g).max(b) - r.min(g).min(b) > 40
            });
            assert!(coloured.count() * 20 < frame.len().max(1), "{m:?}: the case round a real spine is neutral, not the cover's colour");
        }
    }

    /// On a DS case our drawn head (its grey cap) stood over the real spine's own head. On the plastic
    /// cases whose insert runs the whole spine the photo starts as near the top as the sides; nothing of the template's
    /// head shows between.
    #[test]
    fn a_real_spine_on_a_plastic_case_runs_its_whole_height() {
        let look = Look { color: 0x777777, band: 0x555555, plastic: 0x333333, tape: false };
        for m in [Medium::Ds, Medium::N3ds, Medium::Ps2, Medium::Ps1, Medium::Wii, Medium::GameCube, Medium::Umd, Medium::Xbox] {
            let (lx, ly, _, _) = spine_label_rect(m, 1.0);
            let (rx, ry, _, rh) = spine_photo_rect(m, 1.0);
            assert!(ry <= lx.max(1) && ry < ly, "{m:?}: from the top ({ry}), not below the head ({ly})");
            let photo = Image { w: 40, h: 600, px: vec![0x10c010; 24_000] };
            let p = photo_spine(m, 1.0, look, &photo).unwrap();
            assert!((ry..ry + rh).all(|y| p.get(rx + 2, y) & 0xffffff == 0x10c010), "{m:?}: the photo all the way");
        }
    }

    /// No title over a real spine: the same photo with any game gives the same spine (the painted spine writes its title).
    #[test]
    fn a_real_spine_has_no_title_written_over_it() {
        let look = Look { color: 0x777777, band: 0x555555, plastic: 0x333333, tape: false };
        let photo = Image { w: 60, h: 600, px: (0..36_000).map(|i| if (i / 60) % 40 < 20 { 0xffffff } else { 0x101010 }).collect() };
        let a = photo_spine(Medium::Gba, 1.0, look, &photo).unwrap();
        let b = photo_spine(Medium::Gba, 1.0, Look { color: 0x123456, ..look }, &photo).unwrap();
        let (rx, ry, rw, rh) = spine_photo_rect(Medium::Gba, 1.0);
        assert!((ry..ry + rh).all(|y| (rx..rx + rw).all(|x| a.get(x, y) == b.get(x, y))), "the print is the photo, whatever the game");
        let fitted = spine_photo_fit(&photo, rw, rh).unwrap();
        assert!((0..rh).all(|y| (0..rw).all(|x| a.get(rx + x, ry + y) & 0xffffff == fitted.px[(y * rw + x) as usize])), "the photo alone, no letters");
    }

    /// A thin disc case spine (a light logo band over a dark body) set in a wider slot: the room at its sides keeps each
    /// row's own tone, never one grey of all its edges (a look at the disc spines, 03.12.2026).
    #[test]
    fn a_thin_spine_keeps_its_tones_out_to_the_slots_sides() {
        let (w, h) = (60u32, 1024u32);
        let photo = Image { w, h, px: (0..w * h).map(|i| if i / w < 128 { 0xf0f0f0 } else { 0x141418 }).collect() };
        let fitted = spine_photo_fit(&photo, 12, 100).unwrap();
        for y in [2, 8] {
            assert_eq!(fitted.px[(y * 12) as usize], 0xf0f0f0, "row {y}: the logo band's white out to the side");
        }
        for y in [40, 90] {
            assert_eq!(fitted.px[(y * 12 + 11) as usize], 0x141418, "row {y}: the body's dark out to the side");
        }
    }




    /// `spine_photo_fit` with what holds for every fit: the photo itself is untouched (every pixel as the plain box filter
    /// gives it, centred), and the same photo lying in a lying slot gives the same picture turned (the room above and below
    /// a photo thicker than its slot follows the same rule as the room beside one).
    fn fit_checked(photo: &Image, w: i32, h: i32) -> Image {
        let fitted = spine_photo_fit(photo, w, h).unwrap();
        let (fw, fh) = if photo.w as i64 * h as i64 > photo.h as i64 * w as i64 {
            (w as u32, (photo.h as u64 * w as u64 / photo.w as u64) as u32)
        } else {
            ((photo.w as u64 * h as u64 / photo.h as u64) as u32, h as u32)
        };
        let body = resample(photo, (0.0, 0.0, photo.w as f32, photo.h as f32), fw, fh);
        let (ox, oy) = ((w as u32 - fw) / 2, (h as u32 - fh) / 2);
        for y in 0..fh {
            let at = ((oy + y) * w as u32 + ox) as usize;
            assert_eq!(&fitted.px[at..at + fw as usize], &body.px[(y * fw) as usize..((y + 1) * fw) as usize], "photo row {y} untouched");
        }
        let turn = |i: &Image| Image { w: i.h, h: i.w, px: (0..i.w * i.h).map(|n| i.px[((n % i.h) * i.w + n / i.h) as usize]).collect() };
        assert!(spine_photo_fit(&turn(photo), h, w).unwrap().px == turn(&fitted).px, "lying, the same picture turned");
        fitted
    }

    /// Real ScreenScraper spines (04.12.2026) often end in a sliver of something else: Animal Crossing's GameCube spine
    /// has two columns of the front cover's green beside its black logo band, Patapon's PSP spine an orange one beside
    /// white, Gran Turismo 4's PS2 spine a light cut line. Pulled out to the slot's sides, that sliver stood as a coloured
    /// bar beside the photo. The room beside it takes the tone from a little inside; the photo keeps every pixel.
    #[test]
    fn a_sliver_at_a_real_spines_edge_is_not_pulled_out_beside_it() {
        for (w, slot_w) in [(55u32, 17u32), (8, 9)] {
            let h = w * 20;
            // A black spine (two blacks a shade apart, as a photo has); its last two columns the front cover's green, its
            // first one a light cut line.
            let px = (0..w * h).map(|i| match i % w { 0 => 0xe0e0e0, x if x >= w - 2 => 0x32ac2f, x if x % 2 == 1 => 0x010101, _ => 0x000000 }).collect();
            // As the shelf keeps it: at most SPINE_PHOTO_EDGE long (20 x 400 for the 55 x 1100 one).
            let photo = upright_spine(&Image { w, h, px }).unwrap();
            let fitted = fit_checked(&photo, slot_w as i32, 144);
            let fw = photo.w * 144 / photo.h;
            let ox = (slot_w - fw) / 2;
            let beside: Vec<u32> = (0..slot_w).filter(|&x| x < ox || x >= ox + fw).collect();
            assert!(beside.len() >= 2, "{w} px: room on both sides");
            for y in 0..144u32 {
                for &x in &beside {
                    let c = fitted.px[(y * slot_w + x) as usize];
                    assert!([16, 8, 0].iter().all(|s| c >> s & 0xff < 0x18), "{w} px: row {y} x {x}: black beside a black spine, not {c:06x}");
                }
            }
        }
    }

    /// A logo that runs to a real spine's edge (Burnout 3's on the PS2) left horizontal streaks of its letters in the room
    /// beside the photo, one per row. A thin mark at the edge stays in the photo; beside it the spine's own tone runs on.
    #[test]
    fn a_logo_at_a_real_spines_edge_does_not_streak_beside_it() {
        let (w, h) = (55u32, 680u32);
        // A dark red spine; across it, edge to edge, white letters a few photo rows high, every 60 rows.
        let px = (0..w * h).map(|i| if (30..35).contains(&((i / w) % 60)) { 0xffffff } else { 0x601010 }).collect();
        let fitted = fit_checked(&upright_spine(&Image { w, h, px }).unwrap(), 17, 144);
        for y in 0..144u32 {
            for x in [0u32, 16] {
                assert_eq!(fitted.px[(y * 17 + x) as usize], 0x601010, "row {y}: the spine's red beside it, no white streak");
            }
        }
        assert!((0..144u32).any(|y| fitted.px[(y * 17 + 8) as usize] >> 8 & 0xff > 0x80), "the letters stay in the photo");
    }

    /// A light first or last row (a cut line across the top of a photo) is no tone of the spine: the room beside the photo
    /// stays the spine's own colour right to its ends.
    #[test]
    fn a_line_across_a_real_spines_end_does_not_streak_beside_it() {
        let (w, h) = (8u32, 160u32);
        let px = (0..w * h).map(|i| if i / w == 0 || i / w == h - 1 { 0xffffff } else { 0x101820 }).collect();
        let fitted = fit_checked(&Image { w, h, px }, 17, 160);
        for y in [0u32, 1, 158, 159] {
            assert_eq!(fitted.px[(y * 17) as usize], 0x101820, "row {y}: the spine's colour beside it, not the line's white");
        }
    }

    /// Gran Turismo 4's spine has red and blue stripes running to its edge between white: the room beside it shows those
    /// colours as they are, never a violet or pink blended from them.
    #[test]
    fn stripes_at_a_real_spines_edge_never_blend_into_a_colour_it_lacks() {
        let (w, h) = (52u32, 680u32);
        let px = (0..w * h).map(|i| match (i / w) % 24 { 0..=7 => 0xd02020, 8..=15 => 0x2040c0, _ => 0xffffff }).collect();
        let photo = upright_spine(&Image { w, h, px }).unwrap();
        let fitted = fit_checked(&photo, 17, 150);
        // The colours the drawn photo has (its own rows across a stripe's edge included).
        let fw = photo.w * 150 / photo.h;
        let ox = (17 - fw) / 2;
        let drawn: Vec<u32> = (0..150u32).flat_map(|y| (ox..ox + fw).map(move |x| (x, y))).map(|(x, y)| fitted.px[(y * 17 + x) as usize]).collect();
        let dist = |a: u32, b: u32| -> u32 { [16, 8, 0].iter().map(|s| (a >> s & 0xff).abs_diff(b >> s & 0xff)).sum() };
        for y in 0..150u32 {
            for x in [0u32, 16] {
                let c = fitted.px[(y * 17 + x) as usize];
                assert!(drawn.iter().any(|&d| dist(c, d) <= 24), "row {y} x {x}: {c:06x} is no colour of the photo");
            }
        }
    }

    /// The PS2's PlayStation box at the top of a real spine reaches close to its edges inside the black header (Gran
    /// Turismo 4: white to 2 px of the right edge; Shadow of the Colossus: to 4 px). Beside the photo the header stays
    /// black, at the top as further down, and the white box shows only in the photo.
    #[test]
    fn a_logo_box_near_a_real_spines_edge_stays_inside_the_photo() {
        let (w, h) = (52u32, 680u32);
        // As Gran Turismo 4's: a black header (rows 0..200) with the white box (rows 10..48, columns 8..50), then a light
        // body.
        let px = (0..w * h)
            .map(|i| match (i % w, i / w) {
                (x, y) if (10..48).contains(&y) && (8..50).contains(&x) => 0xfcfcfc,
                (_, y) if y < 200 => 0x000000,
                _ => 0xe8e8e8,
            })
            .collect();
        let fitted = fit_checked(&upright_spine(&Image { w, h, px }).unwrap(), 17, 150);
        let header = 200 * 150 / 680;
        for y in 0..header - 2 {
            for x in [0u32, 1, 15, 16] {
                assert_eq!(fitted.px[(y * 17 + x) as usize], 0x000000, "row {y} x {x}: the header's black, not the box's white");
            }
        }
        assert!((0..header).any(|y| fitted.px[(y * 17 + 8) as usize] == 0xfcfcfc), "the box in the photo");
        assert_eq!(fitted.px[(100 * 17) as usize], 0xe8e8e8, "the light body beside it below");
    }

    /// Only the plain margin from the case insert comes off the cover.
    #[test]
    fn a_case_margin_stops_at_the_first_printed_pixel() {
        // 120 x 80 artwork in red with a grey margin of 4 round it (a case's front round a cover of another shape).
        let (w, h) = (128u32, 88u32);
        let mut px = vec![0x808080u32; (w * h) as usize];
        for y in 4..84 {
            for x in 4..124 {
                px[(y * w + x) as usize] = 0xc00000 | ((x * 37 + y * 11) % 200) << 8 | (x * 5 % 64);
            }
        }
        let mut insert = Image { w, h, px };
        let t = trim_bands(&insert);
        insert.px[65] = 0xff2020;
        assert_eq!(trim_bands(&insert).h, h);
        assert_eq!((t.w, t.h), (120, 80));
        assert!(t.px.iter().all(|p| p >> 16 & 0xff > 0x80), "no grey margin left");
        // A picture without bands stays as it is.
        let plain = Image { w: 60, h: 40, px: (0..2400u32).map(|i| 0x204080 + (i * 37 % 97) * 0x10101).collect() };
        assert_eq!(trim_bands(&plain).w, 60);
    }

    /// Spine colour selection ignores the GBA's silver strip.
    #[test]
    fn a_systems_side_strip_is_cut_off_the_label() {
        let (w, h) = (100u32, 100u32);
        let art = |x: u32, y: u32| 0x3070c0 ^ ((x * 13 + y * 7) % 32) << 8;
        // The strip with its lettering: a dark column with a straight edge, an eighth in.
        let strip: Vec<u32> = (0..w * h)
            .map(|i| match i % w {
                9..=12 => 0x202020,
                x if x < 18 => 0xd8d8d8 - (i / w % 8),
                x => art(x, i / w),
            })
            .collect();
        let t = trim_system_band(&Image { w, h, px: strip }, Game::Gba);
        assert!((80..=83).contains(&t.w) && t.h == h, "{}x{}", t.w, t.h);
        assert!(t.px.iter().all(|p| p & 0xff > 0x80), "no silver left");
        let plain = Image { w, h, px: (0..w * h).map(|i| art(i % w, i / w)).collect() };
        // A GBA box always has its strip: where none shows, the usual part goes.
        assert_eq!(trim_system_band(&plain, Game::Gba).w, w - 22, "the usual strip");
        // A Super Famicom / PAL box has none unless it shows; an N64 box has none.
        assert_eq!(trim_system_band(&plain, Game::Snes).w, w, "no strip, nothing cut");
        assert_eq!(trim_system_band(&plain, Game::N64).w, w);
    }

    /// With real box art (`POCKETUI_TEST_COVERS=<dir>` holding gba/, gb/, snes/ and n64/ box art PNGs, e.g. the libretro
    /// thumbnails of a library; not in the repository): the strip is gone from every GBA, US SNES and US N64 label, and no label
    /// loses more than the strip's part of its picture.
    #[test]
    fn real_covers_lose_their_side_strip() {
        let Some(dir) = std::env::var_os("POCKETUI_TEST_COVERS") else {
            eprintln!("SKIPPED: POCKETUI_TEST_COVERS not set");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let mut seen = 0;
        for (system, g, side) in [("gba", Game::Gba, 0), ("snes", Game::SnesUs, 1), ("gb", Game::Gb, 0), ("n64", Game::N64, 1)] {
            let Ok(files) = std::fs::read_dir(dir.join(system)) else { continue };
            for f in files.flatten() {
                let Some(img) = crate::image::load_image(&f.path()) else { continue };
                let tb = trim_bands(&img);
                let t = trim_system_band(&tb, g);
                let kept = t.w as f32 / img.w as f32;
                eprintln!("{system} {:?}: {}x{} bands {}x{} strip {}x{}", f.file_name(), img.w, img.h, tb.w, tb.h, t.w, t.h);
                // US boxes all carry the strip: a sixth to a third of the width goes, never more.
                assert!((0.68..=0.94).contains(&kept), "{system} {:?}: kept {kept:.2} of the width", f.file_name());
                // The cut side's edge column is not the strip's colour any more: it differs from the old edge column.
                let edge = |im: &Image, x: u32| (0..im.h).map(|y| im.px[(y * im.w + x) as usize]).collect::<Vec<_>>();
                let (old, new) = if side == 0 { (edge(&img, 0), edge(&t, 0)) } else { (edge(&img, img.w - 1), edge(&t, t.w - 1)) };
                assert_ne!(old, new, "{system} {:?}", f.file_name());
                seen += 1;
            }
        }
        assert!(seen > 5, "no covers read from {dir:?}");
    }

    /// A label without a cover writes the whole title, smaller or on more lines, never cut while it can fit.
    #[test]
    fn a_label_title_fits_its_label() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        for (w, h) in [(120, 80), (90, 70), (200, 120)] {
            let mut p = Pic::new(w + 10, h + 10, 0xff000000);
            label_title(&mut text, &mut p, (5, 5, w, h), look, "N64 Game Title Long Name");
            let ink = ink_on(mix(look.color, 0x000000, 60));
            let inked = p.px.iter().filter(|q| **q & 0xffffff == ink).count();
            assert!(inked > 30, "{w}x{h}: the title is written");
            // Nothing outside the label.
            for y in 0..p.h {
                for x in 0..p.w {
                    if !(5..5 + w).contains(&x) || !(5..5 + h).contains(&y) {
                        assert_eq!(p.get(x, y), 0xff000000, "{w}x{h}: ink at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_cover_is_taken_off_a_front_whole() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        for m in [Medium::Snes, Medium::Ps2, Medium::Ds] {
            let (_, _, lw, lh) = label_rect(m, 1.0);
            let cover = art::cover_fit(&Image { w: 4, h: 3, px: vec![0x20c040; 12] }, lw, lh);
            let f = front(&mut text, m, 1.0, look, "x", Some(&cover), None, "");
            let got = cover_of(&f, m, 1.0);
            assert_eq!((got.w as i32, got.h as i32), (lw, lh), "{m:?}");
            assert!(got.px.iter().filter(|p| **p == 0x20c040 || (**p >> 8 & 0xff) > 0xb0).count() > got.px.len() / 2, "{m:?}");
        }
    }

    /// A game without box art still shows something you can read: its system's colour on the label, its name on the
    /// spine, and a front with a plain label and its name (never an empty case).
    #[test]
    fn without_a_cover_a_case_still_shows_its_name() {
        let mut text = Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        for m in Medium::ALL {
            let spine = spine(&mut text, m, 1.0, look, "Chrono Trigger");
            let (x, y, w, h) = m.template().at(m.template().spine_label, shelf_scale());
            let ink = ink_on(spine_print(m).and_then(|(paper, _)| paper).unwrap_or(look.color));
            let inked = (y..y + h).flat_map(|r| (x..x + w).map(move |c| (c, r))).filter(|&(c, r)| spine.get(c, r) & 0xffffff == ink).count();
            assert!(inked > 20, "{m:?}: the title on the spine ({inked} pixels)");
            let front = front(&mut text, m, 1.0, look, "Chrono Trigger", None, None, "Atari 2600");
            let (fx, fy, fw, fh) = label_rect(m, 1.0);
            let colours: std::collections::HashSet<u32> = (fy..fy + fh).flat_map(|r| (fx..fx + fw).map(move |c| (c, r))).map(|(c, r)| front.get(c, r) & 0xffffff).collect();
            assert!(colours.len() > 8, "{m:?}: the plain front has a gradient and its name, not one flat colour");
        }
    }

    /// A GBA, SNES or Game Boy box's spine is in its cover's colour, with its system's band at the top: a red cover
    /// gives a red spine, not the white or grey print every box of the system shared (on the R36S:
    /// 2026-11-24: nearly every European GBA and SNES spine on the shelf was white or grey).
    #[test]
    fn a_nintendo_box_spine_wears_its_covers_colour() {
        let mut text = Text::new();
        let red = 0xc02028;
        let look = Look { color: red, band: 0x20a040, plastic: 0x9c99a2, tape: false };
        for m in [Medium::Gba, Medium::Snes, Medium::Gb] {
            let s = spine(&mut text, m, 1.0, look, "");
            let t = m.template();
            let (x, y, w, h) = t.at(t.spine_label, shelf_scale());
            let c = s.get(x + w / 2, y + h / 2) & 0xffffff;
            let (r, g, b) = (c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff);
            assert!(r > 150 && g < 70 && b < 70, "{m:?}: spine {c:06x}, cover red {red:06x}");
            // The band keeps the system's colour, whatever the cover.
            if let (Some(band), Some((_, sys))) = (t.band, spine_print(m)) {
                let (bx, by, bw, bh) = t.at(band, shelf_scale());
                let got = s.get(bx + bw / 2, by + bh / 2) & 0xffffff;
                let d = |s: u32| ((got >> s & 0xff) as i32 - (sys >> s & 0xff) as i32).abs();
                assert!(d(16) < 40 && d(8) < 40 && d(0) < 40, "{m:?}: band {got:06x}, system {sys:06x}");
            }
        }
    }

    #[test]
    fn n3ds_retail_fallback_spine_is_white_with_red_header_and_sharp_dark_title() {
        let mut text = Text::new();
        let dark_cover = Look { color: 0x182848, band: 0x305080, plastic: 0x9c99a2, tape: false };
        let s = &spine(&mut text, Medium::N3ds, 1.0, dark_cover, "Mario Kart 7");
        let t = Medium::N3ds.template();
        let f = shelf_scale();
        let (x, y, w, h) = t.at(t.spine_label, f);
        // Header above the spine label keeps the white 3DS plastic and red 3DS mark.
        let red_header = (0..y).flat_map(|r| (0..s.w).map(move |c| s.get(c, r) & 0xffffff))
            .filter(|&c| (c >> 16 & 0xff) > 150 && (c >> 8 & 0xff) < 70 && (c & 0xff) < 70)
            .count();
        assert!(red_header >= 10, "3DS fallback spine header should keep its red mark ({red_header} px)");
        // Retail 3DS spine insert paper is crisp white even for a dark cover, with dark sharp title ink.
        let ink = ink_on(0xf2f2f0);
        let white_paper = (y..y + h).flat_map(|r| (x..x + w).map(move |c| s.get(c, r) & 0xffffff))
            .filter(|&c| (c >> 16 & 0xff) > 205 && (c >> 8 & 0xff) > 205 && (c & 0xff) > 205)
            .count();
        let dark_ink = (y..y + h).flat_map(|r| (x..x + w).map(move |c| s.get(c, r) & 0xffffff))
            .filter(|&c| c == ink)
            .count();
        assert!(white_paper > (w * h) as usize / 2, "3DS fallback spine paper should be retail white ({white_paper} of {})", w * h);
        assert!(dark_ink > 20, "3DS fallback spine title should render in sharp dark ink ({dark_ink} px)");
    }

    /// Every box of one system is exactly the same size, whatever its title and its cover's colours (a white one, a
    /// black one, a long title), and its outline is the same on all of them, so none looks bigger.
    #[test]
    fn every_box_of_one_system_has_the_same_size_and_edge() {
        let mut text = Text::new();
        let looks = [
            Look { color: 0xf4f4f0, band: 0xd02020, plastic: 0x9c99a2, tape: false },
            Look { color: 0x101014, band: 0x2050c0, plastic: 0x9c99a2, tape: false },
            Look { color: 0xc02030, band: 0xf0d020, plastic: 0x9c99a2, tape: false },
        ];
        let titles = ["F-Zero", "Castlevania - Aria of Sorrow", "Mario & Luigi - Superstar Saga", "Boktai - The Sun Is in Your Hand"];
        for m in Medium::ALL {
            for k in [1.0, 0.6, 1.2] {
                let mut sizes = std::collections::HashSet::new();
                let mut fronts = std::collections::HashSet::new();
                let mut edges = std::collections::HashSet::new();
                for look in looks {
                    for title in titles {
                        let p = spine(&mut text, m, k, look, title);
                        sizes.insert((p.w, p.h));
                        if m.is_cardboard() {
                            edges.insert((p.get(0, p.h / 2), p.get(p.w - 1, p.h / 2), p.get(p.w / 2, 0)));
                        }
                    }
                    let f = front(&mut text, m, k, look, "x", None, None, "");
                    fronts.insert((f.w, f.h));
                }
                assert_eq!(sizes.len(), 1, "{m:?} at {k}: spines {sizes:?}");
                assert_eq!(fronts.len(), 1, "{m:?} at {k}: fronts {fronts:?}");
                assert!(edges.len() <= 1, "{m:?} at {k}: edges {edges:?}");
            }
        }
    }

    /// Trailer frames, 2026-10-29: "Advance…", "Donkey Kon…", "Prince of Persia - The Sa…" on spines with room. A long
    /// title shrinks, goes on two lines across a thick box, loses its subtitle, and is cut with "…" only after that.
    #[test]
    fn long_titles_fit_their_spine_before_any_is_cut() {
        let mut text = Text::new();
        // A SNES box's spine label (it stands on its short side: 91 template pixels long) at two screen pixels a
        // template pixel.
        let (thick, len) = ((20.0 * 2.0) as i32, (91.0 * 2.0) as i32 - 8);
        for title in ["Donkey Kong Country", "Super Mario All-Stars", "Prince of Persia - The Sands of Time", "Street Fighter II - The World Warrior"] {
            let (lines, px, _) = spine_fit(&mut text, title, thick, len, 30.0);
            assert!(lines.iter().all(|l| !l.ends_with('…')), "{title}: {lines:?} at {px}");
            assert!(px >= 21, "{title}: readable ({px})");
            assert!(lines.iter().all(|l| !l.starts_with('-') && !l.ends_with('-')), "{title}: no dash at a line's end: {lines:?}");
        }
        // At three screen pixels a template pixel (the Mini V2), two lines across it: the subtitle on a line of its own.
        let (lines, ..) = spine_fit(&mut text, "Prince of Persia - The Sands of Time", 60, 91 * 3 - 12, 30.0);
        assert_eq!(lines, ["Prince of Persia", "The Sands of Time"], "the subtitle on a line of its own");
        // A thin spine with no room for two lines: the part that tells the game apart goes before anything is cut.
        let (lines, ..) = spine_fit(&mut text, "Astro Boy - Omega Factor", 30, 80, 30.0);
        assert_eq!(lines, ["Omega Factor"]);
        // A short title stays at the size asked for.
        assert_eq!(spine_fit(&mut text, "F-Zero", thick, len, 30.0), (vec!["F-Zero".to_string()], 30, crate::text::Face::Title));
        // A short number at the end never stands alone on the second line ("Super Mario
        // Bros." over a lone "3" on the 640 x 480 shelf).
        for (title, room) in [("Super Mario Bros. 3", "Super Mario Bros."), ("Final Fantasy VI", "Final Fantasy")] {
            for px in [21u32, 24, 30] {
                let l = text.width(crate::text::Face::Title, px, room) + 4;
                let (lines, ..) = spine_fit(&mut text, title, 200, l, px as f32 / 0.7);
                if lines.len() == 2 {
                    assert!(lines[1].contains(' '), "{title} at {px}: {lines:?}");
                }
            }
        }
        // Only a title too long for anything is cut, at the least size.
        let (lines, px, _) = spine_fit(&mut text, "Supercalifragilistic Expialidocious Adventures", 30, 80, 30.0);
        assert!(lines[0].ends_with('…') && px == 16, "{lines:?} {px}");
    }

    /// The Brick's Nintendo 64 shelf (Retro, 1024x768, photo 2026-11-07): a spine's label 30 px across and 132 long showed
    /// "Conker's B…", "Diddy Kong…", "Super Sma…", "The Legend…" twice and "Mario Kar…". Every name stands whole or as the
    /// part that tells it apart, none is cut, and no two spines of a shelf read the same, in every font.
    #[test]
    fn brick_n64_spines_are_whole_or_tell_apart() {
        use crate::font_style::FontStyle;
        let shelf = [
            "Banjo-Kazooie", "Conker's Bad Fur Day", "Diddy Kong Racing", "GoldenEye 007", "Mario Kart 64", "Star Fox 64", "Super Mario 64",
            "Super Smash Bros.", "The Legend of Zelda - Majora's Mask", "The Legend of Zelda - Ocarina of Time",
        ];
        for style in [FontStyle::Barlow] {
            let mut text = Text::new().pinned_to(style);
            let mut seen: Vec<(String, String)> = Vec::new();
            for title in shelf {
                let (lines, px, _) = spine_fit(&mut text, title, 30, 132, 15.0);
                assert!(lines.iter().all(|l| !l.ends_with('…')), "{style:?} {title}: {lines:?} at {px}");
                assert!(px >= 16, "{style:?} {title}: {px}");
                seen.push((lines.join(" "), title.to_string()));
            }
            for (i, (a, ta)) in seen.iter().enumerate() {
                assert!(seen[i + 1..].iter().all(|(b, _)| a != b), "{style:?}: {ta} reads like another spine ({a})");
            }
            let get = |t: &str| seen.iter().find(|(_, x)| x == t).unwrap().0.clone();
            assert_eq!(get("The Legend of Zelda - Ocarina of Time"), "Ocarina of Time");
            assert_eq!(get("The Legend of Zelda - Majora's Mask"), "Majora's Mask");
            assert_eq!(get("Mario Kart 64"), "Mario Kart 64");
        }
        // A numbered main part tells the games apart, not the subtitle.
        let mut text = Text::new();
        assert_eq!(spine_fit(&mut text, "Donkey Kong Country 3 - Dixie Kong's Double Trouble!", 30, 140, 15.0).0, ["Donkey Kong Country 3"]);
        // Too long even so: the number stays, the first words go.
        assert_eq!(spine_fit(&mut text, "Donkey Kong Country 3 - Dixie Kong's Double Trouble!", 30, 120, 15.0).0, ["Kong Country 3"]);
        // A name that fits stays whole, with its leading "The".
        assert_eq!(spine_fit(&mut text, "The Legend of Zelda", 30, 132, 15.0).0, ["The Legend of Zelda"]);
    }

    /// The Pixel font is wider than Barlow Condensed: a title that fits a thin spine in Barlow still fits
    /// in them, a little smaller, not cut ("Chrono Trigg…" on a DS case in Pixel, 2026-10-30).
    #[test]
    fn a_wider_font_makes_the_spine_title_smaller_before_it_is_cut() {
        use crate::font_style::FontStyle;
        use crate::text::Face;
        let thick = 24;
        for style in [FontStyle::Barlow] {
            let mut text = Text::new().pinned_to(style);
            // A spine a little shorter than the title at 21 px in this font.
            let len = text.width(Face::Title, 21, "Chrono Trigger") * 9 / 10;
            let (lines, px, face) = spine_fit(&mut text, "Chrono Trigger", thick, len, 21.0);
            // Whole in every font: a size step down, or Barlow Condensed in a wider font.
            assert!(lines == ["Chrono Trigger"] && (STEP_DOWN_PX.contains(&px) || face == Face::Narrow), "{style:?}: {lines:?} at {px}");
            // Too long for the wide face at 21 px, but not for Barlow Condensed: in that, whole.
            let len = Text::new().pinned_to(FontStyle::Barlow).width(Face::Title, 21, "Final Fantasy Tactics Advance") + 2;
            let (lines, _, face) = spine_fit(&mut text, "Final Fantasy Tactics Advance", thick, len, 21.0);
            assert!(lines == ["Final Fantasy Tactics Advance"], "{style:?}: {lines:?}");
            // A wider font's title goes narrow (21 px) before it goes a size step down in its own face.
            assert_eq!(face == Face::Narrow, style != FontStyle::Barlow, "{style:?}: only a face that needs it goes narrow");
        }
    }


    #[test]
    fn every_shelf_with_room_gets_a_prop_beside_its_bookend() {
        assert!((0..100).all(|s| Prop::beside(s, 300).is_some_and(|p| p != Prop::Bookend)));
        assert!((0..100).all(|s| Prop::beside(s, 80).is_none_or(|p| p.pic().h <= 80)), "never taller than the room");
        let kinds: std::collections::HashSet<Prop> = (0..100).filter_map(|s| Prop::beside(s, 300)).collect();
        assert!(kinds.len() >= 3, "not the same plant on every shelf: {kinds:?}");
        assert_eq!(Prop::beside(7, 300), Prop::beside(7, 300));
    }

    #[test]
    fn props_are_small() {
        for p in Prop::ALL {
            let pic = p.pic();
            // A hi-fi is wider than a plant: the era rooms' stereos may take a little more of the shelf.
            let max_w = if matches!(p, Prop::Era90Hifi | Prop::Era00Stereo) { 155 } else { 125 };
            assert!(pic.w > 25 && pic.h > 40 && pic.h <= 160 && pic.w < max_w, "{p:?} {}x{}", pic.w, pic.h);
        }
    }

    #[test]
    fn the_accent_is_a_clear_colour_apart_from_the_main_one() {
        // A blue cover with a red logo: blue, then red.
        let mut px = vec![0x2050c0u32; 9000];
        px.extend(std::iter::repeat_n(0xd02020, 900));
        px.extend(std::iter::repeat_n(0xffffff, 100));
        let (main, accent) = cover_colors(&px).unwrap();
        assert!(main & 0xff > 0x80 && accent >> 16 & 0xff > 0x80, "{main:06x} {accent:06x}");
        // One colour only: the accent is the same.
        let (main, accent) = cover_colors(&[0x2050c0; 400]).unwrap();
        assert_eq!(main, accent);
        assert!(cover_colors(&[]).is_none());
    }

    #[test]
    fn ps1_clear_jewel_case_removes_opaque_black_left_bar_across_all_cover_types() {
        let mut text = Text::new();
        let look = Look { color: 0x355070, band: 0x6999bf, plastic: 0x202024, tape: false };
        let (px_ps1, _, pw_ps1, ph_ps1) = label_rect(Medium::Ps1, 1.0);
        let (px_sega, _, pw_sega, _) = label_rect(Medium::SegaDisc, 1.0);
        assert!(pw_ps1 > pw_sega && px_ps1 < px_sega / 2, "PS1 clear frame widens cover window ({pw_ps1} vs {pw_sega}, x={px_ps1} vs {px_sega})");

        // Compare PS1 clear left edge vs SegaDisc classic opaque black left tray bar.
        let (_, ps1_tpl) = Medium::Ps1.pics();
        let (_, sega_tpl) = Medium::SegaDisc.pics();
        let mean_col_luma = |s: &Sprite, x0: u32, x1: u32| -> u32 {
            let mut sum = 0u64;
            let mut n = 0u64;
            for y in 20..s.h - 20 {
                for x in x0..x1 {
                    sum += luma(s.px[(y * s.w + x) as usize] & 0xffffff) as u64;
                    n += 1;
                }
            }
            (sum / n.max(1)) as u32
        };
        let ps1_left = mean_col_luma(ps1_tpl, 1, 4);
        let sega_left = mean_col_luma(sega_tpl, 2, 16);
        assert!(ps1_left >= 120, "PS1 left rim is bright clear acrylic (luma {ps1_left})");
        assert!(sega_left <= 35, "SegaDisc retains classic black tray bar (luma {sega_left})");

        // 1. NTSC 1:1 booklet (black PlayStation strip on left, bright art on right): no double black bar.
        let (sw, sh) = (280u32, 280u32);
        let ntsc_sq = Image {
            w: sw,
            h: sh,
            px: (0..sh).flat_map(|_| (0..sw).map(|x| if x < 48 { 0x0c0c0e } else { 0xe8a828 })).collect(),
        };
        let fitted_sq = art::cover_fit_case(&ntsc_sq, pw_ps1, ph_ps1, Medium::Ps1);
        let front_sq = front(&mut text, Medium::Ps1, 1.0, look, "Croc", Some(&fitted_sq), None, "PS1");
        let hinge_x = px_ps1 + ((pw_ps1 - ph_ps1) / 2).max(2);
        let hinge_lumas: Vec<u32> = (24..front_sq.h - 24).map(|y| luma(front_sq.get(hinge_x, y) & 0xffffff)).collect();
        let hinge_mean: u32 = hinge_lumas.iter().sum::<u32>() / hinge_lumas.len().max(1) as u32;
        let hinge_span = hinge_lumas.iter().copied().max().unwrap_or(0) - hinge_lumas.iter().copied().min().unwrap_or(0);
        assert!((35..=95).contains(&hinge_mean), "PS1 NTSC 1:1 left hinge is dark smoked acrylic, neither black nor milky silver (luma {hinge_mean})");
        assert!(hinge_span >= 35, "PS1 NTSC 1:1 left hinge has distinct horizontal rib glints (span {hinge_span})");
        // Booklet right edge reaches the right clear acrylic rim with no dark pillarbox.
        let right_art = front_sq.get(px_ps1 + pw_ps1 - 2, front_sq.h / 2) & 0xffffff;
        assert!((right_art >> 16 & 0xff) > 180, "booklet fills flush right (got {right_art:06x})");

        // 2. Wide 320x275 NTSC cover: fills full expanded clear window with no double black template bar.
        let wide = Image { w: 320, h: 275, px: vec![0x3090d8; 320 * 275] };
        let fitted_wide = art::cover_fit_case(&wide, pw_ps1, ph_ps1, Medium::Ps1);
        let front_wide = front(&mut text, Medium::Ps1, 1.0, look, "Crash Bandicoot", Some(&fitted_wide), None, "PS1");
        let left_art = front_wide.get(px_ps1 + 2, front_wide.h / 2) & 0xffffff;
        assert!((left_art & 0xff) > 180, "wide cover starts immediately inside thin clear left rim ({left_art:06x})");

        // 3. Fallback covers (plain title card + homemade handwritten insert): dark smoked ribbed hinge on left.
        for fallback_look in [look, homemade(look, Medium::Ps1)] {
            let f = front(&mut text, Medium::Ps1, 1.0, fallback_look, "Croc", None, None, "PS1");
            let fb_lumas: Vec<u32> = (24..f.h - 24).map(|y| luma(f.get(hinge_x, y) & 0xffffff)).collect();
            let fb_hinge: u32 = fb_lumas.iter().sum::<u32>() / fb_lumas.len().max(1) as u32;
            let fb_span = fb_lumas.iter().copied().max().unwrap_or(0) - fb_lumas.iter().copied().min().unwrap_or(0);
            assert!((35..=95).contains(&fb_hinge), "PS1 fallback (tape={}) has dark smoked acrylic left hinge (luma {fb_hinge})", fallback_look.tape);
            assert!(fb_span >= 35, "PS1 fallback (tape={}) has crisp horizontal rib glints (span {fb_span})", fallback_look.tape);
        }
    }
}


/// Wording ready to print on a case: game/system/player names are literal; pocket-ui labels
/// are translated as a whole before the name painter fits or splits them.
pub fn printed_title(title: &str, name: bool) -> std::borrow::Cow<'_, str> {
    if name { std::borrow::Cow::Borrowed(title) }
    else { std::borrow::Cow::Owned(crate::i18n::tr(title)) }
}
