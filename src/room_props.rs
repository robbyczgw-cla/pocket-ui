//! What the Shelf and the Cabinet stand on their boards after the cases: the plant at its stage, the framed "100 %" with
//! its words, and which decorations a shelf shows (`room_deco` says what was earned). Shared by the Linux app
//! (`app_room_extras`) and the Android app; pure apart from the picture cache the caller keeps.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::cabinet_art::Pic;
use crate::gfx::Canvas;
use crate::media::{self, Prop};
use crate::room_deco::Earned;
use crate::system_art::{self, Sprite};
use crate::text::{Face, Text};

/// Four-frame animated pixel-art candle & cocoa mug (`assets/media/props/cocoa_candle_0..3.png`, 60x52).
pub fn cocoa_candle_frame(frame_idx: usize) -> &'static Sprite {
    static FRAMES: OnceLock<[Sprite; 4]> = OnceLock::new();
    let frames = FRAMES.get_or_init(|| {
        let decode = |bytes: &[u8]| system_art::decode(bytes).unwrap_or(Sprite { w: 1, h: 1, px: vec![0] });
        [
            decode(include_bytes!("../assets/media/props/cocoa_candle_0.png")),
            decode(include_bytes!("../assets/media/props/cocoa_candle_1.png")),
            decode(include_bytes!("../assets/media/props/cocoa_candle_2.png")),
            decode(include_bytes!("../assets/media/props/cocoa_candle_3.png")),
        ]
    });
    &frames[frame_idx % frames.len()]
}

/// One choice across the shelf, year in review, charging clock and console desk. `Off` keeps every other decoration
/// and leaves the pet's spot empty; it comes last so the animals keep their places in `PET_ART`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pet {
    #[default]
    Cat,
    JackRussell,
    Maltese,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Breath {
    Rest,
    Rise,
    Full,
}

impl Breath {
    pub fn at(elapsed_ms: u64) -> Self {
        [Self::Rest, Self::Rise, Self::Full, Self::Rise][animated_prop_index(elapsed_ms, 700, 4)]
    }
}

impl Pet {
    /// The animals, each with its own art.
    pub const ALL: [Self; 3] = [Self::Cat, Self::JackRussell, Self::Maltese];
    /// The Settings row's values in order (Left and Right step through them, round at the ends).
    pub const CHOICES: [Self; 4] = [Self::Off, Self::Cat, Self::JackRussell, Self::Maltese];

    pub fn is_cat(&self) -> bool {
        *self == Self::Cat
    }

