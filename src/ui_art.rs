//! Small pixel-art pictures of the interface (assets/ui-art, sources and licences in assets/ui-art/SOURCES.md):
//! the vignettes above an empty page's words, pocket-ui's mark and the handhelds on About, first start and the boot
//! screen (the mark), the handhelds on the manual's Controls page,
//! the Settings categories' icons, the Year in review's stickers and the emblems on the fronts of boxes that are not a
//! game. Compiled into the binary like the system
//! pictures (`system_art`) and decoded the first time one is painted, then kept: a page that never shows one
//! never decodes it, and a frame that does only copies pixels.

use std::sync::OnceLock;

use crate::device::Model;
use crate::gfx::Canvas;
use crate::system_art::{decode, Sprite};

/// Every picture, by what it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Art {
    /// An empty wooden shelf with a plant: no games on the card.
    NoGames,
    /// A star resting on a cushion: no favourites yet.
    NoFavorites,
    /// An open blank notebook and a pencil: no play history yet.
    History,
    /// A small radio asleep under a moon: no network.
    Offline,
    /// A bell and an hourglass on a reception desk: a hotel's network asks to wait or sign in.
    Hotel,
    /// An instant camera and a blank photo: no screenshots.
    Screenshots,
    /// A magnifying glass beside an empty box: nothing matches.
    Search,
    /// A handheld asleep under a blanket: nothing played yet.
    NothingPlayed,
    /// pocket-ui's mark: a cartridge whose paper label has the four system stripes and a "p" (the boot screen, first
    /// start, About; the logo pack's `pocket-ui-mark.png`).
    Logo,
    Device(Model),
    Icon(Icon),
    Sticker(Sticker),
    Emblem(Emblem),
}

/// What is printed on the front of a box on the shelf that is not a game (`app_cabinet`'s `emblem`; the others there
/// borrow an empty page's vignette).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emblem {
    /// A wooden crate of cartridges with a brass label holder: Curator.
    Curator,
    /// A monitor with a game pad in front of it: PC streaming.
    Streaming,
    /// Pocket Media: the player's own films and music.
    Media,
    /// Round stickers on a peeled sheet: a sticker's shelf.
    Sticker,
    /// A game cartridge with a play triangle on its label and two dice in front: Just Play.
    JustPlay,
}

/// The Settings categories (`SETTINGS_GROUPS` in main.rs, in that order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Look,
    /// Screen & sound: a speaker with its waves.
    Sound,
    /// Controls (and the pause menu's achievements and players): a gamepad.
    Playing,
    /// Settings' Playing: a play button in a ring.
    Play,
    Games,
    Connections,
    System,
    /// The phone's bottom tabs (Android): Favourites, Search and Curator beside Games and System.
    Favourites,
    Search,
    Curator,
    /// Help & tools: a question mark.
    Help,
}

/// What a Year (or Month) in review card can be marked with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sticker {
    /// A game marked completed.
    Completed,
    /// 100 hours played in the period.
    HundredHours,
    /// Ten games or more on one console.
    TenGames,
    /// A week or more of days in a row.
    Streak,
    /// A game played again after a long time.
    CameBack,
    /// Your year: the first game of the year (a sprout in its pot).
    First,
    /// Your year: the most played game (a crown).
    TopGame,
    /// Your year: half of the sessions late in the evening.
    NightOwl,
    /// Your year: sessions early in the morning.
    EarlyBird,
    /// Your year: most of the time at weekends (an armchair and a cup).
    Weekend,
    /// Your year: games that went on after sleep (a moon on its pillow).
    Sleep,
    /// Your year: the longest session (a mug and a pad).
    Marathon,
    /// Your year: what the player leaned into (a painter's palette).
    Genres,
    /// Your year: the RetroAchievements tally (a rosette).
    Rosette,
}

