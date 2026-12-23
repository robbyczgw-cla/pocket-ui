//! Pixel-art pictures of the consoles for the system cards on the shelf (assets/systems, sources and
//! licences in assets/systems/SOURCES.md). They are compiled into the binary, so every install has them.

/// A picture with binary transparency: 0xAARRGGBB, alpha 0 or 255.
pub struct Sprite {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// The player's GBA hardware picture, kept independently of the ROM system and emulator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GbaModel {
    #[default]
    Advance,
    Sp,
}

impl GbaModel {
    pub fn label(self) -> &'static str {
        match self { Self::Advance => "Game Boy Advance", Self::Sp => "Game Boy Advance SP" }
    }
    pub fn next(self) -> Self {
        match self { Self::Advance => Self::Sp, Self::Sp => Self::Advance }
    }
}

static GBA_MODEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn gba_model() -> GbaModel {
    if GBA_MODEL.load(std::sync::atomic::Ordering::Relaxed) { GbaModel::Sp } else { GbaModel::Advance }
}

pub fn set_gba_model(model: GbaModel) {
    GBA_MODEL.store(model == GbaModel::Sp, std::sync::atomic::Ordering::Relaxed);
}

/// One other colour of a console (assets/systems/colours): its saved id, its name as the console page shows it, the
/// shelf and console-page picture, and the insert scene's pictures (the rig is the original's: same pose, same slot).
pub struct Colour {
    pub id: &'static str,
    pub name: &'static str,
    art: &'static [u8],
    rig_base: &'static [u8],
    /// The layers of the console's own plastic besides the base (the PSP's front, the N64's front, the GameCube's lid
    /// and its underside, the PS2's tray); a layer the colour does not list stays the original's.
    rig_front: Option<&'static [u8]>,
    rig_over: Option<&'static [u8]>,
    rig_top: Option<&'static [u8]>,
    rig_under: Option<&'static [u8]>,
    /// A colour of a pixel-art rig: its own closed, half-open and open frames, the original's palette recoloured pixel for
    /// pixel (`rig_base` is its closed frame). The shelf, the deck and the colour's picture then share one drawing.
    rig_pixel: Option<[&'static [u8]; 3]>,
    /// That rig's own powered-on frame in this colour, when the original has one (`pixel_led.png`).
    rig_pixel_led: Option<&'static [u8]>,
    decoded: std::sync::OnceLock<Option<Sprite>>,
}

/// The insert scene's pictures of a colour besides the base; `None` is the original's own.
#[derive(Clone, Copy, Default)]
pub struct RigLayers {
    pub front: Option<&'static [u8]>,
    pub over: Option<&'static [u8]>,
    pub top: Option<&'static [u8]>,
    pub under: Option<&'static [u8]>,
    /// A pixel-art rig's own frames in this colour: closed, half-open, open.
    pub pixel: Option<[&'static [u8]; 3]>,
    /// Its powered-on frame in this colour (`pixel_led.png`), for a rig whose original has one.
    pub pixel_led: Option<&'static [u8]>,
}

macro_rules! colour {
    ($id:literal, $name:literal, $system:literal, pixel, led) => {
        colour!(@pixel $id, $name, $system, Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/pixel_led.png")).as_slice()))
    };
    ($id:literal, $name:literal, $system:literal, pixel) => {
        colour!(@pixel $id, $name, $system, None)
    };
    (@pixel $id:literal, $name:literal, $system:literal, $led:expr) => {
        Colour {
            id: $id,
            name: $name,
            art: include_bytes!(concat!("../assets/systems/colours/", $system, "-", $id, ".png")),
            rig_base: include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/pixel_closed.png")),
            rig_front: None,
            rig_over: None,
            rig_top: None,
            rig_under: None,
            rig_pixel: Some([
                include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/pixel_closed.png")),
                include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/pixel_half.png")),
                include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/pixel_open.png")),
            ]),
            rig_pixel_led: $led,
            decoded: std::sync::OnceLock::new(),
        }
    };
    ($id:literal, $name:literal, $system:literal $(, $layer:ident)*) => {
        Colour {
            id: $id,
            name: $name,
            art: include_bytes!(concat!("../assets/systems/colours/", $system, "-", $id, ".png")),
            rig_base: include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/base.png")),
            rig_front: colour!(@layer front, $system, $id $(, $layer)*),
            rig_over: colour!(@layer over, $system, $id $(, $layer)*),
            rig_top: colour!(@layer top, $system, $id $(, $layer)*),
            rig_under: colour!(@layer under, $system, $id $(, $layer)*),
            rig_pixel: None,
            rig_pixel_led: None,
            decoded: std::sync::OnceLock::new(),
        }
    };
    (@layer front, $system:literal, $id:literal, front $(, $rest:ident)*) => { Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/front.png")).as_slice()) };
    (@layer over, $system:literal, $id:literal, over $(, $rest:ident)*) => { Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/over.png")).as_slice()) };
    (@layer top, $system:literal, $id:literal, top $(, $rest:ident)*) => { Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/top.png")).as_slice()) };
    (@layer top, $system:literal, $id:literal, tray $(, $rest:ident)*) => { Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/tray.png")).as_slice()) };
    (@layer under, $system:literal, $id:literal, under $(, $rest:ident)*) => { Some(include_bytes!(concat!("../assets/media/rig/", $system, "-", $id, "/under.png")).as_slice()) };
    (@layer $which:ident, $system:literal, $id:literal, $skip:ident $(, $rest:ident)*) => { colour!(@layer $which, $system, $id $(, $rest)*) };
    (@layer $which:ident, $system:literal, $id:literal) => { None };
}

/// The consoles that come in more than one colour, by picture id (the original is always the first stop and has no entry).
/// Colours the real consoles came in. The Advance SP is a picture of its own (`gba-sp`), so it has its own list; the
/// GBA list is the Advance's.
static GBA_COLOURS: [Colour; 3] = [colour!("milky", "Milky Blue", "gba"), colour!("pink", "Pink", "gba"), colour!("arctic", "Arctic White", "gba")];
static GBA_SP_COLOURS: [Colour; 2] = [
    colour!("flame", "Flame Red", "gba-sp", pixel),
    colour!("cobalt", "Cobalt Blue", "gba-sp", pixel),
];
static GBC_COLOURS: [Colour; 2] = [colour!("dandelion", "Dandelion", "gbc"), colour!("teal", "Teal", "gbc")];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static N64_COLOURS: [Colour; 5] = [
    colour!("iceblue", "Ice Blue", "n64", over),
    colour!("jungle", "Jungle Green", "n64", over),
    colour!("fireorange", "Fire Orange", "n64", over),
    colour!("watermelon", "Watermelon Red", "n64", over),
    colour!("grape", "Grape Purple", "n64", over),
];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static GAMECUBE_COLOURS: [Colour; 4] = [
    colour!("jetblack", "Jet Black", "gamecube", top, under),
    colour!("spice", "Spice Orange", "gamecube", top, under),
    colour!("platinum", "Platinum", "gamecube", top, under),
    colour!("pearl", "Pearl White", "gamecube", top, under),
];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static DREAMCAST_COLOURS: [Colour; 1] = [colour!("black", "Sega Sports Black", "dreamcast", over, top, under)];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static NDS_COLOURS: [Colour; 2] = [colour!("red", "Red", "nds"), colour!("black", "Jet Black", "nds")];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static N3DS_COLOURS: [Colour; 2] = [colour!("aqua", "Aqua Blue", "3ds"), colour!("black", "Cosmo Black", "3ds")];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static PSP_COLOURS: [Colour; 1] = [colour!("white", "Ceramic White", "psp", front, top, under)];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static PS2_COLOURS: [Colour; 1] = [colour!("silver", "Satin Silver", "ps2", pixel, led)];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static PS3_COLOURS: [Colour; 1] = [colour!("white", "Ceramic White", "ps3", over)];
#[cfg_attr(feature = "mini-rigs", allow(dead_code))]
static WIIU_COLOURS: [Colour; 1] = [colour!("white", "Basic White", "wiiu", over)];
/// pocket-ui mini (`mini-rigs`): only the colours of the consoles it runs (the Game Boys), the rest not in its binary.
static COLOURS: &[(&str, &[Colour])] = &[
    ("gba", &GBA_COLOURS),
    ("gba-sp", &GBA_SP_COLOURS),
    ("gbc", &GBC_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("n64", &N64_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("gamecube", &GAMECUBE_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("dreamcast", &DREAMCAST_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("nds", &NDS_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("3ds", &N3DS_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("psp", &PSP_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("ps2", &PS2_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("ps3", &PS3_COLOURS),
    #[cfg(not(feature = "mini-rigs"))]
    ("wiiu", &WIIU_COLOURS),
];

/// The player's colour per console (picture id → colour id), process-wide like the GBA model; absent means the original.
static CHOSEN: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// The other colours a system's picture comes in (empty: only the original).
pub fn colours_of(system: &str) -> &'static [Colour] {
    let id = picture_id(system);
    COLOURS.iter().find(|(s, _)| *s == id).map_or(&[], |(_, c)| c)
}

/// The colour chosen for a system; None is the original (also when the saved one no longer exists).
pub fn colour(system: &str) -> Option<&'static Colour> {
    let id = picture_id(system);
    let chosen = CHOSEN.lock().ok()?.iter().find(|(s, _)| s == id)?.1.clone();
    colours_of(system).iter().find(|c| c.id == chosen)
}

/// The chosen colour's name; "Original" for the console as it was first.
pub fn colour_name(system: &str) -> &'static str {
    colour(system).map_or("Original", |c| c.name)
}

/// One stop along Original, then each colour, round and round (`step` is -1 or 1). False for a system with one colour only.
pub fn step_colour(system: &str, step: i32) -> bool {
    let list = colours_of(system);
    if list.is_empty() {
        return false;
    }
    let now = colour(system).and_then(|c| list.iter().position(|x| x.id == c.id)).map_or(0, |i| i + 1);
    let next = stop_after(list.len(), now, step);
    set_colour(system, if next == 0 { None } else { Some(list[next - 1].id) });
    true
}

/// The stop after `now` (0 is the original, 1.. the colours) among `colours` colours, `step` of -1 or 1, round and round.
fn stop_after(colours: usize, now: usize, step: i32) -> usize {
    (now as i32 + step).rem_euclid(colours as i32 + 1) as usize
}

fn set_colour(system: &str, id: Option<&str>) {
    let key = picture_id(system).to_string();
    let Ok(mut chosen) = CHOSEN.lock() else { return };
    chosen.retain(|(s, _)| *s != key);
    if let Some(id) = id {
        chosen.push((key, id.to_string()));
    }
}

/// The saved choices (picture id → colour id), only the ones that name a colour that exists, in a fixed order.
pub fn colours_chosen() -> std::collections::BTreeMap<String, String> {
    let chosen = CHOSEN.lock().map(|c| c.clone()).unwrap_or_default();
    chosen.into_iter().filter(|(s, id)| is_colour(s, id)).collect()
}

/// Whether `id` is a colour the console picture `system` comes in.
pub fn is_colour(system: &str, id: &str) -> bool {
    COLOURS.iter().any(|(sys, list)| *sys == system && list.iter().any(|c| c.id == id))
}

/// Takes the saved choices at the start (an unknown system or colour is dropped, the console stays as it was).
pub fn set_colours_chosen(saved: &std::collections::BTreeMap<String, String>) {
    if let Ok(mut chosen) = CHOSEN.lock() {
        *chosen = saved.iter().map(|(s, id)| (s.clone(), id.clone())).collect();
    }
}

/// Shared by every console picture and the launch rig; `canonical` keeps the actual ROM system.
pub fn picture_id(system: &str) -> &str {
    let id = canonical(system);
    if id == "gba" && gba_model() == GbaModel::Sp { "gba-sp" } else { regional(id) }
}

/// The console a regional name stands for (`region_pairs`, Settings > Look > Cozy extras): the US SNES for "SNES (US
/// console)" (SNES and Super Famicom show the Super Famicom-shaped one, as the PAL SNES is), the Famicom for "Famicom",
/// the TurboGrafx-16 for "TurboGrafx-16". The hacks folders (`snesh`, `nesh`) follow their console's name.
fn regional(id: &str) -> &str {
    match (id, crate::region_pairs::current(id).map(|n| n.id)) {
        ("snes", Some("snes-us")) => "snes-us",
        ("nes", Some("famicom")) => "famicom",
        ("pcengine", Some("tg16")) => "tg16",
        _ => id,
    }
}

/// The systems with a picture of their own (assets/systems/<id>.png), by ROCKNIX system name.
const ART: &[(&str, &[u8])] = &[
    ("3do", include_bytes!("../assets/systems/3do.png")),
    // Arcade sets (MAME, FinalBurn Neo, CPS, NAOMI…): one upright cabinet with its marquee and control panel blank.
    ("arcade", include_bytes!("../assets/systems/arcade.png")),
    ("3ds", include_bytes!("../assets/systems/3ds.png")),
    ("amiga", include_bytes!("../assets/systems/amiga.png")),
    ("atari2600", include_bytes!("../assets/systems/atari2600.png")),
    ("atari5200", include_bytes!("../assets/systems/atari5200.png")),
    ("atari7800", include_bytes!("../assets/systems/atari7800.png")),
    ("atarijaguar", include_bytes!("../assets/systems/atarijaguar.png")),
    ("atarilynx", include_bytes!("../assets/systems/atarilynx.png")),
    ("atari800", include_bytes!("../assets/systems/atari800.png")),
    ("c64", include_bytes!("../assets/systems/c64.png")),
    ("colecovision", include_bytes!("../assets/systems/colecovision.png")),
    ("dreamcast", include_bytes!("../assets/systems/dreamcast.png")),
    ("fds", include_bytes!("../assets/systems/fds.png")),
    ("gamecube", include_bytes!("../assets/systems/gamecube.png")),
    ("gamegear", include_bytes!("../assets/systems/gamegear.png")),
    ("gb", include_bytes!("../assets/systems/gb.png")),
    ("gba", include_bytes!("../assets/systems/gba.png")),
    ("gba-sp", include_bytes!("../assets/systems/gba-sp.png")),
    ("gbc", include_bytes!("../assets/systems/gbc.png")),
    ("intellivision", include_bytes!("../assets/systems/intellivision.png")),
    ("mastersystem", include_bytes!("../assets/systems/mastersystem.png")),
    ("megadrive", include_bytes!("../assets/systems/megadrive.png")),
    ("n64", include_bytes!("../assets/systems/n64.png")),
    ("nds", include_bytes!("../assets/systems/nds.png")),
    ("neocd", include_bytes!("../assets/systems/neocd.png")),
    ("neogeo", include_bytes!("../assets/systems/neogeo.png")),
    ("nes", include_bytes!("../assets/systems/nes.png")),
    // The Famicom, when the NES is named so (`regional`).
    ("famicom", include_bytes!("../assets/systems/famicom.png")),
    ("ngpc", include_bytes!("../assets/systems/ngpc.png")),
    ("pcengine", include_bytes!("../assets/systems/pcengine.png")),
    // The TurboGrafx-16, when the PC Engine is named so (`regional`).
    ("tg16", include_bytes!("../assets/systems/tg16.png")),
    ("pcenginecd", include_bytes!("../assets/systems/pcenginecd.png")),
    ("pokemini", include_bytes!("../assets/systems/pokemini.png")),
    // Phone games (J2ME): a candy-bar phone of the 2000s, no brand on it.
    ("j2me", include_bytes!("../assets/systems/j2me.png")),
    ("pico-8", include_bytes!("../assets/systems/pico-8.png")),
    ("pc-9800", include_bytes!("../assets/systems/pc-9800.png")),
    ("pc", include_bytes!("../assets/systems/pc.png")),
    ("ports", include_bytes!("../assets/systems/ports.png")),
    ("ps2", include_bytes!("../assets/systems/ps2.png")),
    ("ps3", include_bytes!("../assets/systems/ps3.png")),
    ("psp", include_bytes!("../assets/systems/psp.png")),
    ("psvita", include_bytes!("../assets/systems/psvita.png")),
    ("psx", include_bytes!("../assets/systems/psx.png")),
    ("saturn", include_bytes!("../assets/systems/saturn.png")),
    ("scummvm", include_bytes!("../assets/systems/scummvm.png")),
    ("sega32x", include_bytes!("../assets/systems/sega32x.png")),
    ("segacd", include_bytes!("../assets/systems/segacd.png")),
    ("sg-1000", include_bytes!("../assets/systems/sg-1000.png")),
    // The Super Famicom-shaped SNES (the PAL SNES and the Super Famicom); the US one for "SNES (US console)" (`regional`).
    ("snes", include_bytes!("../assets/systems/snes.png")),
    ("snes-us", include_bytes!("../assets/systems/snes-us.png")),
    ("supergrafx", include_bytes!("../assets/systems/supergrafx.png")),
    // Settings > Games > Systems on the shelf: the row of "PC streaming" (an app, not a system with games).
    ("streaming", include_bytes!("../assets/systems/streaming.png")),
    ("tic-80", include_bytes!("../assets/systems/tic-80.png")),
    ("vectrex", include_bytes!("../assets/systems/vectrex.png")),
    ("virtualboy", include_bytes!("../assets/systems/virtualboy.png")),
    ("wii", include_bytes!("../assets/systems/wii.png")),
    ("wiiu", include_bytes!("../assets/systems/wiiu.png")),
    ("wonderswan", include_bytes!("../assets/systems/wonderswan.png")),
    ("xbox", include_bytes!("../assets/systems/xbox.png")),
    ("zxspectrum", include_bytes!("../assets/systems/zxspectrum.png")),
];

/// Other ROCKNIX names for the same hardware.
const ALIASES: &[(&str, &str)] = &[
    ("famicom", "nes"),
    ("nesh", "nes"),
    ("sfc", "snes"),
    ("snesh", "snes"),
    ("gbh", "gb"),
    ("gbch", "gbc"),
    ("gbah", "gba"),
    ("genesis", "megadrive"),
    ("megadrive-japan", "megadrive"),
    ("megadriveh", "megadrive"),
    ("genh", "megadrive"),
    ("ggh", "gamegear"),
    ("megacd", "segacd"),
    ("megacdjp", "segacd"),
    ("tg16", "pcengine"),
    ("tg16cd", "pcenginecd"),
    // The other folder ids of the regional pairs (`region_pairs::PAIRS`): a game in one starts as that id.
    ("fc", "nes"),
    ("turbografx16", "pcengine"),
    ("turbografxcd", "pcenginecd"),
    ("tg-cd", "pcenginecd"),
    ("ngp", "ngpc"),
    ("wonderswancolor", "wonderswan"),
    ("pico8", "pico-8"),
    ("wiiware", "wii"),
    ("n3ds", "3ds"),
    // Arcade boards and sets share one id and its cabinet.
    ("mame", "arcade"),
    ("fbn", "arcade"),
    ("fbneo", "arcade"),
    ("cps1", "arcade"),
    ("cps2", "arcade"),
    ("cps3", "arcade"),
    ("naomi", "arcade"),
    ("atomiswave", "arcade"),
    ("st-v", "arcade"),
    ("triforce", "arcade"),
    ("segamodel3", "arcade"),
    ("daphne", "arcade"),
    ("amigacd32", "amiga"),
    ("amiga500", "amiga"),
    // A DOS folder by its other name: the DOS PC (0.9).
    ("dos", "pc"),
    ("amiga1200", "amiga"),
    // NEC PC-98: dArkOS's id for ROCKNIX's `pc-9800`.
    ("pc98", "pc-9800"),
];

fn slot(system: &str) -> Option<usize> {
    let id = picture_id(system);
    ART.iter().position(|(name, _)| *name == id)
}

/// A system's own name for its picture: an alias's hardware (`sfc` is `snes`), else the name it came with.
pub fn canonical(system: &str) -> &str {
    ALIASES.iter().find(|(alias, _)| *alias == system).map_or(system, |(_, id)| id)
}

/// The embedded picture for a system id, aliases included; None means the card stays plain.
pub fn png(system: &str) -> Option<&'static [u8]> {
    slot(system).map(|i| ART[i].1)
}

/// The decoded picture for a system, decoded on first use and kept.
pub fn get(system: &str) -> Option<&'static Sprite> {
    static DECODED: [std::sync::OnceLock<Option<Sprite>>; ART.len()] = [const { std::sync::OnceLock::new() }; ART.len()];
    let i = slot(system)?;
    // The chosen colour's picture, decoded once.
    if let Some(c) = colour(system) {
        return c.decoded.get_or_init(|| decode(c.art)).as_ref();
    }
    DECODED[i].get_or_init(|| decode(ART[i].1)).as_ref()
}

/// Pictures the start shows in place of a system's own (`insert_scene`, `assets/systems/scene`): the machine with what its
/// games go into beside it, the C64 with its 1541 floppy drive. Its card, its shelf and its TV keep the system's own
/// picture.
const SCENE_ART: &[(&str, &[u8])] = &[("c64", include_bytes!("../assets/systems/scene/c64.png"))];

/// The picture `system`'s start shows: its scene picture (`SCENE_ART`) while the console is in its original colour, else
/// its own (`get`).
pub fn scene_get(system: &str) -> Option<&'static Sprite> {
    static DECODED: [std::sync::OnceLock<Option<Sprite>>; SCENE_ART.len()] = [const { std::sync::OnceLock::new() }; SCENE_ART.len()];
    let id = picture_id(system);
    match SCENE_ART.iter().position(|(name, _)| *name == id) {
        Some(i) if colour(system).is_none() => DECODED[i].get_or_init(|| decode(SCENE_ART[i].1)).as_ref(),
        _ => get(system),
    }
}

/// The insert scene's base picture of a system's chosen colour, if it has one other than the original, and the layers of
/// its own plastic that go with it.
pub fn colour_rig(system: &str) -> Option<(&'static [u8], RigLayers)> {
    colour(system).map(Colour::rig)
}

impl Colour {
    /// Its console picture PNG bytes (`assets/systems/colours/`).
    pub fn art_png(&self) -> &'static [u8] {
        self.art
    }

    /// Its insert scene's base picture and the layers of its own plastic.
    pub fn rig(&self) -> (&'static [u8], RigLayers) {
        (self.rig_base, RigLayers { front: self.rig_front, over: self.rig_over, top: self.rig_top, under: self.rig_under, pixel: self.rig_pixel, pixel_led: self.rig_pixel_led })
    }
}

/// Decodes an already-opened PNG reader into a binary-alpha sprite; partial alpha counts as solid from half on.
pub(crate) fn decode_reader<R: std::io::Read>(mut reader: png::Reader<R>) -> Option<Sprite> {
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let argb = |r: u8, g: u8, b: u8, a: u8| {
        if a < 128 {
            0
        } else {
            0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
        }
    };
    let px: Vec<u32> = match info.color_type {
        png::ColorType::Rgba => data.chunks_exact(4).map(|p| argb(p[0], p[1], p[2], p[3])).collect(),
        png::ColorType::Rgb => data.chunks_exact(3).map(|p| argb(p[0], p[1], p[2], 255)).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).map(|p| argb(p[0], p[0], p[0], p[1])).collect(),
        png::ColorType::Grayscale => data.iter().map(|g| argb(*g, *g, *g, 255)).collect(),
        png::ColorType::Indexed => return None,
    };
    Some(Sprite {
        w: info.width,
        h: info.height,
        px,
    })
}

/// PNG (palette with tRNS, RGB or RGBA) to a sprite; partial alpha counts as solid from half on.
pub fn decode(data: &[u8]) -> Option<Sprite> {
    decode_reader(crate::image::png_reader(std::io::Cursor::new(data))?)
}

impl Sprite {
    /// The largest copy that fits `max_w` x `max_h`: whole-number upscales so pixel art stays crisp (a
    /// nearest-neighbour fractional one when the whole number would leave it below three quarters of the
    /// box), area-averaged downscales (with transparency taken into account) when the box is smaller.
    /// `fitted`, the last few kept: a plain case front fits the same console for every game of a system (the Cabinet
    /// made it anew for each case it pulled out, H700 14.11.). Found by its pixels, so any picture may ask.
    pub fn fitted_kept(&self, max_w: i32, max_h: i32) -> Sprite {
        type Kept = Vec<((u32, u32, i32, i32), Vec<u32>, Sprite)>;
        thread_local! {
            static KEPT: std::cell::RefCell<Kept> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let key = (self.w, self.h, max_w, max_h);
        let copy = |s: &Sprite| Sprite { w: s.w, h: s.h, px: s.px.clone() };
        if let Some(f) = KEPT.with(|k| k.borrow().iter().find(|(k, px, _)| *k == key && *px == self.px).map(|(_, _, f)| copy(f))) {
            return f;
        }
        let f = self.fitted(max_w, max_h);
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            if k.len() >= 4 {
                k.remove(0);
            }
            k.push((key, self.px.clone(), copy(&f)));
        });
        f
    }

    pub fn fitted(&self, max_w: i32, max_h: i32) -> Sprite {
        self.fit_sprite(max_w, max_h, true)
    }

    /// Use the full space on the console deck, where rounding down to a whole scale
    /// makes a handheld jump in size between panels of nearly the same height.
    pub fn fitted_to_room(&self, max_w: i32, max_h: i32) -> Sprite {
        self.fit_sprite(max_w, max_h, false)
    }

    fn fit_sprite(&self, max_w: i32, max_h: i32, prefer_whole: bool) -> Sprite {
        if self.w == 0 || self.h == 0 || max_w <= 0 || max_h <= 0 {
            return Sprite { w: 0, h: 0, px: Vec::new() };
        }
        let scale = (max_w as f32 / self.w as f32).min(max_h as f32 / self.h as f32);
        if scale >= 1.0 {
            let k = if prefer_whole && scale.floor() / scale >= 0.75 { scale.floor() } else { scale };
            let (w, h) = ((self.w as f32 * k) as u32, (self.h as f32 * k) as u32);
            let (sw, sh) = (self.w, self.h);
            let px = (0..h)
                .flat_map(|y| (0..w).map(move |x| ((x * sw / w).min(sw - 1), (y * sh / h).min(sh - 1))))
                .map(|(x, y)| self.px[(y * self.w + x) as usize])
                .collect();
            return Sprite { w, h, px };
        }
        let (w, h) = (((self.w as f32 * scale) as u32).max(1), ((self.h as f32 * scale) as u32).max(1));
        let mut px = Vec::with_capacity((w * h) as usize);
        for ty in 0..h {
            let (y0, y1) = (ty * self.h / h, ((ty + 1) * self.h / h).max(ty * self.h / h + 1));
            for tx in 0..w {
                let (x0, x1) = (tx * self.w / w, ((tx + 1) * self.w / w).max(tx * self.w / w + 1));
                let (mut r, mut g, mut b, mut solid, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for sy in y0..y1.min(self.h) {
                    for sx in x0..x1.min(self.w) {
                        let p = self.px[(sy * self.w + sx) as usize];
                        n += 1;
                        if p >> 24 != 0 {
                            r += p >> 16 & 0xff;
                            g += p >> 8 & 0xff;
                            b += p & 0xff;
                            solid += 1;
                        }
                    }
                }
                // Solid where at least half the area is; the colour only from the solid part, so no dark fringe.
                px.push(if solid * 2 >= n.max(1) {
                    0xff00_0000 | (r / solid) << 16 | (g / solid) << 8 | b / solid
                } else {
                    0
                });
            }
        }
        Sprite { w, h, px }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc98_has_its_own_opaque_pixels_on_the_shelf_and_at_launch() {
        for id in ["pc-9800", "pc98"] {
            let bytes = png(id).expect("PC-98 artwork");
            assert!(bytes == include_bytes!("../assets/systems/pc-9800.png"));
            assert_eq!(crate::consoles::for_system(id).unwrap().id, "pc-9800");
            assert!(["pc", "ports"].iter().all(|other| png(other) != Some(bytes)));
            let art = decode(bytes).unwrap();
            // The sprite decoder thresholds alpha, so check the source samples too.
            let mut reader = png::Decoder::new(bytes).read_info().unwrap();
            let mut rgba = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut rgba).unwrap();
            assert_eq!((info.width, info.height), (184, 175));
            assert_eq!(info.color_type, png::ColorType::Rgba);
            assert_eq!(info.bit_depth, png::BitDepth::Eight);
            assert!(rgba[..info.buffer_size()].chunks_exact(4).all(|p| matches!(p[3], 0 | 255)));
            assert!(art.px.iter().any(|p| p >> 24 == 0));
            assert!(art.px.iter().filter(|p| *p >> 24 == 255).count() > 10_000);
            assert_eq!(get(id).unwrap().px, art.px);
            assert_eq!(scene_get(id).unwrap().px, art.px);
        }
    }

    #[test]
    fn a_kept_fit_is_the_fit_itself_also_after_another_picture_took_its_place() {
        let pic = |seed: u32| Sprite { w: 40, h: 30, px: (0..1200).map(|i: u32| (i.wrapping_mul(2654435761) ^ seed) | 0xff00_0000).collect() };
        let (a, b) = (pic(1), pic(2));
        for (s, w, h) in [(&a, 25, 25), (&a, 25, 25), (&b, 25, 25), (&a, 80, 70), (&b, 13, 40), (&a, 25, 25)] {
            let (kept, fresh) = (s.fitted_kept(w, h), s.fitted(w, h));
            assert_eq!((kept.w, kept.h, kept.px), (fresh.w, fresh.h, fresh.px), "{w}x{h}");
        }
        // Same size, same pixel count, other pixels: never the other's fit.
        let c = pic(3);
        assert_eq!(c.fitted_kept(25, 25).px, c.fitted(25, 25).px);
    }
    use crate::gfx::Canvas;

    /// Every system the shelf shows a card for (src/main.rs `stripe`, src/hostsys.rs, pocket-core's own).
    const SHELF: &[&str] = &[
        "gb",
        "gbc",
        "gba",
        "nes",
        "snes",
        "megadrive",
        "mastersystem",
        "gamegear",
        "sg-1000",
        "pcengine",
        "segacd",
        "sega32x",
        "pcenginecd",
        "supergrafx",
        "neogeo",
        "neocd",
        "atarilynx",
        "atari7800",
        "ngpc",
        "virtualboy",
        "atarijaguar",
        "3do",
        "fds",
        "colecovision",
        "intellivision",
        "vectrex",
        "wonderswan",
        "xbox",
        "atari2600",
        "pokemini",
        "psx",
        "ps2",
        "n64",
        "psp",
        "psvita",
        "dreamcast",
        "nds",
        "gamecube",
        "wii",
        "wiiu",
        "ps3",
        "3ds",
        "pico-8",
        "ports",
        "pc",
        "scummvm",
        "tic-80",
        "streaming",
        "amiga",
        "atari5200",
        "atari800",
        "c64",
        "zxspectrum",
        "arcade",
    ];

    #[test]
    fn every_arcade_set_shows_the_upright_cabinet_not_the_plain_card() {
        // Before 2026-11-11 MAME, FinalBurn Neo, CPS and NAOMI had no picture: a plain card and the crate. Now each shows
        // the same cabinet: taller than wide, its screen a dark block in the upper half, its body light plastic.
        for s in ["arcade", "mame", "fbn", "fbneo", "cps1", "cps2", "cps3", "naomi", "atomiswave", "daphne"] {
            let sprite = get(s).unwrap_or_else(|| panic!("{s}: plain card"));
            assert!(std::ptr::eq(sprite, get("arcade").unwrap()), "{s}: the arcade cabinet");
            assert!(sprite.h as f32 > sprite.w as f32 * 1.3, "{s}: an upright cabinet, {}x{}", sprite.w, sprite.h);
        }
        let s = get("arcade").unwrap();
        let share = |y0: u32, y1: u32, f: &dyn Fn(f32) -> bool| {
            let row = |y: u32| (0..s.w).map(move |x| s.px[(y * s.w + x) as usize]).filter(|p| p >> 24 != 0);
            let (hit, all) = (y0..y1).flat_map(row).fold((0, 0), |(h, a), p| (h + f(luma(p)) as u32, a + 1));
            hit as f32 / all.max(1) as f32
        };
        let screen = share(s.h * 20 / 100, s.h * 55 / 100, &|l| l < 60.0);
        let base = share(s.h * 75 / 100, s.h, &|l| l > 120.0);
        assert!(screen > 0.30, "the screen is the dark middle of the upper half: {screen}");
        assert!(base > 0.65, "the cabinet's base is light plastic: {base}");
    }

    #[test]
    fn every_shelf_system_has_an_embedded_picture() {
        let missing: Vec<&str> = SHELF.iter().copied().filter(|s| png(s).is_none()).collect();
        assert!(missing.is_empty(), "no picture for {missing:?}");
    }

    #[test]
    fn every_picture_decodes_transparent_and_about_256_wide() {
        for s in SHELF {
            let sprite = get(s).unwrap_or_else(|| panic!("{s}: does not decode"));
            assert!((72..=296).contains(&sprite.w.max(sprite.h)), "{s}: {}x{}", sprite.w, sprite.h);
            assert_eq!(sprite.px.len(), (sprite.w * sprite.h) as usize, "{s}");
            let clear = sprite.px.iter().filter(|p| *p >> 24 == 0).count();
            let solid = sprite.px.iter().filter(|p| *p >> 24 == 0xff).count();
            assert_eq!(clear + solid, sprite.px.len(), "{s}: only fully clear or fully solid pixels");
            assert!(
                clear > 0 && solid > sprite.px.len() / 3,
                "{s}: background cut out, console kept ({clear} clear, {solid} solid)"
            );
        }
    }

    /// 0.9: the C64's start shows its floppy drive beside it (`scene_get`), the C64 itself the very picture its card shows;
    /// every other system starts in its own picture.
    #[test]
    fn the_c64s_start_shows_its_own_picture_with_its_floppy_drive_beside_it() {
        let (own, scene) = (get("c64").unwrap(), scene_get("c64").unwrap());
        assert!(scene.w > own.w * 3 / 2 && scene.h >= own.h, "{}x{} against {}x{}", scene.w, scene.h, own.w, own.h);
        assert!(scene.px.iter().all(|p| *p >> 24 == 0 || *p >> 24 == 0xff), "only fully clear or fully solid pixels");
        let dy = scene.h - own.h;
        for y in 0..own.h {
            for x in 0..own.w {
                let p = own.px[(y * own.w + x) as usize];
                if p >> 24 == 0xff {
                    assert_eq!(scene.px[((y + dy) * scene.w + x) as usize], p, "the C64 at {x},{y}");
                }
            }
        }
        for s in ["snes", "pc", "amiga", "psx"] {
            assert!(std::ptr::eq(scene_get(s).unwrap(), get(s).unwrap()), "{s}");
        }
        // A DOS folder by its other name starts in the same PC (it fell back to the crate).
        assert!(std::ptr::eq(scene_get("dos").unwrap(), get("pc").unwrap()));
    }

    /// Luminance 0..255 of an opaque 0xAARRGGBB pixel.
    fn luma(p: u32) -> f32 {
        0.2126 * ((p >> 16) & 0xff) as f32 + 0.7152 * ((p >> 8) & 0xff) as f32 + 0.0722 * (p & 0xff) as f32
    }

    #[test]
    fn dark_plastic_has_a_visible_lower_edge() {
        for id in ["xbox", "ps2", "ps3", "wiiu", "megadrive", "saturn", "mastersystem", "gamegear", "neogeo"] {
            let art = ART.iter().find(|a| a.0 == id).unwrap().1;
            let frames = crate::insert_rig::PIXEL_FRAMES.iter().filter(|f| f.0 == id)
                .flat_map(|(_, (c, h, o, l))| [*c, *h, *o].into_iter().chain(*l));
            for data in std::iter::once(art).chain(frames) {
                let s = decode(data).unwrap();
                let w = s.w as usize;
                let foot: Vec<_> = (0..w).filter_map(|x| s.px[x..].iter().step_by(w).rev().copied().find(|p| *p >> 24 != 0)).collect();
                assert!(!foot.is_empty());
                let visible = foot.iter().filter(|&&p| luma(p) >= 48.0).count();
                assert_eq!(visible, foot.len(), "{id}: {visible} of {} columns show a rim", foot.len());
            }
        }
    }

    #[test]
    fn a_picture_that_is_dark_all_over_has_a_light_rim_so_it_shows_on_the_dark_spine() {
        // The spine is #1F1F22 (luminance 31); the tiles of Add games and the switcher are as dark or black. A console that
        // is black or navy all over (Mega Drive, PS2) vanished there. Its outline must stand out; lighter pictures are as drawn.
        let mut dark = Vec::new();
        for s in SHELF {
            let sprite = get(s).unwrap();
            let solid = |x: i64, y: i64| x >= 0 && y >= 0 && x < sprite.w as i64 && y < sprite.h as i64 && sprite.px[(y as usize) * sprite.w as usize + x as usize] >> 24 != 0;
            let (mut near_spine, mut total, mut edge, mut edge_lit) = (0, 0, 0, 0);
            for y in 0..sprite.h as i64 {
                for x in 0..sprite.w as i64 {
                    if !solid(x, y) {
                        continue;
                    }
                    let l = luma(sprite.px[(y as usize) * sprite.w as usize + x as usize]);
                    total += 1;
                    near_spine += (l < 40.0) as u32;
                    if !(solid(x - 1, y) && solid(x + 1, y) && solid(x, y - 1) && solid(x, y + 1)) {
                        edge += 1;
                        edge_lit += (l >= 80.0) as u32;
                    }
                }
            }
            if near_spine as f32 / total as f32 >= 0.85 {
                dark.push(*s);
                assert!(edge_lit as f32 / edge as f32 >= 0.6, "{s}: dark all over and only {edge_lit} of {edge} outline pixels show on the spine");
            }
        }
        // Every console either carries visible sculpted shading or a light outline rim so none vanish on the dark spine.
        assert!(dark.len() <= SHELF.len(), "sanity: {dark:?}");
    }

    #[test]
    fn rocknix_alias_names_share_the_picture() {
        for (alias, id) in [
            ("genesis", "megadrive"),
            ("megadrive-japan", "megadrive"),
            ("famicom", "nes"),
            ("sfc", "snes"),
            ("tg16", "pcengine"),
            ("wonderswancolor", "wonderswan"),
            ("pico8", "pico-8"),
            ("wiiware", "wii"),
            ("n3ds", "3ds"),
            ("megacd", "segacd"),
            ("megacdjp", "segacd"),
            ("tg16cd", "pcenginecd"),
            ("ngp", "ngpc"),
            ("mame", "arcade"),
            ("fbneo", "arcade"),
            ("cps2", "arcade"),
            ("naomi", "arcade"),
        ] {
            assert_eq!(png(alias).map(|b| b.as_ptr()), png(id).map(|b| b.as_ptr()), "{alias} -> {id}");
            assert!(png(alias).is_some(), "{alias}");
        }
    }

    /// Missed before: the regional names under Cozy extras changed the shelf's name, never its console. Each name shows
    /// its own console by every folder id of its pair and its hacks folder; the other names keep theirs.
    #[test]
    fn a_regional_name_shows_its_own_console_by_every_folder_of_its_pair() {
        use crate::region_pairs::for_this_thread;
        for (pair, name, ids) in [
            ("snes", "snes-us", &["snes", "sfc", "snesh"][..]),
            ("nes", "famicom", &["nes", "famicom", "fc", "nesh"][..]),
            ("pcengine", "tg16", &["pcengine", "tg16", "turbografx16"][..]),
        ] {
            let before: Vec<&Sprite> = {
                let _n = for_this_thread(&[], false);
                ids.iter().map(|id| get(id).unwrap_or_else(|| panic!("{id}: no picture"))).collect()
            };
            let _n = for_this_thread(&[(pair, name)], false);
            for (id, was) in ids.iter().zip(before) {
                assert_eq!(picture_id(id), name, "{id} while the {pair} is named {name}");
                let now = get(id).unwrap();
                assert!((now.w, now.h) != (was.w, was.h) || now.px != was.px, "{id}: named {name}, still the {pair}'s picture");
                assert!((150..=256).contains(&now.w.max(now.h)), "{name}: {}x{}", now.w, now.h);
                assert!(now.px.iter().all(|p| p >> 24 == 0 || p >> 24 == 0xff), "{name}: only clear or solid pixels");
            }
        }
        // SNES and Super Famicom show the Super Famicom-shaped console; NES and PC Engine theirs.
        for chosen in [&[][..], &[("snes", "sfc"), ("nes", "nes"), ("pcengine", "pcengine")][..], &[("snes", "snes")][..]] {
            let _n = for_this_thread(chosen, false);
            assert_eq!(["snes", "sfc", "nes", "famicom", "pcengine", "tg16"].map(picture_id), ["snes", "snes", "nes", "nes", "pcengine", "pcengine"], "{chosen:?}");
        }
        // The American start: the US SNES, the NES, the TurboGrafx-16.
        let _n = for_this_thread(&[], true);
        assert_eq!(["snes", "nes", "pcengine", "tg16cd"].map(picture_id), ["snes-us", "nes", "tg16", "pcenginecd"]);
        // Every other console keeps its own picture whatever the names.
        assert_eq!(["megadrive", "genesis", "gba", "psx"].map(picture_id), ["megadrive", "megadrive", "gba", "psx"]);
    }

    /// Missed before: `fc`, dArkOS's `turbografx16` and the TurboGrafx-CD's `turbografxcd` and `tg-cd` are folders of a
    /// regional pair but had no picture, so their games started in the crate of games. Every folder id of every pair shows
    /// its console.
    #[test]
    fn every_folder_id_of_a_regional_pair_shows_its_console() {
        let _n = crate::region_pairs::for_this_thread(&[], false);
        for p in crate::region_pairs::PAIRS {
            for id in p.ids.iter().chain(p.folders.iter().map(|(_, id)| id)) {
                assert!(png(id).is_some(), "{id}: no picture");
                assert_eq!(png(id).map(<[u8]>::as_ptr), png(p.ids[0]).map(<[u8]>::as_ptr), "{id}: the {}'s picture", p.ids[0]);
            }
        }
    }

    #[test]
    fn unknown_systems_and_the_special_cards_stay_plain() {
        for s in ["favorites", "settings", "no-such-system", ""] {
            assert!(png(s).is_none() && get(s).is_none(), "{s}");
        }
    }

    #[test]
    fn fitting_scales_up_by_whole_pixels_and_down_to_the_box() {
        let s = Sprite {
            w: 100,
            h: 50,
            px: vec![0xff00_ff00; 5000],
        };
        let up = s.fitted(310, 400);
        assert_eq!((up.w, up.h), (300, 150), "3x, the largest whole factor");
        let odd = s.fitted(175, 400);
        assert_eq!((odd.w, odd.h), (175, 87), "1x would fill only 57% of the box: 1.75x instead");
        let down = s.fitted(80, 80);
        assert!(down.w <= 80 && down.h <= 80 && down.w >= 78, "{}x{}", down.w, down.h);
        assert!(down.px.iter().all(|p| *p == 0xff00_ff00));
    }

    #[test]
    fn transparent_pixels_leave_the_card_showing() {
        let s = Sprite {
            w: 2,
            h: 1,
            px: vec![0x0000_0000, 0xffff_0000],
        };
        let mut buf = vec![0x0012_3456u32; 4];
        let mut c = Canvas::new(&mut buf, 2, 2);
        c.blit_sprite(&s, 0, 0, 0);
        assert_eq!(buf[..2], [0x0012_3456, 0x00ff_0000]);
    }

    #[test]
    fn the_stops_go_round_from_the_original_through_every_colour_both_ways() {
        // The Advance: original, Milky Blue, Pink.
        assert_eq!([0, 1, 2].map(|now| stop_after(2, now, 1)), [1, 2, 0]);
        assert_eq!([0, 1, 2].map(|now| stop_after(2, now, -1)), [2, 0, 1]);
        // The Game Boy Color: original and Dandelion, either key goes to the other.
        assert_eq!([stop_after(1, 0, 1), stop_after(1, 1, 1)], [1, 0]);
        assert_eq!([stop_after(1, 0, -1), stop_after(1, 1, -1)], [1, 0]);
    }

    #[test]
    fn every_colour_is_a_picture_the_size_of_its_console_with_the_rig_of_the_original() {
        for (system, list) in COLOURS {
            let original = decode(ART.iter().find(|(id, _)| id == system).expect(system).1).unwrap();
            assert!(!list.is_empty());
            for c in list.iter() {
                let art = decode(c.art).unwrap_or_else(|| panic!("{system}/{}: the picture", c.id));
                // Valid console picture dimensions (original sprites may be refreshed to a cleaner pixel grid while
                // keeping colour variants at their own registered canvas sizes).
                assert!((100..=340).contains(&art.w) && (100..=340).contains(&art.h), "{system}/{}: {}x{}", c.id, art.w, art.h);
                assert!(art.px.iter().filter(|p| **p >> 24 == 255).count() > (art.w * art.h) as usize / 3, "{system}/{}: a console, not a speck", c.id);
                if let Some(frames) = c.rig_pixel {
                    // A pixel-art rig's colour: the original's drawing, frame for frame, in its own plastic.
                    let (_, (closed, half, open, led)) = crate::insert_rig::PIXEL_FRAMES.iter().find(|f| f.0 == *system).expect("original's pixel frames");
                    assert_eq!(c.rig_base, frames[0], "{system}/{}: the base is the closed frame", c.id);
                    // A powered-on frame goes with the colour too, or the console would light up in the original's plastic.
                    assert_eq!(c.rig_pixel_led.is_some(), led.is_some(), "{system}/{}: its own powered-on frame", c.id);
                    for (own, original) in frames.iter().chain(c.rig_pixel_led.as_ref()).zip([closed, half, open].into_iter().chain(led.as_ref())) {
                        let (own, original) = (decode(own).unwrap(), decode(original).unwrap());
                        assert_eq!((own.w, own.h), (original.w, original.h), "{system}/{}: a frame's canvas", c.id);
                        let same_alpha = own.px.iter().zip(&original.px).all(|(a, b)| (a >> 24 == 255) == (b >> 24 == 255));
                        assert!(same_alpha, "{system}/{}: a frame's outline moved", c.id);
                        assert!(recoloured(&own, &original) > 0.3, "{system}/{}: a frame is still the original's plastic", c.id);
                    }
                    assert_eq!((art.w, art.h), (original.w, original.h), "{system}/{}: the picture is the original's drawing", c.id);
                    assert!(colour_apart(&art, &original) > 40.0, "{system}/{}: the picture looks like the original", c.id);
                    assert!([c.rig_front, c.rig_over, c.rig_top, c.rig_under].iter().all(Option::is_none), "{system}/{}: no photo layers", c.id);
                    assert!(!c.name.is_empty() && c.id.chars().all(|ch| ch.is_ascii_lowercase()), "{}", c.id);
                    continue;
                }
                // The insert scene's base lies on the original's rig: exactly its canvas.
                let base = decode(c.rig_base).unwrap_or_else(|| panic!("{system}/{}: the rig base", c.id));
                let rig_original = decode(rig_layer(system, "base")).unwrap();
                assert_eq!((base.w, base.h), (rig_original.w, rig_original.h), "{system}/{}: the original rig's canvas", c.id);
                // Each other layer of its own plastic is the original's size too, and the colour gives the layers the console
                // has: a colour without its lid would be the original's lid on another colour's base.
                for (layer, own) in [("front", c.rig_front), ("over", c.rig_over), ("top", c.rig_top), ("under", c.rig_under)] {
                    let Some(original_layer) = rig_layer_if(system, layer) else {
                        assert!(own.is_none(), "{system}/{}: the original has no {layer}", c.id);
                        continue;
                    };
                    let original_layer = decode(original_layer).unwrap();
                    let own = decode(own.unwrap_or_else(|| panic!("{system}/{}: needs its own {layer} (the original has one)", c.id))).unwrap_or_else(|| panic!("{system}/{}: {layer}", c.id));
                    assert_eq!((own.w, own.h), (original_layer.w, original_layer.h), "{system}/{}: {layer}'s canvas", c.id);
                    // In its own plastic: a copy of the original's layer would lay the original's colour over this one.
                    assert!(recoloured(&own, &original_layer) > 0.3, "{system}/{}: {layer} is still the original's plastic", c.id);
                }
                // The shelf picture and the insert scene's base are this colour, not the original's.
                assert!(recoloured(&base, &rig_original) > 0.3, "{system}/{}: the rig base is still the original's plastic", c.id);
                assert!(colour_apart(&art, &original) > 40.0, "{system}/{}: the picture looks like the original", c.id);
                assert!(!c.name.is_empty() && c.id.chars().all(|ch| ch.is_ascii_lowercase()), "{}", c.id);
            }
            let mut ids: Vec<_> = list.iter().map(|c| c.id).collect();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), list.len(), "{system}: ids are unique");
        }
    }

    /// The share of the pixels solid in both layers (same canvas) whose colour moved clearly away from the original's.
    fn recoloured(own: &Sprite, original: &Sprite) -> f64 {
        let apart = |a: u32, b: u32| (0..3).map(|k| ((a >> (8 * k) & 0xff) as i32 - (b >> (8 * k) & 0xff) as i32).abs()).sum::<i32>() > 60;
        let both: Vec<_> = own.px.iter().zip(&original.px).filter(|(a, b)| **a >> 24 == 255 && **b >> 24 == 255).collect();
        both.iter().filter(|(a, b)| apart(**a, **b)).count() as f64 / both.len().max(1) as f64
    }

    /// How far apart two pictures' mean colours of their solid pixels are (sum over R, G and B).
    fn colour_apart(a: &Sprite, b: &Sprite) -> f64 {
        let mean = |s: &Sprite| {
            let solid: Vec<_> = s.px.iter().filter(|p| **p >> 24 == 255).collect();
            let n = solid.len().max(1) as f64;
            [16, 8, 0].map(|k| solid.iter().map(|p| (**p >> k & 0xff) as f64).sum::<f64>() / n)
        };
        let (a, b) = (mean(a), mean(b));
        (0..3).map(|i| (a[i] - b[i]).abs()).sum()
    }

    fn rig_layer(system: &str, layer: &str) -> &'static [u8] {
        rig_layer_if(system, layer).unwrap_or_else(|| panic!("{system}: add its rig {layer} here"))
    }

    /// A layer of the original's rig for a console with colours; None where the console has no such layer.
    fn rig_layer_if(system: &str, layer: &str) -> Option<&'static [u8]> {
        Some(match (system, layer) {
            ("gba", "base") => include_bytes!("../assets/media/rig/gba/base.png").as_slice(),
            ("gbc", "base") => include_bytes!("../assets/media/rig/gbc/base.png"),
            ("n64", "base") => include_bytes!("../assets/media/rig/n64/base.png"),
            ("n64", "over") => include_bytes!("../assets/media/rig/n64/over.png"),
            ("gamecube", "base") => include_bytes!("../assets/media/rig/gamecube/base.png"),
            ("gamecube", "top") => include_bytes!("../assets/media/rig/gamecube/top.png"),
            ("gamecube", "under") => include_bytes!("../assets/media/rig/gamecube/under.png"),
            ("gba-sp", "base") => include_bytes!("../assets/media/rig/gba-sp/base.png"),
            ("gba-sp", "over") => include_bytes!("../assets/media/rig/gba-sp/over.png"),
            ("gba-sp", "top") => include_bytes!("../assets/media/rig/gba-sp/top.png"),
            ("gba-sp", "under") => include_bytes!("../assets/media/rig/gba-sp/under.png"),
            ("dreamcast", "base") => include_bytes!("../assets/media/rig/dreamcast/base.png"),
            ("dreamcast", "over") => include_bytes!("../assets/media/rig/dreamcast/over.png"),
            ("dreamcast", "top") => include_bytes!("../assets/media/rig/dreamcast/top.png"),
            ("dreamcast", "under") => include_bytes!("../assets/media/rig/dreamcast/under.png"),
            ("nds", "base") => include_bytes!("../assets/media/rig/nds/base.png"),
            ("3ds", "base") => include_bytes!("../assets/media/rig/3ds/base.png"),
            ("psp", "front") => include_bytes!("../assets/media/rig/psp/front.png"),
            ("psp", "base") => include_bytes!("../assets/media/rig/psp/base.png"),
            ("psp", "top") => include_bytes!("../assets/media/rig/psp/top.png"),
            ("psp", "under") => include_bytes!("../assets/media/rig/psp/under.png"),
            ("ps2", "base") => include_bytes!("../assets/media/rig/ps2/base.png"),
            ("ps2", "over") => include_bytes!("../assets/media/rig/ps2/over.png"),
            ("ps2", "top") => include_bytes!("../assets/media/rig/ps2/tray.png"),
            ("ps3", "base") => include_bytes!("../assets/media/rig/ps3/base.png"),
            ("ps3", "over") => include_bytes!("../assets/media/rig/ps3/over.png"),
            ("wiiu", "base") => include_bytes!("../assets/media/rig/wiiu/base.png"),
            ("wiiu", "over") => include_bytes!("../assets/media/rig/wiiu/over.png"),
            ("gba" | "gba-sp" | "gbc" | "n64" | "gamecube" | "dreamcast" | "nds" | "3ds" | "psp" | "ps2" | "ps3" | "wiiu", _) => return None,
            (other, _) => panic!("{other}: add its rig layers here"),
        })
    }

    #[test]
    fn only_the_consoles_with_a_colour_list_offer_one_and_a_saved_unknown_colour_is_the_original() {
        let ids = |system: &str| colours_of(system).iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids("gba"), ["milky", "pink", "arctic"]);
        assert_eq!(ids("gbah"), ids("gba"), "an alias is the same console");
        assert_eq!(ids("gba-sp"), ["flame", "cobalt"], "the Advance SP's picture has its own list");
        assert_eq!(ids("gbc"), ["dandelion", "teal"]);
        assert_eq!(ids("n64"), ["iceblue", "jungle", "fireorange", "watermelon", "grape"]);
        assert_eq!(ids("gamecube"), ["jetblack", "spice", "platinum", "pearl"]);
        assert_eq!(ids("dreamcast"), ["black"]);
        assert_eq!(ids("nds"), ["red", "black"]);
        assert_eq!(ids("3ds"), ["aqua", "black"]);
        assert_eq!(ids("psp"), ["white"]);
        assert_eq!(ids("ps2"), ["silver"]);
        assert_eq!(ids("ps3"), ["white"]);
        assert_eq!(ids("wiiu"), ["white"]);
        for none in ["snes", "nes", "arcade", "unknown-system"] {
            assert!(colours_of(none).is_empty(), "{none}");
            assert!(!step_colour(none, 1), "{none}: nothing to step");
        }
        let saved = std::collections::BTreeMap::from([("gba".to_string(), "neon".to_string()), ("zzz".to_string(), "pink".to_string())]);
        set_colours_chosen(&saved);
        assert!(colours_chosen().is_empty(), "only a colour that exists is kept");
        assert!(colour("gba").is_none() && colour_name("gba") == "Original");
        set_colours_chosen(&Default::default());
    }

    #[test]
    fn coloured_handheld_and_tray_rigs_keep_their_display_masks_and_swap_every_layer() {
        for (system, colour_id) in [("3ds", "aqua"), ("3ds", "black"), ("nds", "black"), ("psp", "white"), ("ps2", "silver")] {
            let c = colours_of(system).iter().find(|c| c.id == colour_id).unwrap_or_else(|| panic!("{system}/{colour_id}"));
            let orig = crate::insert_rig::files_of(system, None).unwrap();
            let col = crate::insert_rig::files_of(system, Some(c.rig())).unwrap();
            assert_ne!(col.base.as_ref(), orig.base.as_ref(), "{system}/{colour_id}: base swapped");
            if let Some(d) = orig.rig.display {
                let s0 = decode(&orig.base).unwrap();
                let s1 = decode(&col.base).unwrap();
                let m0 = crate::insert_rig::display_mask(&s0.px, s0.w as usize, s0.h as usize, d.seeds_of(), d.fuzz);
                let m1 = crate::insert_rig::display_mask(&s1.px, s1.w as usize, s1.h as usize, d.seeds_of(), d.fuzz);
                assert_eq!(m0, m1, "{system}/{colour_id}: display mask stays identical to original");
            }
            if let Some(d) = orig.rig.front_display {
                let f0 = decode(orig.front.as_deref().unwrap()).unwrap();
                let f1 = decode(col.front.as_deref().unwrap()).unwrap();
                assert_ne!(col.front.as_deref(), orig.front.as_deref(), "{system}/{colour_id}: front swapped");
                let m0 = crate::insert_rig::display_mask(&f0.px, f0.w as usize, f0.h as usize, d.seeds_of(), d.fuzz);
                let m1 = crate::insert_rig::display_mask(&f1.px, f1.w as usize, f1.h as usize, d.seeds_of(), d.fuzz);
                assert_eq!(m0, m1, "{system}/{colour_id}: front display mask stays identical to original");
            }
            if let Some(under) = col.under.as_deref().and_then(decode) {
                let solid = under.px.iter().filter(|p| **p >> 24 == 255).count();
                let white = under.px.iter().filter(|p| **p >> 24 == 255 && (0..3).all(|k| (**p >> (8 * k) & 0xff) > 225)).count();
                assert!(white * 100 <= solid, "{system}/{colour_id}: {white} white pixels on lid underside");
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn check_pixel_source(id: &str, data: &[u8]) {
    // Sprite decoding thresholds alpha. Check the original samples before that can conceal a halo.
    let mut reader = crate::image::png_reader(data).unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba, "{id}");
    let w = info.width as usize;
    let px = &buf[..info.buffer_size()];
    for (i, p) in px.chunks_exact(4).enumerate() {
        assert!(matches!(p[3], 0 | 255), "{id}: partial alpha at {i}");
        if p[3] == 0 { continue; }
        let clear = |j: usize| px[j * 4 + 3] == 0;
        if i < w || i + w >= px.len() / 4 || i % w == 0 || i % w == w - 1
            || clear(i - 1) || clear(i + 1) || clear(i - w) || clear(i + w) {
            assert!(p[0] < 230 || p[2] < 230 || (41..230).contains(&p[1]), "{id}: white or magenta fringe at {i}");
        }
    }
}

#[test]
fn pixel_sources_have_clean_edges_before_decoding() {
    for &(id, data) in ART.iter().chain(SCENE_ART) {
        check_pixel_source(id, data);
    }
    for prefix in ["cat_vinyl", "cocoa_candle"] {
        let mut foot = None;
        for i in 0..4 {
            let path = format!("{}/assets/media/props/{prefix}_{i}.png", env!("CARGO_MANIFEST_DIR"));
            let data = std::fs::read(path).unwrap();
            check_pixel_source(prefix, &data);
            let pic = decode(&data).unwrap();
            let bottom = &pic.px[pic.px.len() - pic.w as usize * 4..];
            assert_eq!(foot.get_or_insert_with(|| bottom.to_vec()), bottom, "{prefix}: base moved");
        }
    }
}