    pub fn step(self, left: bool) -> Self {
        let n = Self::CHOICES.len();
        let at = Self::CHOICES.iter().position(|p| *p == self).unwrap_or(0);
        Self::CHOICES[(at + if left { n - 1 } else { 1 }) % n]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cat => "Cat",
            Self::JackRussell => "Jack Russell",
            Self::Maltese => "Maltese",
            Self::Off => "Off",
        }
    }

    /// The animal chosen, or None for `Off`.
    pub fn animal(self) -> Option<Self> {
        (self != Self::Off).then_some(self)
    }

    /// The pet as the rooms show it: none while Decorations is off or the choice is `Off`.
    pub fn visible(self) -> Option<Self> {
        self.animal().filter(|_| crate::cozy_extras::on(crate::cozy_extras::Extra::Decorations))
    }

    /// A sleeping frame's art; `Off` has none of its own and borrows the cat's (callers go through `visible`).
    pub(crate) fn sleeping(self, frame: Breath) -> &'static [u8] {
        PET_ART[self.art()][frame as usize]
    }

    /// The row of `PET_ART`.
    fn art(self) -> usize {
        match self {
            Self::Off => 0,
            animal => animal as usize,
        }
    }

    pub fn resting(self) -> &'static Sprite {
        self.sprite(0)
    }

    pub fn awake(self) -> &'static Sprite {
        self.sprite(AWAKE_FRAME)
    }

    /// Non-blocking lookup of the Settings preview sprite (`awake`). Returns `None` for `Off` or while
    /// the portrait has not been decoded yet; never decodes or waits on `OnceLock`.
    pub fn awake_cached(self) -> Option<&'static Sprite> {
        AWAKE_CACHE.try_get(self)
    }

    /// True when the Settings preview sprite (`awake`) is already decoded in memory (always true for `Off`).
    pub fn awake_ready(self) -> bool {
        AWAKE_CACHE.is_ready(self)
    }

    /// True when every pet's Settings preview sprite (`awake`) is already decoded in memory.
    pub fn awake_all_ready() -> bool {
        AWAKE_CACHE.all_ready()
    }

    /// Decodes only this pet's `awake` portrait into the cache (`Off` is a no-op and decodes nothing).
    pub fn prewarm_awake_one(self) {
        AWAKE_CACHE.prewarm_one(self, decode_awake);
    }

    /// Startup hook after the first frame: only prewarms the active companion off the UI thread, and
    /// schedules nothing when the companion is `Off` so unused portraits stay out of RAM.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn prewarm_for_startup(self) -> bool {
        let Some(pet) = self.animal() else {
            return false;
        };
        crate::startup::after_first_frame("pet-awake", move || pet.prewarm_awake_one());
        true
    }

    /// Starts a single non-blocking background decode of any remaining `awake` portraits and calls
    /// `on_ready` when finished so the UI can redraw. Returns `true` if a new background decode was spawned.
    pub fn request_awake_prewarm(on_ready: impl FnOnce() + Send + 'static) -> bool {
        if !AWAKE_CACHE.try_claim_prewarm() {
            return false;
        }
        let spawned = std::thread::Builder::new().name("pet-awake".into()).spawn(move || {
            let _guard = PrewarmGuard(&AWAKE_CACHE.in_flight);
            AWAKE_CACHE.prewarm_all(decode_awake);
            drop(_guard);
            on_ready();
        });
        if spawned.is_err() {
            AWAKE_CACHE.in_flight.store(false, Ordering::Release);
            return false;
        }
        true
    }

    /// Decodes every pet's tiny `awake` portrait off the UI thread so scrolling onto Companion in Settings
    /// or stepping between pets never stalls on first-frame PNG decoding.
    pub fn prewarm_awake() {
        AWAKE_CACHE.prewarm_all(decode_awake);
    }

    pub fn vinyl(self, frame: usize) -> &'static Sprite {
        self.sprite(4 + frame % 4)
    }

    /// A frame of the pet; `Off` is a clear pixel, so a place that paints the choice as it is shows nothing there.
    fn sprite(self, frame: usize) -> &'static Sprite {
        static NONE: OnceLock<Sprite> = OnceLock::new();
        if self == Self::Off {
            return NONE.get_or_init(|| Sprite { w: 1, h: 1, px: vec![0] });
        }
        if frame == AWAKE_FRAME {
            return AWAKE_CACHE.get_or_decode(self, decode_awake);
        }
        PET_CACHE[self as usize][frame].get_or_init(|| system_art::decode(PET_ART[self as usize][frame]).expect("embedded pet"))
    }
}

fn decode_awake(pet: Pet) -> Sprite {
    system_art::decode(PET_ART[pet as usize][AWAKE_FRAME]).expect("embedded pet")
}

struct PrewarmGuard<'a>(&'a AtomicBool);

impl Drop for PrewarmGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct AwakeCache {
    slots: [OnceLock<Sprite>; Pet::ALL.len()],
    in_flight: AtomicBool,
}

impl AwakeCache {
    const fn new() -> Self {
        Self {
            slots: [const { OnceLock::new() }; Pet::ALL.len()],
            in_flight: AtomicBool::new(false),
        }
    }

    fn try_get(&self, pet: Pet) -> Option<&Sprite> {
        if pet == Pet::Off {
            return None;
        }
        self.slots[pet as usize].get()
    }

    fn is_ready(&self, pet: Pet) -> bool {
        pet == Pet::Off || self.slots[pet as usize].get().is_some()
    }

    fn all_ready(&self) -> bool {
        Pet::ALL.iter().all(|pet| self.is_ready(*pet))
    }

    fn get_or_decode(&self, pet: Pet, decode: impl FnOnce(Pet) -> Sprite) -> &Sprite {
        self.slots[pet as usize].get_or_init(|| decode(pet))
    }

    fn prewarm_one(&self, pet: Pet, decode: impl FnOnce(Pet) -> Sprite) {
        if pet != Pet::Off {
            let _ = self.get_or_decode(pet, decode);
        }
    }