const FILES: &[(Art, &[u8])] = &[
    (Art::NoGames, include_bytes!("../assets/ui-art/empty-no-games.png")),
    (Art::NoFavorites, include_bytes!("../assets/ui-art/empty-no-favorites.png")),
    (Art::History, include_bytes!("../assets/ui-art/empty-history.png")),
    (Art::Offline, include_bytes!("../assets/ui-art/empty-offline.png")),
    (Art::Hotel, include_bytes!("../assets/ui-art/empty-hotel.png")),
    (Art::Screenshots, include_bytes!("../assets/ui-art/empty-screenshots.png")),
    (Art::Search, include_bytes!("../assets/ui-art/empty-search.png")),
    (Art::NothingPlayed, include_bytes!("../assets/ui-art/empty-nothing-played.png")),
    (Art::Logo, include_bytes!("../assets/ui-art/logo.png")),
    (Art::Device(Model::MiniV2), include_bytes!("../assets/ui-art/device-miniv2.png")),
    (Art::Device(Model::MiniV1), include_bytes!("../assets/ui-art/device-miniv1.png")),
    (Art::Device(Model::Pocket5), include_bytes!("../assets/ui-art/device-rp5.png")),
    (Art::Device(Model::Flip2), include_bytes!("../assets/ui-art/device-flip2.png")),
    (Art::Device(Model::Pocket6), include_bytes!("../assets/ui-art/device-rp6.png")),
    (Art::Device(Model::Nova), include_bytes!("../assets/ui-art/device-nova.png")),
    (Art::Icon(Icon::Look), include_bytes!("../assets/ui-art/icon-look.png")),
    (Art::Icon(Icon::Playing), include_bytes!("../assets/ui-art/icon-playing.png")),
    (Art::Icon(Icon::Play), include_bytes!("../assets/ui-art/icon-play.png")),
    (Art::Icon(Icon::Games), include_bytes!("../assets/ui-art/icon-games.png")),
    (Art::Icon(Icon::Connections), include_bytes!("../assets/ui-art/icon-connections.png")),
    (Art::Icon(Icon::System), include_bytes!("../assets/ui-art/icon-system.png")),
    (Art::Icon(Icon::Favourites), include_bytes!("../assets/ui-art/icon-favourites.png")),
    (Art::Icon(Icon::Search), include_bytes!("../assets/ui-art/icon-search.png")),
    (Art::Icon(Icon::Curator), include_bytes!("../assets/ui-art/icon-curator.png")),
    (Art::Icon(Icon::Sound), include_bytes!("../assets/ui-art/icon-sound.png")),
    (Art::Icon(Icon::Help), include_bytes!("../assets/ui-art/icon-help.png")),
    (Art::Sticker(Sticker::Completed), include_bytes!("../assets/ui-art/sticker-completed.png")),
    (Art::Sticker(Sticker::HundredHours), include_bytes!("../assets/ui-art/sticker-hundred-hours.png")),
    (Art::Sticker(Sticker::TenGames), include_bytes!("../assets/ui-art/sticker-ten-games.png")),
    (Art::Sticker(Sticker::Streak), include_bytes!("../assets/ui-art/sticker-streak.png")),
    (Art::Sticker(Sticker::CameBack), include_bytes!("../assets/ui-art/sticker-came-back.png")),
    (Art::Sticker(Sticker::First), include_bytes!("../assets/ui-art/sticker-first.png")),
    (Art::Sticker(Sticker::TopGame), include_bytes!("../assets/ui-art/sticker-topgame.png")),
    (Art::Sticker(Sticker::NightOwl), include_bytes!("../assets/ui-art/sticker-night-owl.png")),
    (Art::Sticker(Sticker::EarlyBird), include_bytes!("../assets/ui-art/sticker-earlybird.png")),
    (Art::Sticker(Sticker::Weekend), include_bytes!("../assets/ui-art/sticker-weekend.png")),
    (Art::Sticker(Sticker::Sleep), include_bytes!("../assets/ui-art/sticker-sleep.png")),
    (Art::Sticker(Sticker::Marathon), include_bytes!("../assets/ui-art/sticker-marathon.png")),
    (Art::Sticker(Sticker::Genres), include_bytes!("../assets/ui-art/sticker-genres.png")),
    (Art::Sticker(Sticker::Rosette), include_bytes!("../assets/ui-art/sticker-rosette.png")),
    (Art::Emblem(Emblem::Curator), include_bytes!("../assets/ui-art/emblem-curator.png")),
    (Art::Emblem(Emblem::Streaming), include_bytes!("../assets/ui-art/emblem-streaming.png")),
    (Art::Emblem(Emblem::Media), include_bytes!("../assets/ui-art/emblem-media.png")),
    (Art::Emblem(Emblem::Sticker), include_bytes!("../assets/ui-art/emblem-sticker.png")),
    (Art::Emblem(Emblem::JustPlay), include_bytes!("../assets/ui-art/emblem-justplay.png")),
];

