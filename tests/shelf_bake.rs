//! The Cabinet's pictures made by helper threads (`shelf_bake`) are, byte for byte, the ones a single thread makes, on
//! every screen, in every style, size, colour and language.
//!
//! The reference here does not go through `shelf_bake`: it calls the painters one after the other as the Cabinet did
//! before it had helpers ([`serial`]). What a painter reads from its thread is set on the test's thread alone, while the
//! program's own values say something else: a helper that is not given a value paints with the wrong one.
//!
//! Every test first shows that what it compares makes a difference at all.

use std::sync::{Arc, RwLock, RwLockReadGuard};

use pocket_ui::cabinet_art::{self as art, Look, Pic, ShapeShadow};
use pocket_ui::case_patina::{self, PatinaTier};
use pocket_ui::case_stickers::{self, CaseStickers};
use pocket_ui::custom_theme::CustomTheme;
use pocket_ui::font_style::{self, FontStyle, RetroLetters};
use pocket_ui::gfx::Canvas;
use pocket_ui::i18n::{self, Lang};
use pocket_ui::media::system_spine::{Logo, Source};
use pocket_ui::media::{self, Medium};
use pocket_ui::palette::{self, Colours};
use pocket_ui::room_light::Light;
use pocket_ui::scaled_layout;
use pocket_ui::shelf_bake::{self, Dress, Helper, Job, Made, Shadow, SpineJob};
use pocket_ui::shrink_wrap;
use pocket_ui::system_art;
use pocket_ui::text::{Face, Text};
use pocket_ui::tv_mode;
use pocket_ui::type_scale::{self, TextSize};

include!("common/root.rs");

/// The colour theme belongs to the whole program: one test changes it, the others only paint in it.
static THEME: RwLock<()> = RwLock::new(());

/// For every test: the letters pocket-ui ships, wherever the test binary lies.
fn painting() -> RwLockReadGuard<'static, ()> {
    fonts();
    THEME.read().unwrap_or_else(|e| e.into_inner())
}

fn fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::path::Path::new(&ROOT).join("assets/fonts");
        assert!(dir.is_dir(), "{} is not there", dir.display());
        std::env::set_var("POCKETUI_FONTS_DIR", dir);
    });
}

/// The seven screens pocket-ui is judged on: the panel and the page it is laid out on. The first two are painted at 2:1,
/// the third at 4:3.
const SCREENS: [((u32, u32), (u32, u32)); 7] = [
    ((720, 720), (1440, 1440)),
    ((640, 480), (1280, 960)),
    ((960, 720), (1280, 960)),
    ((1024, 768), (1024, 768)),
    ((1280, 720), (1280, 720)),
    ((1920, 1080), (1920, 1080)),
    ((2560, 1600), (2560, 1600)),
];

const STYLES: [(FontStyle, RetroLetters); 3] =
    [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)];

const PRINTED: Look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
const TAPED: Look = Look { color: 0x8a8578, band: 0x7a6cb0, plastic: 0x9c99a2, tape: true };
const STUCK: CaseStickers = CaseStickers { completed: true, hundred: false, favourite: true, playing: false, goty: Some(1998) };
const EVENING: Light = Light { r: 250, g: 214, b: 170, lamp: 40 };
/// Its high half matters: cut to 32 bits the glare band and the sticker's tilt move.
const SEED: u64 = 0x979f_0015_ca87_9fde;

fn plain(medium: Medium, title: &str) -> SpineJob {
    let dress = Dress { patina: PatinaTier::None, patina_seed: SEED ^ 1, case: CaseStickers::default(), sealed: false, case_seed: SEED };
    SpineJob { medium, look: PRINTED, title: title.into(), dress, ajar: None }
}

fn dressed(medium: Medium, title: &str) -> SpineJob {
    let mut job = plain(medium, title);
    job.dress.case = STUCK;
    job.dress.sealed = true;
    job
}