    fn prewarm_all(&self, mut decode: impl FnMut(Pet) -> Sprite) {
        for pet in Pet::ALL {
            self.prewarm_one(pet, &mut decode);
        }
    }

    fn try_claim_prewarm(&self) -> bool {
        !self.all_ready() && self.in_flight.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
}

const AWAKE_FRAME: usize = 3;
static AWAKE_CACHE: AwakeCache = AwakeCache::new();
static PET_CACHE: [[OnceLock<Sprite>; 8]; Pet::ALL.len()] = [const { [const { OnceLock::new() }; 8] }; Pet::ALL.len()];

// Three breaths, one portrait and four frames by the record player.
const PET_ART: [[&[u8]; 8]; Pet::ALL.len()] = [
    [
        include_bytes!("../assets/media/props/cat_sleep_tabby_0.png"),
        include_bytes!("../assets/media/props/cat_sleep_tabby_1.png"),
        include_bytes!("../assets/media/props/cat_sleep_tabby_2.png"),
        include_bytes!("../assets/media/props/cat_awake_tabby.png"),
        include_bytes!("../assets/media/props/cat_vinyl_0.png"),
        include_bytes!("../assets/media/props/cat_vinyl_1.png"),
        include_bytes!("../assets/media/props/cat_vinyl_2.png"),
        include_bytes!("../assets/media/props/cat_vinyl_3.png"),
    ],
    [
        include_bytes!("../assets/media/props/jack_russell_sleep_0.png"),
        include_bytes!("../assets/media/props/jack_russell_sleep_1.png"),
        include_bytes!("../assets/media/props/jack_russell_sleep_2.png"),
        include_bytes!("../assets/media/props/jack_russell_awake.png"),
        include_bytes!("../assets/media/props/jack_russell_vinyl_0.png"),
        include_bytes!("../assets/media/props/jack_russell_vinyl_1.png"),
        include_bytes!("../assets/media/props/jack_russell_vinyl_2.png"),
        include_bytes!("../assets/media/props/jack_russell_vinyl_3.png"),
    ],
    [
        include_bytes!("../assets/media/props/maltese_sleep_0.png"),
        include_bytes!("../assets/media/props/maltese_sleep_1.png"),
        include_bytes!("../assets/media/props/maltese_sleep_2.png"),
        include_bytes!("../assets/media/props/maltese_awake.png"),
        include_bytes!("../assets/media/props/maltese_vinyl_0.png"),
        include_bytes!("../assets/media/props/maltese_vinyl_1.png"),
        include_bytes!("../assets/media/props/maltese_vinyl_2.png"),
        include_bytes!("../assets/media/props/maltese_vinyl_3.png"),
    ],
];

/// The lower desk and Cabinet advance on existing repaints without scheduling idle frames.
pub fn elapsed_ms() -> u64 {
    static ORIGIN: OnceLock<std::time::Instant> = OnceLock::new();
    let now = crate::frame_clock::now();
    now.saturating_duration_since(*ORIGIN.get_or_init(|| now)).as_millis() as u64
}

/// Selects the active frame for an animated cozy prop while honouring the Motion setting (`motion != Off`).
/// When Motion is Off, always returns `0` so cozy props rest completely still.
pub fn animated_prop_index(elapsed_ms: u64, step_ms: u64, frames: usize) -> usize {
    if crate::motion::level() == crate::motion::Motion::Off || frames <= 1 {
        return 0;
    }
    ((elapsed_ms / step_ms.max(1)) as usize) % frames
}

/// The picture cache of [`prop_pic`]: per (prop, scale x 100).
pub type PropPics = HashMap<(Prop, i32), Rc<Pic>>;

/// The picture of `prop` at scale `f` (screen pixels a template pixel) with what was earned: the plant at its stage;
/// the framed "100 %" with its words. Made once per prop and scale.
pub fn prop_pic(pics: &mut PropPics, text: &mut Text, prop: Prop, earned: &Earned, f: f32) -> Rc<Pic> {
    let prop = prop.grown(earned.plant);
    let key = (prop, (f * 100.0) as i32);
    if let Some(p) = pics.get(&key) {
        return p.clone();
    }
    let mut pic = if (f - media::SHELF_SCALE).abs() < 0.01 { prop.pic().clone() } else { media::rescaled(prop.pic(), f / media::SHELF_SCALE) };
    if prop == Prop::Hundred {
        hundred_words(text, &mut pic);
    }
    let pic = Rc::new(pic);
    if pics.len() > 40 {
        pics.clear();
    }
    pics.insert(key, pic.clone());
    pic
}

/// "100 %" painted on the framed paper's empty middle.
pub fn hundred_words(text: &mut Text, pic: &mut Pic) {
    let (px, py, pw, ph, png_w) = media::FRAME_PAPER;
    let k = pic.w as f32 / png_w as f32;
    let (x0, y0, w, h) = ((px as f32 * k) as i32, (py as f32 * k) as i32, (pw as f32 * k) as i32, (ph as f32 * k) as i32);
    if w > 4 && h > 4 && x0 + w <= pic.w && y0 + h <= pic.h {
        let paper = pic.px[((y0 + h / 2) * pic.w + x0 + w / 2) as usize] & 0xff_ffff;
        let mut buf = vec![paper; (w * h) as usize];
        let fit = {
            let mut c = Canvas::new(&mut buf, w as u32, h as u32);
            let _fixed = crate::type_scale::fixed();
            let fit = hundred_fit(text, w, h);
            if let Some((words, size)) = fit {
                let tw = text.width(Face::Title, size, words);
                text.draw(&mut c, Face::Title, size, (w - tw) / 2, h / 2 + size as i32 * 7 / 20, 0x5a3a1e, words);
            }
            fit
        };
        if fit.is_none() {
            hundred_digits(&mut buf, w, h, 0x5a3a1e);
        }
        for y in 0..h {
            for x in 0..w {
                pic.px[((y0 + y) * pic.w + x0 + x) as usize] = 0xff00_0000 | buf[(y * w + x) as usize];
            }
        }
    }
}

/// The words and size for a paper `w` x `h` pixels wide: "100 %" as large as fits, else "100%"; None when neither fits
/// (the Retro letters are wide and stop shrinking at their pixel size: on screens under 900 lines the paper is about 32
/// pixels, and "100 %" drawn there anyway lost both ends and read "00"): then [`hundred_digits`] paint it.
pub fn hundred_fit(text: &mut Text, w: i32, h: i32) -> Option<(&'static str, u32)> {
    let start = ((h as f32 * 0.8) as u32).max(5);
    for (words, min) in [("100 %", 7), ("100%", 6)] {
        let mut size = start;
        while size > min && text.width(Face::Title, size, words) > w - 2 {
            size -= 1;
        }
        if text.width(Face::Title, size, words) <= w - 2 {
            return Some((words, size));
        }
    }
    None
}

/// "100" in pixel digits (3 x 5, a pixel apart) as large as fits `w` x `h` with a pixel to spare: their width.
pub fn hundred_digits(buf: &mut [u32], w: i32, h: i32, ink: u32) -> i32 {
    const D: [&str; 2] = ["010110010010111", "111101101101111"];
    let k = ((w - 2) / 11).min(h * 6 / 10 / 5).max(1);
    let (dw, dh) = (11 * k, 5 * k);
    let (x0, y0) = ((w - dw) / 2, (h - dh) / 2);
    for (i, d) in [D[0], D[1], D[1]].iter().enumerate() {
        for (j, bit) in d.bytes().enumerate() {
            if bit == b'1' {
                let (cx, cy) = (x0 + (i as i32 * 4 + j as i32 % 3) * k, y0 + (j as i32 / 3) * k);
                for y in cy..cy + k {
                    for x in cx..cx + k {
                        if (0..w).contains(&x) && (0..h).contains(&y) {
                            buf[(y * w + x) as usize] = ink;
                        }
                    }
                }
            }
        }
    }
    dw
}

/// The decorations a shelf of `system` (None: not a system's shelf) shows after its bookend, most important first:
/// its figurine, then where `awards` (the Shelf look's single row; the Cabinet's first shelf with room for them) the
/// trophy and the framed "100 %", or with Trophies on (`earned.cups` not empty) the cups of the system's games instead,
/// best first (the Cabinet's other shelves then show neither: its cups stand on the Trophies shelf). Whatever doesn't fit
/// whole is left out by the caller (`room_deco::place`), so nothing ever stands over a case.
pub fn deco_for(earned: &Earned, system: Option<&str>, awards: bool) -> Vec<Prop> {
    let mut out = Vec::new();
    if let Some(f) = system.and_then(|s| earned.figure(s)) {
        out.push(Prop::Figure(f));
    }
    if !awards {
        return out;
    }
    if !earned.cups.is_empty() {
        if let Some(s) = system {
            out.extend(earned.cups_of(s).map(|c| Prop::Cup(c.tier)));
        }
        return out;
    }
    if earned.trophy {
        out.push(Prop::Trophy);
    }
    if earned.hundred {
        out.push(Prop::Hundred);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_deco::Figure;

    /// The framed "100 %" read "00" at 640x480 and 1024x768 (shelf scale 1.7, Retro letters): the words never run past
    /// the paper, in every style, at both shelf scales, and still say 100.
    #[test]
    fn the_framed_hundred_fits_its_paper_in_every_style_and_scale() {
        let mut text = Text::new();
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for f in [media::SHORT_SHELF_SCALE, media::SHELF_SCALE] {
                let pic = media::rescaled(Prop::Hundred.pic(), f / media::SHELF_SCALE);
                let (_, _, pw, ph, png_w) = media::FRAME_PAPER;
                let k = pic.w as f32 / png_w as f32;
                let (w, h) = ((pw as f32 * k) as i32, (ph as f32 * k) as i32);
                match hundred_fit(&mut text, w, h) {
                    Some((words, size)) => {
                        assert!(words.starts_with("100"), "{style:?} {f}");
                        assert!(text.width(Face::Title, size, words) <= w - 2, "{style:?} {letters:?} at {f}: {words:?} {size}px wider than the paper ({w})");
                    }
                    None => {
                        let mut buf = vec![0u32; (w * h) as usize];
                        let dw = hundred_digits(&mut buf, w, h, 1);
                        assert!(dw <= w - 2 && dw >= 11, "{style:?} {letters:?} at {f}: the digits fit ({dw} of {w})");
                        // The left "1" and the last "0" are both there: not cut to "00".
                        let col = |x: i32| (0..h).any(|y| buf[(y * w + x) as usize] == 1);
                        assert!(col((w - dw) / 2 + dw * 1 / 11) && col((w - dw) / 2 + dw - 1), "{style:?} at {f}: all of 100");
                    }
                }
            }
        }
    }

    #[test]
    fn cups_take_the_awards_place_on_their_systems_shelf() {
        use crate::trophies::{Cup, Tier};
        let cup = |system: &str, rom: &str, tier| Cup { system: system.into(), rom: rom.into(), name: rom.into(), tier, updated: 1 };
        let e = Earned {
            plant: 1,
            trophy: true,
            hundred: true,
            figures: vec!["snes".into()],
            cups: vec![cup("snes", "a", Tier::Gold), cup("snes", "b", Tier::Bronze), cup("gba", "c", Tier::Silver)],
        };
        assert_eq!(
            deco_for(&e, Some("snes"), true),
            vec![Prop::Figure(Figure::of("snes")), Prop::Cup(Tier::Gold), Prop::Cup(Tier::Bronze)]
        );
        assert_eq!(deco_for(&e, Some("gba"), true), vec![Prop::Cup(Tier::Silver)]);
        assert_eq!(deco_for(&e, None, true), vec![], "no room trophy beside the cups");
        assert_eq!(deco_for(&e, Some("gba"), false), vec![]);
    }

    #[test]
    fn awards_go_only_where_asked_and_the_figurine_first() {
        let e = Earned { plant: 1, trophy: true, hundred: true, figures: vec!["snes".into()], cups: Vec::new() };
        assert_eq!(deco_for(&e, Some("snes"), true), vec![Prop::Figure(Figure::of("snes")), Prop::Trophy, Prop::Hundred]);
        assert_eq!(deco_for(&e, Some("gba"), false), vec![]);
        assert_eq!(deco_for(&e, None, true), vec![Prop::Trophy, Prop::Hundred]);
        assert_eq!(deco_for(&Earned { plant: 2, ..Default::default() }, Some("snes"), true), vec![]);
    }

    #[test]
    fn animated_cozy_props_decode_cleanly_and_honor_motion_off() {
        for (name, getter) in [
            ("cocoa_candle", cocoa_candle_frame as fn(usize) -> &'static Sprite),
            ("cat_vinyl", |i| Pet::Cat.vinyl(i)),
        ] {
            let f0 = getter(0);
            assert!(f0.w >= 40 && f0.h >= 40, "{name}: {}x{}", f0.w, f0.h);
            let mut any_diff = false;
            for i in 0..4 {
                let f = getter(i);
                assert_eq!((f.w, f.h), (f0.w, f0.h), "{name} frame {i}: identical dimensions");
                assert!(f.px.iter().all(|p| *p >> 24 == 0 || *p >> 24 == 255), "{name} frame {i}: binary alpha only");
                if i > 0 && f.px != f0.px {
                    any_diff = true;
                }
            }
            assert!(any_diff, "{name}: frames must animate");
        }
        let was = crate::motion::level();
        crate::motion::set_level(crate::settings::Motion::Off);
        assert_eq!(animated_prop_index(1260, 420, 4), 0, "Motion::Off freezes cozy props on frame 0");
        crate::motion::set_level(crate::settings::Motion::Full);
        assert_eq!(animated_prop_index(1260, 420, 4), 3, "Motion::Full advances animated cozy props");
        crate::motion::set_level(was);
    }

    /// Settings › Look › Cozy extras › Companion steps Off, Cat, Jack Russell, Maltese and round; Off has no pet anywhere,
    /// and a place that paints the choice as it is gets a clear sprite (nothing drawn), never another animal.
    #[test]
    fn companion_off_is_a_choice_of_its_own_with_nothing_to_paint() {
        let mut seen = vec![Pet::Off];
        for _ in 0..4 {
            seen.push(seen.last().unwrap().step(false));
        }
        assert_eq!(seen, [Pet::Off, Pet::Cat, Pet::JackRussell, Pet::Maltese, Pet::Off]);
        assert_eq!(Pet::Off.step(true), Pet::Maltese);
        assert_eq!(Pet::Off.label(), "Off");
        assert_eq!((Pet::Off.animal(), Pet::Off.visible()), (None, None));
        for frame in [Pet::Off.resting(), Pet::Off.awake(), Pet::Off.vinyl(2)] {
            assert!(frame.px.iter().all(|p| p >> 24 == 0), "Off paints nothing");
        }
        for pet in Pet::ALL {
            assert_eq!(pet.animal(), Some(pet));
            assert!(pet.resting().px.iter().any(|p| p >> 24 == 255), "{pet:?} has its art");
        }
    }

    #[test]
    fn companion_sprites_match_the_tabby_grid_and_keep_their_feet_still() {
        for pet in [Pet::JackRussell, Pet::Maltese] {
            for (i, data) in PET_ART[pet as usize].iter().enumerate() {
                system_art::check_pixel_source(pet.label(), data);
                let sprite = pet.sprite(i);
                let cat = Pet::Cat.sprite(i);
                assert_eq!((sprite.w, sprite.h), (cat.w, cat.h), "{pet:?} {i}");
                let palette: std::collections::HashSet<_> = sprite.px.iter().copied().collect();
                assert!((10..=32).contains(&palette.len()), "{pet:?} {i}");
                for colour in [0, 0xff341c21, 0xfffffbed, 0xffe5c7a6] {
                    assert!(palette.contains(&colour), "{pet:?} {i}: missing {colour:x}");
                }
                let dog = if i >= 4 { (29, 20) } else { (0, 0) };
                let at = |x: usize, y: usize| sprite.px[(y + dog.1) * sprite.w as usize + x + dog.0];
                let spots = (7..17).flat_map(|y| (26..36).map(move |x| at(x, y))).filter(|c| matches!(*c, 0xff453842 | 0xff30232b | 0xff67565a)).count();
                assert_eq!(spots >= 3, pet == Pet::JackRussell, "{pet:?} {i}: spotted coat");
                if i != 3 {
                    let base = pet.sprite(if i < 3 { 0 } else { 4 });
                    let feet = sprite.px.len() - 4 * sprite.w as usize;
                    assert_eq!(sprite.px[feet..], base.px[feet..], "{pet:?} {i}");
                    if i != 0 && i != 4 {
                        assert_ne!(base.px, sprite.px, "{pet:?} {i} must move");
                    }
                }
            }
        }
    }

    #[test]
    fn pet_awake_prewarm_populates_every_animal_and_keeps_off_empty() {
        assert!(Pet::Off.awake_ready(), "Off never needs PNG decoding");
        assert!(Pet::Off.awake_cached().is_none(), "Off never returns a sprite to paint");
        Pet::prewarm_awake();
        assert!(Pet::awake_all_ready(), "all pet portraits decoded by prewarm_awake");
        for pet in Pet::ALL {
            assert!(pet.awake_ready(), "{pet:?} awake sprite ready");
            let sp = pet.awake_cached().expect("cached after prewarm");
            assert!(sp.w > 1 && sp.h > 1 && sp.px.iter().any(|p| p >> 24 == 255), "{pet:?} awake portrait has pixels");
        }
        assert_eq!(Pet::Off.animal(), None);
        assert!(Pet::Off.awake().px.iter().all(|p| p >> 24 == 0));
    }

    /// Guard test: a cold `AwakeCache` never blocks or decodes synchronously on the render thread even while a
    /// background decode is mid-flight, deduplicates prewarm requests, keeps `Off` completely uncached, and
    /// delivers cached sprites after the background decode completes.
    #[test]
    fn awake_cache_never_blocks_render_when_cold_and_keeps_off_uncached() {
        use std::sync::{Arc, Barrier};
        use std::time::{Duration, Instant};

        let cache = Arc::new(AwakeCache::new());
        // Prewarming Off must leave all three animal slots cold.
        cache.prewarm_one(Pet::Off, decode_awake);
        for pet in Pet::ALL {
            assert!(cache.try_get(pet).is_none(), "{pet:?} must stay cold after Off");
        }

        // Single-pet prewarm (startup with an active pet) populates only that pet.
        cache.prewarm_one(Pet::Cat, decode_awake);
        assert!(cache.try_get(Pet::Cat).is_some(), "active pet decoded");
        assert!(cache.try_get(Pet::JackRussell).is_none(), "other pet stays cold");
        assert!(cache.try_get(Pet::Maltese).is_none(), "other pet stays cold");

        // Now start a background prewarm that pauses mid-decode behind a barrier.
        assert!(cache.try_claim_prewarm(), "first claim succeeds");
        assert!(!cache.try_claim_prewarm(), "duplicate claim while in flight is suppressed");

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let notified = Arc::new(AtomicBool::new(false));

        let c_bg = Arc::clone(&cache);
        let e_bg = Arc::clone(&entered);
        let r_bg = Arc::clone(&release);
        let n_bg = Arc::clone(&notified);
        let bg = std::thread::spawn(move || {
            let _guard = PrewarmGuard(&c_bg.in_flight);
            c_bg.prewarm_all(|pet| {
                if pet == Pet::JackRussell {
                    e_bg.wait();
                    r_bg.wait();
                }
                decode_awake(pet)
            });
            drop(_guard);
            n_bg.store(true, Ordering::Release);
        });

        // Wait until the worker is actively inside OnceLock::get_or_init for JackRussell.
        entered.wait();

        // Render-thread lookup MUST return None immediately without waiting on the in-flight decode.
        let t0 = Instant::now();
        assert!(cache.try_get(Pet::JackRussell).is_none(), "cold in-flight slot returns None without blocking");
        assert!(cache.try_get(Pet::Maltese).is_none(), "unstarted slot returns None without blocking");
        assert!(t0.elapsed() < Duration::from_millis(50), "non-blocking render lookup stalled for {:?}", t0.elapsed());

        // Release the worker and verify all portraits become ready and redraw notification fires.
        release.wait();
        bg.join().unwrap();
        assert!(notified.load(Ordering::Acquire), "redraw callback fired once prewarm finished");
        assert!(cache.all_ready(), "all portraits ready after background prewarm");
        assert!(!cache.try_claim_prewarm(), "already-warm cache needs no new prewarm thread");
        for pet in Pet::ALL {
            let sp = cache.try_get(pet).expect("portrait available for next paint");
            assert_eq!((sp.w, sp.h), (45, 24), "{pet:?} dimensions");
        }
    }
}