/// The decoded picture, decoded on first use and kept.
pub fn get(art: Art) -> Option<&'static Sprite> {
    static DECODED: [OnceLock<Option<Sprite>>; FILES.len()] = [const { OnceLock::new() }; FILES.len()];
    let i = FILES.iter().position(|(a, _)| *a == art)?;
    DECODED[i].get_or_init(|| decode(FILES[i].1)).as_ref()
}

/// The Mini V2's controls in the picture's pixels (`device-miniv2.png`; assets/ui-art/anchors.json, written by
/// tools/draw_devices.py with the picture). Face buttons are by where they sit: north, east, south, west.
pub mod anchors {
    pub const L: (i32, i32) = (38, 3);
    pub const R: (i32, i32) = (206, 3);
    pub const SELECT: (i32, i32) = (23, 14);
    pub const START: (i32, i32) = (221, 14);
    pub const DPAD: (i32, i32) = (35, 34);
    pub const NORTH: (i32, i32) = (209, 24);
    pub const EAST: (i32, i32) = (219, 34);
    pub const SOUTH: (i32, i32) = (209, 44);
    pub const WEST: (i32, i32) = (199, 34);
    pub const LSTICK: (i32, i32) = (38, 73);
    pub const RSTICK: (i32, i32) = (206, 73);
    pub const HOME: (i32, i32) = (23, 103);
    pub const BACK: (i32, i32) = (221, 103);
}

/// Width and height of `art` painted `k` times as large; (0, 0) when it is missing.
pub fn size(art: Art, k: i32) -> (i32, i32) {
    get(art).map_or((0, 0), |s| (s.w as i32 * k, s.h as i32 * k))
}

/// `art` at (x, y), each of its pixels a `k` x `k` square (whole numbers keep pixel art crisp).
pub fn paint(c: &mut Canvas, art: Art, x: i32, y: i32, k: i32) {
    if let Some(s) = get(art) {
        blit(c, s, x, y, k, None);
    }
}

/// An icon (white on clear) at (x, y), `k` times as large, in `color`.
pub fn paint_tinted(c: &mut Canvas, art: Art, x: i32, y: i32, k: i32, color: u32) {
    if let Some(s) = get(art) {
        blit(c, s, x, y, k, Some(color));
    }
}

fn blit(c: &mut Canvas, s: &Sprite, x: i32, y: i32, k: i32, tint: Option<u32>) {
    let k = k.max(1);
    for sy in 0..s.h as i32 {
        let y0 = y + sy * k;
        if y0 + k <= 0 || y0 >= c.h {
            continue;
        }
        let mut sx = 0;
        while sx < s.w as i32 {
            let p = s.px[(sy * s.w as i32 + sx) as usize];
            if p >> 24 == 0 {
                sx += 1;
                continue;
            }
            // A run of the same colour is one rectangle.
            let mut end = sx + 1;
            while end < s.w as i32 && s.px[(sy * s.w as i32 + end) as usize] == p {
                end += 1;
            }
            c.rect(x + sx * k, y0, (end - sx) * k, k, tint.unwrap_or(p & 0x00ff_ffff));
            sx = end;
        }
    }
}

/// How large an empty page's picture is painted: twice its pixels, once on a screen too low for that.
pub fn empty_scale(screen_h: i32) -> i32 {
    if screen_h >= 900 {
        2
    } else {
        1
    }
}

/// An empty page's picture above its words. The words' heading has its baseline at `title_base` (type `title_px`);
/// the picture is painted at `x` (its left edge, or its middle when `centered`), its bottom 28 px above the heading's
/// capitals, and no higher than `top`. Returns how far the words must move down to make room (0 when they already
/// sit low enough), so the caller adds it to their y.
pub fn above_words(c: &mut Canvas, art: Art, x: i32, centered: bool, top: i32, title_base: i32, title_px: u32) -> i32 {
    above_words_row(c, &[art], x, centered, top, title_base, title_px)
}