/// One of each kind of case the shelf shows.
fn cases() -> Vec<SpineJob> {
    let mut worn = plain(Medium::N64, "Banjo-Kazooie");
    worn.dress.patina = PatinaTier::Classic;
    worn.dress.case = STUCK;
    let mut open = plain(Medium::Ps1, "Final Fantasy VII");
    open.ajar = Some(media::game_in("psx", std::path::Path::new("/roms/Final Fantasy VII (USA).cue")));
    let mut taped = plain(Medium::Nes, "Micro Mages");
    taped.look = TAPED;
    let mut taped_open = plain(Medium::Snes, "Super Boss Gaiden");
    taped_open.look = TAPED;
    taped_open.ajar = Some(media::game_in("snes", std::path::Path::new("/roms/Super Boss Gaiden (USA).sfc")));
    vec![
        // Short, in Korean: its letters are drawn at a whole multiple of the screen's step, a Latin title is the same
        // size at every step.
        plain(Medium::Snes, "별의 커비"),
        dressed(Medium::Snes, "The Legend of Zelda: A Link to the Past"),
        dressed(Medium::Ps2, "Ico"),
        worn,
        open,
        taped,
        taped_open,
    ]
}

/// A case's spine as the Cabinet made it on its one thread.
fn serial(text: &mut Text, job: &SpineJob) -> Pic {
    let Dress { patina, patina_seed, case, sealed, case_seed } = job.dress;
    let mut spine = media::spine_with(text, job.medium, 1.0, job.look, &job.title, 37.0);
    case_patina::apply_spine(&mut spine, patina, patina_seed);
    if !case.is_empty() {
        let (_, label_y, _, _) = media::spine_label_rect(job.medium, 1.0);
        let w = spine.w;
        case_stickers::on_spine(text, &mut spine, &case, (0, 0, w, label_y), case_seed);
    }
    if sealed {
        shrink_wrap::wrap(&mut spine, media::shelf_scale(), case_seed, shrink_wrap::Glare::Spine);
    }
    match job.ajar {
        Some(game) => media::ajar_spine(text, spine, game, media::shelf_scale(), job.look),
        None => spine,
    }
}

/// `paint` on a thread of its own that was handed this one's helper: what `shelf_bake::all` does for each of its threads,
/// without the chance that the test's own thread is quicker.
fn on_helper<R: Send>(text: &mut Text, paint: impl FnOnce(&mut Text) -> R + Send) -> R {
    let helper = Helper::of(text);
    std::thread::scope(|s| s.spawn(move || helper.work(paint)).join().expect("the helper"))
}

fn pic(made: Made) -> Pic {
    match made {
        Made::Pic(p) | Made::Console(p, _) => p,
        Made::Shadow(_) => panic!("a shadow, no picture"),
    }
}

fn helped(text: &mut Text, job: &Job) -> Pic {
    pic(on_helper(text, |text| shelf_bake::make(text, job)))
}

/// Where two pictures differ first, and in how many pixels.
fn difference(a: &Pic, b: &Pic) -> Option<String> {
    if (a.w, a.h) != (b.w, b.h) {
        return Some(format!("{}x{} against {}x{}", a.w, a.h, b.w, b.h));
    }
    let n = a.px.iter().zip(&b.px).filter(|(a, b)| a != b).count();
    let first = a.px.iter().zip(&b.px).position(|(a, b)| a != b)? as i32;
    Some(format!("{n} of {} pixels, the first at {},{}", a.px.len(), first % a.w, first / a.w))
}

fn same(a: &Pic, b: &Pic, what: &str) {
    if let Some(d) = difference(a, b) {
        panic!("{what}: {d}");
    }
}

/// `paint` as on a screen, on this thread only.
fn on_screen<R>((panel, page): ((u32, u32), (u32, u32)), paint: impl FnOnce() -> R) -> R {
    let scale = media::shelf_scale_for(page.1 as i32);
    scaled_layout::with_step(page, panel, || media::with_shelf_scale(scale, paint))
}

fn at_size<R>(size: TextSize, paint: impl FnOnce() -> R) -> R {
    let before = type_scale::get();
    type_scale::set(size);
    let out = paint();
    type_scale::set(before);
    out
}

