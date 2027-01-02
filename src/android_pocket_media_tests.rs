//! Android's Pocket Media player on a host: its page (`android/handheld/media_page.rs`) painted on the screens people own, and
//! pressed and tapped as its Activity does it.
#![allow(dead_code)]
#[path = "../android/handheld/media_page.rs"]
mod media_page;

use media_page::{audio, painted, text, About, Model, Op, Painted, NOTHING};
use pocket_ui::font_style::{self, FontStyle, RetroLetters};
use pocket_ui::pad::Button;
use pocket_ui::pocket_media::desk::{self, Phase};
use pocket_ui::pocket_media::identity::{Kind, Media};
use pocket_ui::pocket_media::srt::Srt;
use pocket_ui::scaled_layout::ScaledFrame;
use pocket_ui::text::Text;
use pocket_ui::type_scale::{self, TextSize};

const SCREENS: [(u32, u32); 7] = [(640, 480), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)];

/// The `index`th of `count` titles, as the library hands it over.
fn about(kind: Kind, index: usize, count: usize) -> About {
    let rel = format!("Trains/{index}");
    let media = Media { kind, root: "card".into(), rel, size: 1000, mtime: 0, mark: String::new() };
    About { media, offset: 0, name: format!("Part {index}"), count, index, series: None, audio: String::new(), sub: String::new(), look: String::new(), resume: false }
}

/// A title that plays, stopped at 4.2 s, with three sounds (the second is on) and two subtitles of its own.
fn playing(kind: Kind, count: usize) -> Model {
    let mut m = Model::new();
    m.take(1, about(kind, 0, count));
    if kind == Kind::Video {
        m.tracks("a\t1\ten\na\t2\tde\na\t3\tfr\nt\t4\ten\nt\t5\tde", 2);
    }
    stopped(&mut m);
    m
}

fn stopped(m: &mut Model) {
    (m.state.phase, m.state.pos_us, m.state.dur_us) = (Phase::Paused, 4_200_000, Some(60_000_000));
}

/// The page as the drawing thread paints it; what a finger finds is told to the model.
fn paint(m: &mut Model, text: &mut Text, view: (u32, u32)) {
    paint_at(m, text, view, desk::now_ms());
}

fn paint_at(m: &mut Model, text: &mut Text, view: (u32, u32), ms: u64) {
    let now = m.view(ms, desk::now_ns(), true);
    let mut pixels = vec![0; (view.0 * view.1) as usize];
    let Painted { hits, bar, .. } = painted(&mut ScaledFrame::default(), &mut pixels, text, &now, view);
    (m.hits, m.bar) = (hits, bar);
}

/// A finger on the key `b` in the bar at the bottom, down and up.
fn tap(m: &mut Model, b: Button) -> Op {
    tap_at(m, b, desk::now_ms())
}

fn tap_at(m: &mut Model, b: Button, ms: u64) -> Op {
    let area = m.hits.iter().find(|h| h.1 == b).unwrap_or_else(|| panic!("no place to tap for {b:?}: {:?}", m.hits)).0;
    let (x, y) = ((area.x + area.w / 2) as f32, (area.y + area.h / 2) as f32);
    assert_eq!(m.touch_at(0, 0, x, y, ms).0, NOTHING, "nothing before the finger is up");
    m.touch_at(2, 0, x, y, ms).0
}

fn value(m: &Model, row: &str) -> String {
    m.rows().into_iter().find(|r| r.0 == row).unwrap_or_else(|| panic!("no row {row}")).1
}

/// The X menu's "< >" is two places for a finger: the left one goes back, the right one goes on, on every row and every screen.
#[test]
fn both_halves_of_change_change_the_row_when_tapped() {
    let mut letters = Text::new();
    for view in SCREENS {
        let mut m = playing(Kind::Video, 1);
        m.key(Button::North, false);
        paint(&mut m, &mut letters, view);
        let place = |b| m.hits.iter().find(|h| h.1 == b).map(|h| h.0);
        if let (Some(l), Some(r)) = (place(Button::Left), place(Button::Right)) {
            assert!(l.w > 0 && r.w > 0 && l.x + l.w <= r.x, "{view:?}: two places side by side, {l:?} and {r:?}");
        }
        // Sound, the second of three: the player is asked for the one before and the one after.
        assert_eq!((tap(&mut m, Button::Left), tap(&mut m, Button::Right)), (audio(1), audio(3)), "{view:?}");
        // Subtitles: off, English, German.
        m.key(Button::Down, false);
        assert_eq!(value(&m, "Subtitles"), "Off");
        assert_eq!((tap(&mut m, Button::Right), value(&m, "Subtitles")), (text(Some(4)), "EN".into()), "{view:?}");
        assert_eq!((tap(&mut m, Button::Left), value(&m, "Subtitles")), (text(None), "Off".into()), "{view:?}");

        let mut m = playing(Kind::Music, 5);
        m.key(Button::North, false);
        m.key(Button::Down, false);
        paint(&mut m, &mut letters, view);
        let mut seen = vec![value(&m, "Repeat")];
        for b in [Button::Right, Button::Right, Button::Left] {
            tap(&mut m, b);
            seen.push(value(&m, "Repeat"));
        }
        assert_eq!(seen, ["Off", "All", "This song", "All"], "{view:?}");
    }
}