/// [`above_words`] for pictures side by side (first start: pocket-ui's mark beside the handheld), standing on one line
/// `ROW_GAP` pixels of the picture apart. The mark is drawn at twice the row's scale (`row_scale`): one of its pixels
/// is two of the handheld's, so the small cartridge stands about as tall as the handheld.
pub fn above_words_row(c: &mut Canvas, arts: &[Art], x: i32, centered: bool, top: i32, title_base: i32, title_px: u32) -> i32 {
    let k = empty_scale(c.h);
    let (w, h) = row_size(arts, k);
    if h == 0 {
        return 0;
    }
    let caps = title_base - crate::type_scale::px(title_px) as i32 * 3 / 4;
    let y = (caps - 28 - h).max(top);
    let x = if centered { x - w / 2 } else { x };
    paint_row(c, arts, x, y, k);
    (y + h + 28 - caps).max(0)
}

/// What [`above_words`] returns on a screen `screen_h` high, without painting: a page that measures its lines before it
/// paints them (`App::starter_home_fit`) counts the picture's push too.
pub fn words_drop(screen_h: i32, art: Art, top: i32, title_base: i32, title_px: u32) -> i32 {
    let (_, h) = row_size(&[art], empty_scale(screen_h));
    if h == 0 {
        return 0;
    }
    let caps = title_base - crate::type_scale::px(title_px) as i32 * 3 / 4;
    ((caps - 28 - h).max(top) + h + 28 - caps).max(0)
}

/// Pixels of the picture between two pictures of a row.
pub const ROW_GAP: i32 = 16;

/// How many of the row's pixels a pixel of `art` takes in a row: 2 for pocket-ui's 50 px mark, 1 for the rest.
fn row_scale(art: Art) -> i32 {
    if art == Art::Logo {
        2
    } else {
        1
    }
}

/// The handheld to draw (About, the first start's welcome): this one's own picture. On Android, where the device tree names no
/// handheld, the one Android's model name (`ro.product.model`) names; none for an Android device we have no picture of (0.8.3:
/// every Android phone and handheld showed a Retroid Pocket Mini V2). A Linux handheld not known keeps the Mini V2. Not in the
/// player's build (android/player, no `handheld` feature), which draws no handheld.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn this_device() -> Option<Art> {
    #[cfg(target_os = "android")]
    let name = crate::render_scale::android_property("ro.product.model");
    #[cfg(not(target_os = "android"))]
    let name = std::env::var("POCKETUI_ANDROID_MODEL").unwrap_or_default();
    device_art_for(crate::device::current().model, crate::device::android_profile(), &name)
}

/// [`this_device`] with the device tree's model, Android's profile and Android's model name given.
pub fn device_art_for(model: Option<Model>, android: bool, android_name: &str) -> Option<Art> {
    let model = match model {
        Some(m) => m,
        None if android => android_model(android_name)?,
        None => Model::MiniV2,
    };
    Some(Art::Device(model)).filter(|a| get(*a).is_some())
}

/// Our pictures' handhelds by Android's model name (Retroid's say "Retroid Pocket Mini V2", "Retroid Pocket 5", …).
fn android_model(name: &str) -> Option<Model> {
    let n = name.to_ascii_lowercase();
    if !n.contains("retroid") && !n.contains("pocket") {
        return None;
    }
    [("mini v2", Model::MiniV2), ("pocket 5", Model::Pocket5), ("flip 2", Model::Flip2), ("flip2", Model::Flip2), ("pocket 6", Model::Pocket6), ("nova", Model::Nova), ("pocket mini", Model::MiniV1)]
        .into_iter()
        .find(|(k, _)| n.contains(k))
        .map(|(_, m)| m)
}

/// Width and height of `arts` side by side at `k` (the tallest sets the height); (0, 0) when none is there.
pub fn row_size(arts: &[Art], k: i32) -> (i32, i32) {
    let sizes: Vec<(i32, i32)> = arts.iter().map(|a| size(*a, k * row_scale(*a))).filter(|s| s.1 > 0).collect();
    if sizes.is_empty() {
        return (0, 0);
    }
    let w = sizes.iter().map(|s| s.0).sum::<i32>() + ROW_GAP * k * (sizes.len() as i32 - 1);
    (w, sizes.iter().map(|s| s.1).max().unwrap_or(0))
}