#[test]
fn every_case_is_the_same_from_a_helper_on_every_screen_in_every_style() {
    let _theme = painting();
    let cases = cases();
    let mut korean = std::collections::BTreeSet::new();
    for screen in SCREENS {
        for (style, letters) in STYLES {
            let _style = font_style::for_this_thread(style, letters);
            for size in [TextSize::Normal, TextSize::Large] {
                on_screen(screen, || {
                    at_size(size, || {
                        let mut text = Text::new();
                        let jobs: Vec<Job> = cases.iter().map(|c| Job::Spine(c.clone())).collect();
                        let own: Vec<Pic> = cases.iter().map(|c| serial(&mut text, c)).collect();
                        let what = |i: usize| format!("{:?} {style:?} {letters:?} {size:?}: {}", screen.0, cases[i].title);
                        for (i, job) in jobs.iter().enumerate() {
                            same(&helped(&mut text, job), &own[i], &what(i));
                        }
                        // And all of them at once, whoever makes which.
                        let (made, shared) = shelf_bake::all(&mut text, &jobs, 3);
                        assert_eq!(shared.helpers, 3);
                        for (i, made) in made.into_iter().enumerate() {
                            same(&pic(made), &own[i], &format!("at once, {}", what(i)));
                        }
                        if style == FontStyle::Retro && letters == RetroLetters::Departure && size == TextSize::Normal {
                            korean.insert((own[0].w, own[0].px.clone()));
                        }
                    });
                });
            }
        }
    }
    // The case the step shows on: the same shelf scale at 1:1 paints other letters than 2:1.
    let _style = font_style::for_this_thread(FontStyle::Retro, RetroLetters::Departure);
    let at = |panel| on_screen((panel, (1280, 960)), || serial(&mut Text::new(), &cases[0]));
    assert!(difference(&at((640, 480)), &at((1280, 960))).is_some(), "the Korean title doesn't depend on the step: this test proves nothing");
    assert!(korean.len() > 1);
}

#[test]
fn free_text_on_a_helper_follows_the_text_size_and_the_tv() {
    let _theme = painting();
    let _style = font_style::for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
    let line = |text: &mut Text| {
        let mut px = vec![0u32; 200 * 40];
        let w = text.draw(&mut Canvas::new(&mut px, 200, 40), Face::Body, 21, 4, 30, 0xffffff, "Hxg 21");
        (type_scale::px(21), w, px)
    };
    let mut seen = Vec::new();
    for (size, tv, px) in [(TextSize::Normal, false, 21), (TextSize::Large, false, 24), (TextSize::Normal, true, 25)] {
        type_scale::with_ppi(None, (1280, 960), (1280, 960), || {
            at_size(size, || {
                let _tv = tv_mode::for_this_thread(tv);
                let mut text = Text::new();
                let own = line(&mut text);
                assert_eq!(own.0, px, "{size:?}, TV {tv}: the size this test is about");
                let theirs = on_helper(&mut text, line);
                assert_eq!(theirs.0, px, "{size:?}, TV {tv}: the helper's size");
                assert!(theirs == own, "{size:?}, TV {tv}: the helper's line");
                seen.push(own.2);
            });
        });
    }
    assert!(seen[0] != seen[1] && seen[0] != seen[2]);
}

/// Dark, light and the middle of the change between them, in the built-in woods, a custom theme and a wood of its own.
#[test]
fn walls_boards_and_the_console_are_the_same_from_a_helper_in_every_light_and_colour() {
    fonts();
    let _alone = THEME.write().unwrap_or_else(|e| e.into_inner());
    let console = system_art::get("snes").expect("the SNES");
    let shadow = Shadow { dx: 14, dy: 18, blur: 20 };
    let grain = Pic::of(8, 8, (0..64u32).map(|i| 0xff00_0000 | (i * 3) << 16 | 0x40 << 8 | (255 - i * 3)).collect());
    let mine = |wood: Option<Pic>| {
        Arc::new(CustomTheme {
            slug: "mine".into(),
            name: "Mine".into(),
            author: String::new(),
            base: Colours::Rose,
            scheme: *Colours::Lagoon.scheme(),
            wood_texture: wood.map(Arc::new),
            wallpaper: None,
            adjustments: Vec::new(),
        })
    };
    let themes: [(&str, Option<Arc<CustomTheme>>); 3] = [("built in", None), ("custom", Some(mine(None))), ("own wood", Some(mine(Some(grain))))];
    for (name, theme) in themes {
        let textured = theme.as_ref().is_some_and(|t| t.wood_texture.is_some());
        palette::set_custom_theme(theme);
        for (style, letters) in [STYLES[0], STYLES[1]] {
            let _style = font_style::for_this_thread(style, letters);
            let mut walls = Vec::new();
            for blend in [0u8, 128, 255] {
                palette::scoped(blend, || {
                    let mut text = Text::new();
                    let what = |job: &str| format!("{job}, {name}, {style:?}, blend {blend}");
                    let mut wall = art::compartment(420, 180, 7);
                    EVENING.tint_all(&mut wall.px);
                    same(&helped(&mut text, &Job::Wall { w: 420, inner: 180, seed: 7, light: EVENING }), &wall, &what("wall"));
                    let mut board = art::top_board(420, 24);
                    EVENING.tint_all(&mut board.px);
                    same(&helped(&mut text, &Job::Board { w: 420, h: 24, light: EVENING }), &board, &what("board"));

                    let s = console.fitted(260, 160);
                    let mut stands = Pic::of(s.w as i32, s.h as i32, s.px);
                    art::light_from_above(&mut stands, 0xffe0b0);
                    let job = Job::Console { sprite: console, w: 260, h: 160, glow: Some(0xffe0b0), shadow };
                    let Made::Console(made, mask) = on_helper(&mut text, |text| shelf_bake::make(text, &job)) else { panic!("no console") };
                    same(&made, &stands, &what("console"));
                    same_shadow(mask.into(), &ShapeShadow::of(&stands, 14, 18, 20), stands.w, stands.h, &what("the console's shadow"));
                    walls.push(wall);
                });
            }
            if !textured {
                assert!(difference(&walls[1], &walls[0]).is_some(), "{name}, {style:?}: the middle is the dark wall");
                assert!(difference(&walls[1], &walls[2]).is_some(), "{name}, {style:?}: the middle is the light wall");
            }
        }
    }
    palette::set_custom_theme(None);
}