/// The X menu stays over a film that plays, however long nobody touches it and with the bar put away by START. What is seen
/// there answers the first tap.
#[test]
fn the_menu_over_a_running_film_answers_the_first_tap() {
    let mut letters = Text::new();
    for view in SCREENS {
        for start in [false, true] {
            for (b, asked, says) in [(Button::Left, Some(4), "EN"), (Button::Right, None, "Off")] {
                let mut m = playing(Kind::Video, 1);
                m.state.phase = Phase::Playing;
                if start {
                    m.key(Button::Start, false);
                    assert!(!m.view(desk::now_ms(), desk::now_ns(), true).shown, "START puts the bar away");
                }
                // Subtitles: off, English, German. German is on.
                m.key(Button::North, false);
                m.key(Button::Down, false);
                m.key(Button::Left, false);
                assert_eq!(value(&m, "Subtitles"), "DE");
                // Behind START there is no need to wait: the bar is gone at once.
                let ms = desk::now_ms() + if start { 0 } else { desk::SHOWN_MS + 1000 };
                paint_at(&mut m, &mut letters, view, ms);
                assert_eq!((tap_at(&mut m, b, ms), value(&m, "Subtitles")), (text(asked), says.into()), "{view:?}, START {start}, {b:?}");
            }
        }
    }
}

/// Where the bar has no room for all keys, Play, Back and the way to the menu are the ones that stay.
#[test]
fn play_back_and_more_stay_in_the_bar() {
    let mut missing = Vec::new();
    // The narrow and the low ones: every other screen has more room.
    for view in [(640, 480), (720, 720), (1024, 768), (1280, 720)] {
        for (style, retro) in [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)] {
            let _style = font_style::for_this_thread(style, retro);
            let mut letters = Text::new();
            for size in [TextSize::Normal, TextSize::Large] {
                type_scale::set(size);
                for lang in pocket_ui::i18n::Lang::ALL {
                    let _lang = pocket_ui::i18n::for_this_thread(lang);
                    for (kind, count) in [(Kind::Video, 3), (Kind::Music, 3)] {
                        let mut m = playing(kind, count);
                        paint(&mut m, &mut letters, view);
                        if ![Button::East, Button::South, Button::North].iter().all(|b| m.hits.iter().any(|h| h.1 == *b)) {
                            missing.push(format!("{view:?} {style:?} {retro:?} {size:?} {lang:?} {kind:?}: {:?}", m.hits.iter().map(|h| h.1).collect::<Vec<_>>()));
                        }
                    }
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

/// Subtitles moved to fit one episode are where their file says in the next one.
#[test]
fn the_next_episode_starts_with_its_subtitles_on_time() {
    let words = || Srt::read(&b"1\n00:00:04,000 --> 00:00:05,000\nAll aboard\n"[..]).unwrap();
    let mut m = playing(Kind::Video, 2);
    m.beside(1, words());
    assert_eq!(m.words(0), "All aboard");
    m.key(Button::North, false);
    m.key(Button::Down, false);
    m.key(Button::Down, false);
    for _ in 0..3 {
        m.key(Button::Right, false);
    }
    assert_eq!((value(&m, "Subtitle timing"), m.words(0)), ("+1.5 s".into(), String::new()), "later now");
    m.take(2, about(Kind::Video, 1, 2));
    m.tracks("a\t1\ten", 1);
    m.beside(2, words());
    stopped(&mut m);
    assert_eq!((value(&m, "Subtitle timing"), m.words(0)), ("+0.0 s".into(), "All aboard".into()));
}