/// `arts` side by side from (x, y), their bottoms on one line (the row's height from `row_size`).
pub fn paint_row(c: &mut Canvas, arts: &[Art], x: i32, y: i32, k: i32) {
    let h = row_size(arts, k).1;
    let mut x = x;
    for a in arts {
        let ak = k * row_scale(*a);
        let (aw, ah) = size(*a, ak);
        if ah == 0 {
            continue;
        }
        paint(c, *a, x, y + h - ah, ak);
        x += aw + ROW_GAP * k;
    }
}

#[cfg(test)]
mod tests {
    /// 0.8.3: About and the first start drew a Retroid Pocket Mini V2 on every Android device. Android's model name picks
    /// one of ours, an unknown Android device gets none (About shows pocket-ui's mark), a device tree's model wins.
    #[test]
    fn the_handheld_drawn_is_this_one_or_none_on_an_unknown_android_device() {
        assert_eq!(device_art_for(None, true, "RG556"), None, "no picture of it: none");
        assert_eq!(device_art_for(None, true, "Pixel 8"), None);
        assert_eq!(device_art_for(None, true, ""), None);
        assert_eq!(device_art_for(None, true, "Retroid Pocket Mini V2"), Some(Art::Device(Model::MiniV2)));
        assert_eq!(device_art_for(None, true, "Retroid Pocket 5"), Some(Art::Device(Model::Pocket5)));
        assert_eq!(device_art_for(None, true, "Retroid Pocket Flip 2"), Some(Art::Device(Model::Flip2)));
        assert_eq!(device_art_for(None, true, "Retroid Pocket Flip2"), Some(Art::Device(Model::Flip2)));
        assert_eq!(device_art_for(None, true, "Retroid Pocket Nova"), Some(Art::Device(Model::Nova)));
        assert_eq!(device_art_for(None, true, "Retroid Pocket Mini"), Some(Art::Device(Model::MiniV1)));
        assert_eq!(device_art_for(Some(Model::Pocket6), true, "RG556"), Some(Art::Device(Model::Pocket6)), "the device tree's model first");
        assert_eq!(device_art_for(None, false, ""), Some(Art::Device(Model::MiniV2)), "a Linux handheld not known: as before");
    }

    use super::*;

    /// A page that measures before it paints (Home with no games) moves its words by what the painted picture moves them.
    #[test]
    fn the_measured_push_is_the_painted_one() {
        for (w, h) in [(1280, 960), (1024, 768), (1240, 1080)] {
            let mut buf = vec![0u32; (w * h) as usize];
            let mut c = crate::gfx::Canvas::new(&mut buf, w, h);
            for top in [110, 0, -40] {
                let painted = above_words(&mut c, Art::NoGames, 40, false, top, 300 - (110 - top), 50);
                assert_eq!(words_drop(h as i32, Art::NoGames, top, 300 - (110 - top), 50), painted, "{w}x{h} top {top}");
            }
        }
    }

    #[test]
    fn every_picture_decodes_with_on_off_transparency() {
        for (art, _) in FILES {
            let s = get(*art).unwrap_or_else(|| panic!("{art:?} does not decode"));
            assert!(s.w > 0 && s.h > 0, "{art:?}");
            assert!(s.px.iter().all(|p| p >> 24 == 0 || p >> 24 == 0xff), "{art:?}: only clear or solid pixels");
            assert!(s.px.iter().any(|p| p >> 24 == 0) && s.px.iter().any(|p| p >> 24 == 0xff), "{art:?}: a picture on clear");
        }
    }

    #[test]
    fn just_plays_emblem_is_as_big_as_the_other_emblems() {
        // A case's front without a cover prints its emblem (app_cabinet's `emblem`); a missing or tiny one would leave Just
        // Play's case as a plain grey card again.
        let (w, h) = size(Art::Emblem(Emblem::JustPlay), 1);
        assert!(w >= 80 && h >= 70, "{w}x{h}");
        for e in [Emblem::Curator, Emblem::Streaming, Emblem::Media, Emblem::Sticker] {
            let (ow, oh) = size(Art::Emblem(e), 1);
            assert!(w * h * 10 >= ow * oh * 7, "{e:?} {ow}x{oh} against {w}x{h}");
        }
    }