/// Two shadows laid on the same ground.
fn same_shadow(a: ShapeShadow, b: &ShapeShadow, w: i32, h: i32, what: &str) {
    let on = |s: &ShapeShadow| {
        let (w, h) = (w + 120, h + 120);
        let mut px = vec![0x00c0_a080u32; (w * h) as usize];
        s.paint(&mut Canvas::new(&mut px, w as u32, h as u32), 40, 40, 0.5, (0, h));
        Pic::of(w, h, px)
    };
    let own = on(b);
    assert!(own.px.iter().any(|p| *p != 0x00c0_a080), "{what}: no shadow at all");
    same(&on(&a), &own, what);
}

#[test]
fn a_handheld_in_the_tvs_place_keeps_its_shadow() {
    let _theme = painting();
    let s = system_art::get("gba").expect("the GBA").fitted(300, 200);
    let body = Pic::of(s.w as i32, s.h as i32, s.px);
    let shadow = Shadow { dx: 9, dy: 12, blur: 16 };
    let Made::Shadow(mask) = on_helper(&mut Text::new(), |text| shelf_bake::make(text, &Job::HandShadow { body: &body, shadow })) else { panic!("no shadow") };
    same_shadow(mask.into(), &ShapeShadow::of(&body, 9, 12, 16), body.w, body.h, "the handheld's shadow");
}

#[test]
fn names_in_every_script_are_the_same_from_a_helper_in_every_language() {
    let _theme = painting();
    let names = [
        "Pokémon Émeraude",
        "Truyền thuyết của những người hùng",
        "Тетрис",
        "별의 커비",
        "ゼルダの伝説",
        "塞尔达传说",
        "超級瑪利歐",
        "FF VII ファイナル 骨",
    ];
    for (style, letters) in STYLES {
        let _style = font_style::for_this_thread(style, letters);
        for lang in Lang::ALL {
            let _lang = i18n::for_this_thread(lang);
            let mut text = Text::new();
            let empty = serial(&mut text, &plain(Medium::Snes, ""));
            for name in names {
                let job = plain(Medium::Snes, name);
                let own = serial(&mut text, &job);
                assert!(difference(&own, &empty).is_some(), "{lang:?} {style:?}: \"{name}\" shows nothing");
                same(&helped(&mut text, &Job::Spine(job)), &own, &format!("{lang:?} {style:?} {letters:?}: {name}"));
            }
        }
    }
    // The letter Japan and China write differently, from one file each.
    let bone = |lang| {
        let _lang = i18n::for_this_thread(lang);
        serial(&mut Text::new(), &plain(Medium::Snes, "骨"))
    };
    assert!(difference(&bone(Lang::Ja), &bone(Lang::Zh)).is_some(), "骨 is the same in both languages: this test proves nothing");
}

#[test]
fn a_sealed_case_shows_its_stickers_under_the_film() {
    let _theme = painting();
    let mut text = Text::new();
    let job = dressed(Medium::Snes, "Star Fox");
    let own = serial(&mut text, &job);
    let without = |change: fn(&mut Dress)| {
        let mut job = job.clone();
        change(&mut job.dress);
        serial(&mut Text::new(), &job)
    };
    assert!(difference(&own, &without(|d| d.case = CaseStickers::default())).is_some(), "the sticker doesn't show");
    assert!(difference(&own, &without(|d| d.sealed = false)).is_some(), "the film doesn't show");
    assert!(difference(&own, &without(|d| d.case_seed &= 0xffff_ffff)).is_some(), "half the seed makes the same case");
    // Made here as well as there: the order of the layers is no matter of threads.
    let Made::Pic(here) = shelf_bake::make(&mut text, &Job::Spine(job.clone())) else { panic!("no picture") };
    same(&here, &own, "on this thread");
    same(&helped(&mut text, &Job::Spine(job)), &own, "from a helper");
}

/// A made-up console logo in the size ScreenScraper sends: a long bar with a block standing up at its left end, in
/// `colour`, with a wide clear border.
fn logo(source: Source, colour: u32) -> Logo {
    let (w, h) = (600, 300);
    let shape = |x: i32, y: i32| (60..540).contains(&x) && (180..240).contains(&y) || (60..140).contains(&x) && (90..240).contains(&y);
    let px = (0..h).flat_map(|y| (0..w).map(move |x| if shape(x, y) { 0xff00_0000 | colour } else { 0 })).collect();
    Logo { source, pic: Pic::of(w, h, px) }
}

/// Where a logo changed a spine that has no title: (x, y, width, height).
fn changed(a: &Pic, b: &Pic) -> (i32, i32, i32, i32) {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let at: Vec<(i32, i32)> = (0..a.px.len()).filter(|&i| a.px[i] != b.px[i]).map(|i| (i as i32 % a.w, i as i32 / a.w)).collect();
    assert!(!at.is_empty(), "no logo at all");
    let (x0, x1) = (at.iter().map(|p| p.0).min().unwrap(), at.iter().map(|p| p.0).max().unwrap());
    let (y0, y1) = (at.iter().map(|p| p.1).min().unwrap(), at.iter().map(|p| p.1).max().unwrap());
    (x0, y0, x1 - x0 + 1, y1 - y0 + 1)
}

/// On every screen and at both text sizes a console's logo stands inside its case's label with room around it, the same
/// whoever paints it, and nothing else of the case changes.
#[test]
fn a_consoles_logo_stands_inside_the_label_on_every_screen() {
    let _theme = painting();
    let black = logo(Source::Monochrome, 0);
    for screen in SCREENS {
        for (style, letters) in STYLES {
            let _style = font_style::for_this_thread(style, letters);
            on_screen(screen, || {
                for medium in [Medium::Snes, Medium::Gb, Medium::Ps1, Medium::Ps2, Medium::Umd, Medium::N3ds, Medium::GenericCart] {
                    let what = format!("{:?} {style:?} {letters:?} {medium:?}", screen.0);
                    let job = plain(medium, "Never shown");
                    let mut made = Vec::new();
                    for size in [TextSize::Normal, TextSize::Large] {
                        at_size(size, || {
                            let mut text = Text::new();
                            let own = helped(&mut text, &Job::LogoSpine(job.clone(), &black));
                            let Made::Pic(here) = shelf_bake::make(&mut text, &Job::LogoSpine(job.clone(), &black)) else { panic!("no picture") };
                            same(&own, &here, &what);
                            let blank = serial(&mut text, &plain(medium, ""));
                            let (lx, ly, lw, lh) = media::spine_label_rect(medium, 1.0);
                            let (x, y, w, h) = changed(&blank, &own);
                            let (mx, my) = (lw * 9 / 100, lh * 9 / 100);
                            assert!(x >= lx + mx && x + w <= lx + lw - mx && y >= ly + my && y + h <= ly + lh - my, "{what} {size:?}: {:?} in {:?}", (x, y, w, h), (lx, ly, lw, lh));
                            // As large as the label lets it, in one of the two directions.
                            assert!(w + 3 >= lw - 2 * mx - 2 || h + 3 >= lh - 2 * my - 2, "{what} {size:?}: {:?} in {:?}", (w, h), (lw, lh));
                            made.push(own);
                        });
                    }
                    same(&made[0], &made[1], &format!("{what}: a logo doesn't grow with the letters"));
                }
            });
        }
    }
}