    #[test]
    fn the_mark_stands_beside_the_handheld_on_one_line() {
        assert_eq!(size(Art::Logo, 1), (50, 52), "the logo pack's mark, one pixel a pixel");
        let row = [Art::Logo, Art::Device(Model::MiniV2)];
        let (dw, dh) = size(Art::Device(Model::MiniV2), 2);
        // In a row the mark takes two of the row's pixels a pixel: 200 x 208 beside the handheld at twice its size.
        assert_eq!(row_size(&row, 2), (200 + ROW_GAP * 2 + dw, dh.max(208)));
        let (w, h) = row_size(&row, 2);
        let mut buf = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        paint_row(&mut c, &row, 0, 0, 2);
        let lit_row = |y: i32, x0: i32, x1: i32| (x0..x1).any(|x| buf[(y * w + x) as usize] != 0);
        assert!((h - 4..h).any(|y| lit_row(y, 0, 200)), "the mark stands on the row's bottom line");
    }

    #[test]
    fn every_device_has_a_picture_and_icons_are_one_colour() {
        for m in [Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::Flip2, Model::Pocket6, Model::Nova] {
            assert!(get(Art::Device(m)).is_some(), "{m:?}");
        }
        for i in [Icon::Look, Icon::Playing, Icon::Play, Icon::Games, Icon::Connections, Icon::System, Icon::Favourites, Icon::Search, Icon::Curator] {
            let s = get(Art::Icon(i)).unwrap();
            assert_eq!((s.w, s.h), (16, 16), "{i:?}");
            assert!(s.px.iter().all(|p| *p == 0 || *p == 0xffff_ffff), "{i:?}: white on clear, so it takes the row's colour");
        }
    }

    #[test]
    fn the_anchors_sit_on_the_controls_of_the_picture() {
        let s = get(Art::Device(Model::MiniV2)).unwrap();
        let solid = |(x, y): (i32, i32)| s.px[(y * s.w as i32 + x) as usize] >> 24 != 0;
        use anchors::*;
        for a in [L, R, SELECT, START, DPAD, NORTH, EAST, SOUTH, WEST, LSTICK, RSTICK, HOME, BACK] {
            assert!(solid(a), "{a:?} is on the picture");
        }
        let json = include_str!("../assets/ui-art/anchors.json");
        for (key, a) in [("\"select\"", SELECT), ("\"home\"", HOME), ("\"X\"", NORTH), ("\"B\"", SOUTH), ("\"rstick\"", RSTICK)] {
            let at = json.find(key).unwrap();
            let nums: String = json[at..].chars().skip_while(|c| *c != '[').take_while(|c| *c != ']').filter(|c| c.is_ascii_digit() || *c == ',').collect();
            assert_eq!(nums, format!("{},{}", a.0, a.1), "{key} matches anchors.json");
        }
    }

    #[test]
    fn the_words_move_down_only_as_far_as_the_picture_needs() {
        let mut buf = vec![0u32; 1240 * 1080];
        let mut c = Canvas::new(&mut buf, 1240, 1080);
        let (_, h) = size(Art::NoGames, 2);
        // Heading at 300: the picture can't fit above it under the top line, so the words move.
        let dy = above_words(&mut c, Art::NoGames, 72, false, 120, 300, 50);
        assert_eq!(dy, 120 + h + 28 - (300 - crate::type_scale::px(50) as i32 * 3 / 4));
        assert!(c.pixels().iter().any(|p| *p != 0), "painted");
        // Heading low enough: nothing moves.
        assert_eq!(above_words(&mut c, Art::NoGames, 620, true, 120, 700, 50), 0);
    }

    #[test]
    fn painting_a_vignette_is_cheap() {
        let mut buf = vec![0u32; 1240 * 1080];
        let mut c = Canvas::new(&mut buf, 1240, 1080);
        paint(&mut c, Art::NoGames, 0, 0, 2);
        let t = crate::testutil::clock::CpuInstant::now();
        for _ in 0..100 {
            paint(&mut c, Art::NoGames, 72, 120, 2);
        }
        // About 20 µs a time on the build machine; a frame has 16 ms.
        assert!(t.elapsed().as_micros() / 100 < 1500, "{:?}", t.elapsed() / 100);
    }
}