/// The ink follows the paper that is printed, not the colour the case asked for: the PlayStation 2's spine is black and
/// the 3DS's white under any cover.
#[test]
fn a_logos_ink_reads_on_the_paper_the_case_is_printed_with() {
    let _theme = painting();
    let mut text = Text::new();
    let mut ink_on = |medium, color, logo: &Logo| {
        let mut job = plain(medium, "");
        job.look = Look { color, ..PRINTED };
        let blank = serial(&mut text, &job);
        let Made::Pic(p) = shelf_bake::make(&mut text, &Job::LogoSpine(job, logo)) else { panic!("no picture") };
        // The middle of the logo's long bar: solid ink.
        let (x, y, w, h) = changed(&blank, &p);
        p.px[((y + h * 2 / 3) * p.w + x + w / 5) as usize] & 0xff_ffff
    };
    let black = logo(Source::Monochrome, 0);
    let (light, dark) = (0xf2eee6, 0x1a1714);
    assert_eq!(ink_on(Medium::Ps2, 0xf0f0f0, &black), light, "black paper under a white cover");
    assert_eq!(ink_on(Medium::N3ds, 0x101010, &black), dark, "white paper under a black cover");
    // The Nintendo DS's grey: a middle tone the titles print light on, the logo reads better dark.
    assert_eq!(ink_on(Medium::Ds, 0x84888d, &black), dark);
    // The same case repainted in another colour.
    assert_eq!(ink_on(Medium::Snes, 0x202040, &black), light);
    assert_eq!(ink_on(Medium::Snes, 0xe0d8c8, &black), dark);
    // A coloured one keeps its colour where it reads and takes the ink where it would melt away.
    let yellow = logo(Source::Wheel, 0xffcc00);
    assert_eq!(ink_on(Medium::Ps2, 0x202020, &yellow), 0xffcc00);
    assert_eq!(ink_on(Medium::N3ds, 0x202020, &yellow), dark);
}

/// A logo with nothing in it leaves the case its printed name; the stickers and the film lie over a logo as over a title.
#[test]
fn an_empty_logo_keeps_the_title_and_the_case_keeps_its_dress() {
    let _theme = painting();
    let mut text = Text::new();
    let nothing = Logo { source: Source::Monochrome, pic: Pic::new(600, 300, 0) };
    let job = dressed(Medium::Snes, "SNES");
    let own = serial(&mut text, &job);
    same(&helped(&mut text, &Job::LogoSpine(job.clone(), &nothing)), &own, "an empty logo");
    let black = logo(Source::Monochrome, 0);
    let mut bare = job.clone();
    bare.dress = plain(Medium::Snes, "").dress;
    let (worn, plain) = (helped(&mut text, &Job::LogoSpine(job, &black)), helped(&mut text, &Job::LogoSpine(bare, &black)));
    let (_, label_y, _, _) = media::spine_label_rect(Medium::Snes, 1.0);
    let (_, y, _, _) = changed(&plain, &worn);
    assert!(y < label_y, "the sticker sits above the logo");
}

#[test]
fn few_pictures_start_no_thread_and_a_whole_shelf_does() {
    let _theme = painting();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let spine = |i: usize| Job::Spine(plain(Medium::Snes, &format!("Game {i}")));
    assert_eq!(shelf_bake::helpers(&[]), 0);
    assert_eq!(shelf_bake::helpers(&[spine(0), spine(1)]), 0, "a step along the shelf");
    assert_eq!(shelf_bake::helpers(&[Job::Wall { w: 1200, inner: 300, seed: 1, light: Light::NEUTRAL }]), 0, "one picture can't be shared");
    let mut first: Vec<Job> = (0..20).map(spine).collect();
    first.push(Job::Wall { w: 1200, inner: 300, seed: 1, light: Light::NEUTRAL });
    let n = shelf_bake::helpers(&first);
    if cores == 1 {
        assert_eq!(n, 0);
    } else {
        assert!((1..=3).contains(&n) && n < cores, "{n} helpers on {cores} cores");
    }
}

/// The Shelf look's Home as the program paints it (`--snapshot`), with consoles' logos among the artwork.
mod on_the_shelf {
    use super::{test_clock, Root, FIXTURE_NOW, ROOT};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    include!("common/shelf_library.rs");

    type Shot = (i32, i32, Vec<u8>);

    /// Two bars lying one over the other, black on clear, as ScreenScraper's one-colour logos are.
    fn logo(file: &Path) {
        let (w, h) = (600u32, 200u32);
        let bar = |x: u32, y: u32| (20..580).contains(&x) && ((30..80).contains(&y) || (120..170).contains(&y));
        let px: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [0, 0, 0, if bar(x, y) { 255 } else { 0 }])).collect();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(std::fs::File::create(file).unwrap(), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }

    /// Home with the Super Nintendo selected, `more` done to the data folder first.
    fn home(tmp: &Path, stub: &Option<Stub>, name: &str, size: &str, more: &dyn Fn(&Path)) -> Shot {
        let lib = library(&tmp.join(name), None);
        more(&lib.join("data"));
        let png = tmp.join(format!("{name}.png"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(s) = stub {
            cmd.env("WAYLAND_DISPLAY", &s.1);
        }
        let out = cmd
            .args(["--snapshot", "shelf:snes:shelf", png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_TEXT_SIZE", "large")
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
            .env("POCKETUI_DATA", lib.join("data"))
            .output()
            .expect("run pocket-ui");
        assert!(out.status.success() && png.exists(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        if let Some(dir) = std::env::var_os("POCKETUI_SHOTS_OUT") {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(&png, Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
        let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        (info.width as i32, info.height as i32, buf)
    }

    /// The columns in which two pictures differ, joined over the gaps inside one logo: (from, to).
    fn differing(a: &Shot, b: &Shot) -> Vec<(i32, i32)> {
        assert_eq!((a.0, a.1), (b.0, b.1));
        let mut out: Vec<(i32, i32)> = Vec::new();
        for x in 0..a.0 {
            let at = |y: i32| ((y * a.0 + x) * 3) as usize;
            if (0..a.1).any(|y| a.2[at(y)..at(y) + 3] != b.2[at(y)..at(y) + 3]) {
                match out.last_mut().filter(|l| x - l.1 <= a.0 / 40) {
                    Some(last) => last.1 = x,
                    None => out.push((x, x)),
                }
            }
        }
        out
    }

    /// A console with a logo stands on the shelf with it in place of its printed name, whether the player put it there or
    /// ScreenScraper sent it; the consoles without one keep their names, and with Real spines Off ScreenScraper's is not
    /// shown while the player's own is.
    #[test]
    fn a_console_with_a_logo_shows_it_on_its_spine() {
        let guard = tempfile::tempdir().unwrap();
        let tmp = guard.path();
        let stub = wayland(tmp);
        let own = |data: &Path| logo(&data.join("system-spines/gba.png"));
        let sent = |data: &Path| {
            let file = data.join("system-spines/cache/gba.png");
            logo(&file);
            let sum = pocket_ui::fsutil::sha256_hex(&std::fs::read(&file).unwrap());
            std::fs::create_dir_all(data.join("screenscraper")).unwrap();
            std::fs::write(data.join("screenscraper/system-spines.tsv"), format!("gba\tlogo-monochrome\twor\t{sum}\n")).unwrap();
        };
        let spines_off = |data: &Path| {
            let file = data.join("settings.json");
            let mut settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            settings["screenscraper_no_spines"] = serde_json::json!(true);
            std::fs::write(&file, settings.to_string()).unwrap();
        };
        for size in ["640x480", "720x720", "1024x768", "1920x1080"] {
            let shot = |name: &str, more: &dyn Fn(&Path)| home(tmp, &stub, &format!("{name}-{size}"), size, more);
            let names = shot("names", &|_| {});
            let mine = shot("own", &own);
            let spines = differing(&names, &mine);
            assert_eq!(spines.len(), 1, "{size}: the Game Boy Advance's spine alone changes: {spines:?}");
            assert!((8..names.0 / 6).contains(&(spines[0].1 - spines[0].0)), "{size}: {spines:?}");
            if size == "640x480" {
                assert!(shot("sent", &sent) == mine, "ScreenScraper's shows as the player's own does");
                assert!(shot("sent-off", &|d| (sent(d), spines_off(d)).0) == names, "Real spines Off: the printed names");
                assert!(shot("own-off", &|d| (own(d), spines_off(d)).0) == mine, "the player's own stays");
            }
        }
    }
}
