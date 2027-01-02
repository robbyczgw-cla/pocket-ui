//! The pictures on the feature cards (`features`): each feature's own screen, or the part that shows it, painted at
//! the screen's size (1240 x 1080) with the shelf's parts and tokens and made-up data, then scaled down by the cards.
//! The real data models are used where they exist (Pixel Path's report and grades, the screen frames, the game card,
//! Curator's facets, the pages' row names), so a preview can't show something the feature doesn't do.
//! Nothing here reads a file or the network; a preview costs a few milliseconds and is painted only when its card is
//! shown. Games are called "Sample game", as on the look step (`look_sample`).
//!
//! What sits over a game (the pause menu and its pages) stays dark in both appearances, as it does on the device.

use crate::bezel;
use crate::game_card::{self, Card, CardData, CuratorRow, RowKind, Summary};
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::library_meta::Status;
use crate::palette::{self, *};
use crate::pixel_path::{self, Grade};
use crate::setup::hints;
use crate::text::{Face, Text};

const W: i32 = 1240;
const H: i32 = 1080;

thread_local! {
    static SHOWN_W: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// Paints previews for a picture `w` pixels wide (the update tour's small ones beside a row): a preview whose words must
/// stay readable there paints them larger (`readable`). Outside it, the cards' usual size.
pub fn shown_at<R>(w: i32, paint: impl FnOnce() -> R) -> R {
    // Set back when the paint ends, also by a panic.
    struct Was(i32);
    impl Drop for Was {
        fn drop(&mut self) {
            SHOWN_W.with(|s| s.set(self.0));
        }
    }
    let _was = Was(SHOWN_W.with(|s| s.replace(w)));
    paint()
}

/// `px` on the 1240-wide canvas, grown so that the picture `shown_at` names shows it at least at the design's smallest
/// size, 21 px (RG556 QA 06.12.2026: the Trophies picture's words were about 9 px beside the tour's row).
pub fn readable(px: u32) -> u32 {
    let w = SHOWN_W.with(|s| s.get());
    if w <= 0 || w >= W {
        return px;
    }
    px.max(((21 * W + w - 1) / w) as u32)
}

fn stripe(system: &str) -> u32 {
    bezel::system_colour(system)
}

/// The top line of a page: where it is, left; the battery, right (as on Curator's pages).
fn page_top(c: &mut Canvas, text: &mut Text, place: &str) {
    text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, place);
    text.draw_right(c, Face::Body, 28, c.w - MARGIN, 72, pal().dust, "82%");
}

fn heading(c: &mut Canvas, text: &mut Text, title: &str, sub: &str) {
    let title = text.fit(Face::Title, 67, title, c.w - 2 * MARGIN);
    text.draw(c, Face::Title, 67, MARGIN, 160, pal().chalk, &title);
    text.draw(c, Face::Body, 28, MARGIN, 208, pal().dust, sub);
}

/// A made-up game picture, `w` x `h` console pixels: sky, sun, hills, a row of blocks, a small figure. Pixel art in
/// plain shapes, no game's.
pub fn sample_scene(w: u32, h: u32) -> Image {
    let mut px = vec![0u32; (w * h) as usize];
    let mut c = Canvas::new(&mut px, w, h);
    let (w, h) = (w as i32, h as i32);
    // Sky in four bands, lighter towards the horizon.
    let sky = [0x2b3f8c, 0x3d5bb0, 0x5a7fd0, 0x86a8e6];
    for (i, col) in sky.iter().enumerate() {
        c.rect(0, i as i32 * h / 8, w, h / 8 + 1, *col);
    }
    c.rect(0, h / 2, w, h / 2, sky[3]);
    c.disc(w * 3 / 4, h / 5, h / 12, 0xf4d27a);
    // Two rows of hills.
    for (k, (col, base, amp)) in [(0x4e8a5a, h * 62 / 100, h / 9), (0x3b6e46, h * 72 / 100, h / 12)].iter().enumerate() {
        for x in 0..w {
            let t = (x as f32 / w as f32 * std::f32::consts::TAU * (1.5 + k as f32)).sin();
            let top = base - (t.abs() * *amp as f32) as i32;
            c.rect(x, top, 1, h - top, *col);
        }
    }
    // The ground: blocks with a lighter top edge.
    let g = h * 82 / 100;
    let s = (h / 14).max(4);
    let mut x = 0;
    while x < w {
        c.rect(x, g, s, h - g, 0x9a6b3f);
        c.rect(x, g, s, 2, 0xc8935a);
        // (Canvas::rect wants x inside the canvas.)
        if x + s - 1 < w {
            c.rect(x + s - 1, g, 1, h - g, 0x7a522e);
        }
        x += s;
    }
    // Floating blocks and a small figure.
    for i in 0..3 {
        let bx = w / 3 + i * s;
        c.rect(bx, g - 4 * s, s - 1, s - 1, 0xd8a040);
        c.rect(bx + s / 3, g - 4 * s + s / 3, s / 3, s / 3, 0x8a5a20);
    }
    let (fx, fy) = (w / 5, g - s * 2);
    c.rect(fx, fy, s, s, 0xe8e2d0);
    c.rect(fx + s / 4, fy + s / 4, s / 5, s / 5, 0x202020);
    c.rect(fx - s / 4, fy + s, s + s / 2, s, 0xc0402e);
    Image { w: w as u32, h: h as u32, px }
}

/// The scene at a whole-number scale in the middle of the screen, as Integer scaling shows it; (x, y, w, h).
fn scene_on_screen(c: &mut Canvas, (sw, sh): (u32, u32)) -> (i32, i32, i32, i32) {
    let scale = (W / sw as i32).min(H / sh as i32).max(1);
    let (gw, gh) = (sw as i32 * scale, sh as i32 * scale);
    let (gx, gy) = ((W - gw) / 2, (H - gh) / 2);
    blit_nearest(c, &sample_scene(sw, sh), gx, gy, scale);
    (gx, gy, gw, gh)
}

/// A made-up game picture of `w` x `h`, as pocket-core's `shot` would give it (the sample scene of the cards at a whole
/// number scale) and where the game is in it: for the snapshots of the pause menu's Zoom, which has no game behind it.
pub fn game_shot(w: u32, h: u32) -> (Image, (u32, u32, u32, u32)) {
    let mut px = vec![0u32; (W * H) as usize];
    let rect = {
        let mut c = Canvas::new(&mut px, W as u32, H as u32);
        c.clear(VOID);
        scene_on_screen(&mut c, (240, 160))
    };
    let (sx, sy) = (w as f32 / W as f32, h as f32 / H as f32);
    let rect = ((rect.0 as f32 * sx) as u32, (rect.1 as f32 * sy) as u32, (rect.2 as f32 * sx) as u32, (rect.3 as f32 * sy) as u32);
    (Image { w: W as u32, h: H as u32, px }.resized(w as i32, h as i32), rect)
}

fn blit_nearest(c: &mut Canvas, img: &Image, x: i32, y: i32, scale: i32) {
    for sy in 0..img.h as i32 {
        for sx in 0..img.w as i32 {
            c.rect(x + sx * scale, y + sy * scale, scale, scale, img.px[(sy * img.w as i32 + sx) as usize]);
        }
    }
}

/// A list in the style of Settings (and the pause menu): a title, rows of name and value, the selected one on paper;
/// `values` right-aligned, their marks drawn (`kit::row_value`).
fn list_page(c: &mut Canvas, text: &mut Text, title: &str, rows: &[(&str, String)], sel: usize, top: i32) {
    let (pad, row, font) = (30, 66, 36u32);
    // The status pill, top right.
    let status = "12:34   82%";
    let sw = text.width(Face::Body, 30, status) + 48;
    c.round_rect(c.w - pad - sw, pad, sw, 90, 45, pal().pill);
    text.draw(c, Face::Body, 30, c.w - pad - sw + 24, pad + 56, pal().soft, status);
    text.draw(c, Face::Title, 50, pad + 36, pad + 58, pal().chalk, title);
    let right = c.w - pad;
    for (i, (name, value)) in rows.iter().enumerate() {
        let y = top + i as i32 * row;
        let base = y + row / 2 + font as i32 * 7 / 20;
        let selected = i == sel;
        if selected {
            crate::kit::selection(c, pad, y, right - pad, row);
        }
        text.draw(c, Face::Body, font, pad + 36, base, if selected { pal().ink } else { pal().text }, name);
        crate::kit::row_value(c, text, font, right - 36, base, value, selected);
    }
}

/// The paper label of a game on the shelf: title, meta line, the system's stripe.
fn label(c: &mut Canvas, text: &mut Text, y: i32, title: &str, meta: &str, system: &str) {
    let w = c.w - 2 * MARGIN;
    c.rect(MARGIN, y, w, 200, pal().label);
    game_card::lift_shadow(c, MARGIN, y + 200, w, pal().t);
    c.rect(MARGIN, y, STRIPE, 200, stripe(system));
    text.draw(c, Face::Title, 67, MARGIN + 40, y + 100, pal().ink, title);
    text.draw(c, Face::Body, 28, MARGIN + 40, y + 152, pal().label_dust, meta);
}

/// A spine on the shelf: name left, a short note right.
fn spine(c: &mut Canvas, text: &mut Text, y: i32, name: &str, note: &str, system: &str) {
    let w = c.w - 2 * MARGIN;
    c.rect(MARGIN, y, w, 72, pal().spine);
    c.rect(MARGIN, y, STRIPE, 72, stripe(system));
    text.draw(c, Face::Title, 37, MARGIN + 40, y + 49, pal().chalk, name);
    text.draw_right(c, Face::Body, 28, MARGIN + w - 28, y + 47, pal().dust, note);
}

// ---- the news of 1.1 ------------------------------------------------------------------------------------------

/// The Night Express room as it stands behind the shelf: the train window, the table under it, the suitcase and the
/// station clock at a fixed time.
pub fn night_express(c: &mut Canvas, _text: &mut Text) {
    use crate::cabinet_art::blit;
    use crate::era_room::{self, night_express as express, Era};
    let day = pal().is_light();
    let Some(spec) = era_room::spec(Era::NightExpress, day) else {
        c.clear(pal().void);
        return;
    };
    let board = H * 82 / 100;
    blit(c, &era_room::wall(spec, c.w, c.h, board, None, None, express::BLOCK), 0, 0, 256, (0, c.h));
    blit(c, &express::table(c.w, c.h - board, day), 0, board, 256, (0, c.h));
    let [bag, clock] = express::Luggage::default().pieces(day, Some("10:08"));
    blit(c, &bag, 12 * express::BLOCK, c.h - bag.h - 8 * express::BLOCK, 256, (0, c.h));
    blit(c, &clock, c.w - clock.w - 16 * express::BLOCK, board - clock.h, 256, (0, c.h));
}

/// Pocket Media playing a film: its picture, the name, the bar and the times.
pub fn pocket_media(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        c.clear(pal().void);
        text.draw(c, Face::Title, 67, MARGIN, 130, pal().chalk, "Pocket Media");
        let scene = sample_scene(280, 160);
        blit_nearest(c, &scene, (W - 4 * 280) / 2, 180, 4);
        let (x, y, w) = (60, 930, W - 120);
        text.draw(c, Face::Title, 50, x, y - 30, pal().chalk, "Sample film");
        crate::retro::pill(c, x, y, w, 20, 10, pal().keycap);
        crate::retro::pill(c, x, y, w * 2 / 5, 20, 10, pal().label);
        text.draw(c, Face::Body, 44, x, y + 80, pal().chalk, "18:42");
        text.draw_right(c, Face::Body, 44, x + w, y + 80, pal().dust, "46:10");
    });
}

/// A page of the pause menu over a made-up game, its words large: a heading and a few rows, the one the card is about
/// selected.
fn pause_panel(c: &mut Canvas, text: &mut Text, title: &str, rows: &[(&str, &str)], sel: usize) {
    palette::scoped(0, || {
        blit_nearest(c, &sample_scene(310, 270), 0, 0, 4);
        c.darken_rect(0, 0, W, H, 150);
        let (x, w, row, font) = (60, W - 120, 124, 52u32);
        let h = 190 + rows.len() as i32 * row + 40;
        let y = (H - h) / 2;
        c.round_rect(x, y, w, h, 32, pal().void);
        let title = text.fit(Face::Title, 72, title, w - 120);
        text.draw(c, Face::Title, 72, x + 60, y + 120, pal().chalk, &title);
        for (i, (name, value)) in rows.iter().enumerate() {
            let ry = y + 180 + i as i32 * row;
            let base = ry + row / 2 + crate::type_scale::mid(font);
            let on = i == sel;
            if on {
                crate::kit::selection(c, x + 24, ry, w - 48, row);
            }
            text.draw(c, Face::Body, font, x + 60, base, if on { pal().ink } else { pal().text }, name);
            crate::kit::row_value(c, text, font, x + w - 60, base, value, on);
        }
    });
}

/// Pause menu › Options › Cheats of a Saturn game.
pub fn saturn_cheats(c: &mut Canvas, text: &mut Text) {
    pause_panel(c, text, "Cheats", &[("Infinite lives", "On"), ("Stage select", "Off"), ("All off", "")], 0);
}

/// Pause menu › Options with Restart game selected.
pub fn restart_game(c: &mut Canvas, text: &mut Text) {
    use crate::pause_options::Entry;
    let rows = [(Entry::Picture.label(), ">"), (Entry::Controls.label(), ">"), (Entry::Restore.label(), ""), (Entry::RestartGame.label(), "")];
    pause_panel(c, text, "Options", &rows, 3);
}

/// Pause menu › Options › Speed, rumble, fan with the fast-forward and rewind buttons.
pub fn fast_forward(c: &mut Canvas, text: &mut Text) {
    use crate::pause_options::Entry;
    let rows = [(Entry::FastForwardButton.label(), "R2"), (Entry::FastForwardMode.label(), "Hold"), (Entry::Rewind.label(), "On"), (Entry::RewindButton.label(), "L2")];
    pause_panel(c, text, "Speed, rumble, fan", &rows, 0);
}

/// A cover as it was, dimmed, beside the same cover as it is now: the covers that grew.
pub fn bigger_covers(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let art = sample_scene(130, 170);
    let floor = 950;
    for (x, k, old) in [(65, 3, true), (525, 5, false)] {
        let (w, h) = (130 * k, 170 * k);
        let y = floor - h;
        c.rect(x - 10, y - 10, w + 20, h + 20, if old { pal().spine } else { pal().label });
        blit_nearest(c, &art, x, y, k);
        if old {
            c.darken_rect(x, y, w, h, 140);
        }
    }
    let name = "Sample game";
    let tw = text.width(Face::Title, 67, name);
    text.draw(c, Face::Title, 67, 525 + (130 * 5 - tw) / 2, 1040, pal().chalk, name);
}

// ---- Curator --------------------------------------------------------------------------------------------------

pub fn lens(c: &mut Canvas, text: &mut Text) {
    use crate::curator::Facet;
    c.clear(pal().void);
    page_top(c, text, "Curator");
    text.draw(c, Face::Title, 67, MARGIN, 160, pal().chalk, "Lens");
    text.draw_right(c, Face::Title, 50, c.w - MARGIN, 160, pal().chalk, "12 games");
    text.draw(c, Face::Body, 28, MARGIN, 208, pal().dust, "Game Boy Advance, Short sessions");
    let (top, row, gap) = (246, 64, 8);
    let (lx, lw) = (MARGIN, 360);
    let rx = lx + lw + 28;
    let rw = c.w - MARGIN - rx;
    let facets = [
        Facet::System,
        Facet::SubGenre,
        Facet::Players,
        Facet::Session,
        Facet::Pace,
        Facet::Mood,
        Facet::Era,
        Facet::Stickers,
        Facet::Favourites,
        Facet::Status,
    ];
    for (k, f) in facets.iter().enumerate() {
        let y = top + k as i32 * (row + gap);
        let picks = [1, 0, 0, 1].get(k).copied().unwrap_or(0);
        let (fg, dim) = crate::features::row_back(c, (lx, y, lw, row), if picks > 0 { pal().chalk } else { pal().dust }, false);
        if k == 0 {
            // The facet whose values are open: a brighter spine.
            c.rect(lx + STRIPE, y, lw - STRIPE, row, mix(pal().spine, pal().label, 40));
            c.rect(lx, y, STRIPE, row, pal().chalk);
        }
        text.draw(c, Face::Title, 37, lx + STRIPE + 24, y + row / 2 + 13, fg, f.label());
        if picks > 0 {
            text.draw_right(c, Face::Body, 28, lx + lw - 24, y + row / 2 + 10, dim, &picks.to_string());
        }
    }
    let values = [
        ("gba", "Game Boy Advance", 12, true),
        ("snes", "Super Nintendo", 9, false),
        ("megadrive", "Mega Drive", 7, false),
        ("gb", "Game Boy", 4, false),
        ("nes", "NES", 3, false),
        ("psx", "PlayStation", 2, false),
    ];
    for (k, (sys, name, n, picked)) in values.iter().enumerate() {
        let y = top + k as i32 * (row + gap);
        let (fg, dim) = crate::features::row_back(c, (rx, y, rw, row), stripe(sys), k == 1);
        let mark = if *picked { Status::Completed } else { Status::NotStarted };
        game_card::paint_mark(c, rx + STRIPE + 30, y + row / 2, mark, if *picked { fg } else { dim });
        text.draw(c, Face::Title, 37, rx + STRIPE + 60, y + row / 2 + 13, fg, name);
        text.draw_right(c, Face::Body, 28, rx + rw - 24, y + row / 2 + 10, dim, &n.to_string());
    }
    hints(c, text, &[("A", "Pick"), ("START", "Show"), ("X", "Save"), ("Y", "Clear"), ("B", "Back")]);
}

/// Curator's Echoes page for a sample game; `elsewhere`: with the names of games not on this device under it.
fn echoes_page(c: &mut Canvas, text: &mut Text, elsewhere: bool) {
    c.clear(pal().void);
    page_top(c, text, "Similar games");
    heading(c, text, "More like Sample game", "4 games you own, the closest first");
    let rows = [
        ("Sample game 2", "gba", "GBA · arcade racer, fast"),
        ("Sample game 3", "snes", "SNES · same series · same era"),
        ("Sample game 4", "megadrive", "Mega Drive · like Sample game, which you finished"),
        ("Sample game 5", "gbc", "GBC · short sessions, calm"),
    ];
    let (top, row, gap) = (246, 124, 10);
    let w = c.w - 2 * MARGIN;
    let shown = if elsewhere { 3 } else { 4 };
    let mut y = top;
    for (k, (name, sys, meta)) in rows.iter().take(shown).enumerate() {
        let selected = k == 0;
        let (fg, dim) = crate::features::row_back(c, (MARGIN, y, w, row), stripe(sys), selected);
        let tx = MARGIN + STRIPE + 24;
        let bg = if selected { pal().label } else { pal().spine };
        c.round_rect(tx + 12, y + 14, 80, row - 28, 6, mix(stripe(sys), bg, 170));
        text.draw(c, Face::Title, 37, tx + 128, y + 54, fg, name);
        text.draw(c, Face::Body, 28, tx + 128, y + 98, dim, meta);
        y += row + gap;
    }
    if elsewhere {
        y += 20;
        text.draw(c, Face::Body, 21, MARGIN, y + 10, pal().dust, "Not on this device");
        text.draw(c, Face::Body, 28, MARGIN, y + 50, pal().dust, "Sample game 7 · Sample game 8 · Sample game 9");
    }
    hints(c, text, &[("A", "Play"), ("X", "Details"), ("B", "Back")]);
}

pub fn echoes(c: &mut Canvas, text: &mut Text) {
    echoes_page(c, text, false);
}

pub fn echoes_elsewhere(c: &mut Canvas, text: &mut Text) {
    echoes_page(c, text, true);
}

/// Curator → History, a month of made-up play over "Sample game" and friends (`play_history::demo`), painted by the
/// page itself (`history_page`).
pub fn play_history(c: &mut Canvas, text: &mut Text) {
    use crate::play_history::{demo, demo_games, summarise, Period, Plain, Span};
    let today = crate::play_history::day_of(2026, 10, 23);
    let log = demo(&demo_games(), today, 3600);
    let mut page = crate::history_page::HistoryPage::new(Period::of(Span::Month, today), today);
    page.set(summarise(&log, page.period, today, &Plain));
    let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
    crate::history_page::paint_history(c, text, &page, &names, Some(&crate::status_corner::Corner::battery_only("82%")));
    hints(c, text, &page.hints());
}

pub fn versions(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    page_top(c, text, "Versions");
    heading(c, text, "Sample game", "2 versions on this Pocket. The preferred one starts from mixed lists.");
    let rows = [
        (
            "Super Nintendo",
            "snes",
            true,
            ["1994 · Europe", "Runs on pocket-ui's own host", "Saves: 3 slots, played 6 h"],
        ),
        (
            "Game Boy Advance",
            "gba",
            false,
            ["2002 · Europe", "Runs on pocket-ui's own host", "Saves: none yet"],
        ),
    ];
    let (top, row, gap) = (246, 196, 12);
    let w = c.w - 2 * MARGIN;
    for (k, (system, sys, preferred, lines)) in rows.iter().enumerate() {
        let y = top + k as i32 * (row + gap);
        let (fg, dim) = crate::features::row_back(c, (MARGIN, y, w, row), stripe(sys), k == 0);
        let tx = MARGIN + STRIPE + 28;
        if *preferred {
            let side = text.width(Face::Body, 28, "Preferred") + 32;
            text.draw_right(c, Face::Body, 28, MARGIN + w - 28, y + 52, fg, "Preferred");
            game_card::paint_mark(c, MARGIN + w - 28 - side + 8, y + 42, Status::Completed, fg);
        }
        text.draw(c, Face::Title, 37, tx, y + 54, fg, system);
        for (i, line) in lines.iter().enumerate() {
            text.draw(c, Face::Body, 28, tx, y + 98 + i as i32 * 40, if i == 0 { fg } else { dim }, line);
        }
    }
    hints(c, text, &[("A", "Play"), ("Y", "Preferred"), ("B", "Back")]);
}

/// The game card of a sample game with Curator's rows, `focus` on one of them.
fn card(c: &mut Canvas, text: &mut Text, focus: usize) {
    let data = CardData {
        title: "Sample game".into(),
        system: "Game Boy Advance".into(),
        stripe: stripe("gba"),
        matched: true,
        listed_as: None,
        year: Some(2002),
        players: Some("1-2 players".into()),
        facts: vec![("Genre", "Racing".into()), ("Series", "Sample series".into())],
        scores: None,
        sentence: Some("A made-up game, to show what the card holds.".into()),
        summary: Summary::None,
        // Two days ago, six hours in all.
        played: Some((crate::recents::now_secs().saturating_sub(2 * 86_400), 6 * 3600)),
        ever_played: true,
        sessions: 14,
        status: Status::Playing,
        suggestion: None,
        rating: 4,
        note: String::new(),
        more_by: None,
        series: None,
        achievements: None,
        battery: None,
        synced: None,
        port: None,
        port_update: false,
        app_game: false,
        artwork: Vec::new(),
        console_page: false,
        keys: None,
        surprise: None,
        from_gamelist: false,
        from_screenscraper: false,
        patch: None,
        fan_edition: false,
        broken: None,
        cover_note: None,
        favorite: false,
        saves: None,
        continue_at: None,
        hardcore: false,
        progress: None,
        progress_achievements: false,
        case_art: None,
        case_meter: None,
        progress_card: None,
        links: Vec::new(),
        plain: false,
        pick_several: false,
        album: None,
        game_profile: None,
        rows: vec![
            CuratorRow {
                kind: RowKind::Echoes,
                title: "Similar games".into(),
                line: "Sample game 2 · Sample game 3 · Sample game 4".into(),
            },
            CuratorRow {
                kind: RowKind::Versions,
                title: "Versions".into(),
                line: "Super Nintendo · Game Boy Advance".into(),
            },
            CuratorRow {
                kind: RowKind::Stickers,
                title: "Stickers & labels".into(),
                line: "Couch co-op · Short sessions".into(),
            },
        ],
    };
    let mut card = Card::new(data);
    card.focus = Some(focus);
    card.paint(c, text, None, None);
}

pub fn stickers(c: &mut Canvas, text: &mut Text) {
    card(c, text, 2);
}

// ---- Pixel Path, frames, starting ----------------------------------------------------------------------------

/// The game picture dimmed behind a menu, as the pause menu shows it.
fn paused_game(c: &mut Canvas) {
    c.clear(VOID);
    scene_on_screen(c, (240, 160));
    c.shade_rect(0, 0, W, H, VOID, 225);
}

pub fn pixel_path(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        paused_game(c);
        let Some((report, known)) = pixel_path::demo("gba") else { return };
        let path = pixel_path::path(&report, &known);
        let pad = 30;
        text.draw(c, Face::Body, 30, pad + 36, pad + 56, 0xcccccc, "Pixel Path");
        let w = text.width(Face::Body, 30, "Pixel Path");
        c.disc(pad + 36 + w + 38, pad + 46, 8, path.overall.colour());
        text.draw(c, Face::Body, 30, pad + 36 + w + 56, pad + 56, path.overall.colour(), path.overall.name());
        let (top, row) = (pad + 104, 104);
        let right = c.w - pad;
        let (dot_x, name_x, value_x) = (pad + 34, pad + 74, pad + 236);
        for (i, s) in path.stages.iter().enumerate() {
            let y0 = top + i as i32 * row;
            let cy = y0 + 34;
            let colour = s.grade.colour();
            if i == 2 {
                c.round_rect(pad, y0 + 2, right - pad, row - 6, 24, 0x222225);
            }
            if i + 1 < path.stages.len() {
                c.rect(dot_x - 1, cy + 14, 3, row - 28, mix(colour, 0x000000, 150));
            }
            c.disc(dot_x, cy, 10, colour);
            if i == 2 {
                c.ring(dot_x, cy, 17, 2, colour);
            }
            let base = cy + 11;
            text.draw(c, Face::Body, 28, name_x, base, 0xaaa79f, s.kind.name());
            let gw = text.width(Face::Body, 24, s.grade.name());
            if s.grade != Grade::Unknown {
                text.draw_right(c, Face::Body, 24, right - 36, base - 2, colour, s.grade.name());
            }
            let value = text.fit(Face::Body, 32, &s.value, right - 36 - gw - 30 - value_x);
            text.draw(c, Face::Body, 32, value_x, base, 0xffffff, &value);
            if !s.line.is_empty() {
                let line = text.fit(Face::Body, 24, &s.line, right - 36 - value_x);
                text.draw(c, Face::Body, 24, value_x, base + 38, 0x9a978f, &line);
            }
        }
        let base = c.h - pad - 45 + 8;
        let mut lx = pad + 36;
        for g in Grade::SCALE {
            c.disc(lx + 7, base - 8, 7, g.colour());
            lx += 22 + text.draw(c, Face::Body, 24, lx + 22, base, 0xaaa79f, g.name()) + 30;
        }
    });
}

pub fn frames(c: &mut Canvas, _text: &mut Text) {
    // A home console at Integer scaling, as Auto frames it on Every console: the monitor surround. Drawn at half the
    // screen's size (the frames are drawn in code at any size) and doubled, which the card's scaling hides.
    let (vw, vh) = (W as u32 / 2, H as u32 / 2);
    let (sw, sh) = (256u32, 224u32);
    let scale = 2u32;
    let game = crate::video::Rect {
        x: (vw - sw * scale) / 2,
        y: (vh - sh * scale) / 2,
        w: sw * scale,
        h: sh * scale,
    };
    let pic = sample_scene(sw, sh);
    let frame = bezel::generate(bezel::style_for("snes"), vw, vh, game, scale as f32);
    let rgba = bezel::compose(vw, vh, game, frame.as_ref(), sw, sh, &pic.px);
    let half = Image {
        w: vw,
        h: vh,
        px: rgba.chunks_exact(4).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect(),
    };
    c.blit_scaled(&half, 0, 0, W, H);
}

pub fn last_game(c: &mut Canvas, text: &mut Text) {
    // The shelf on the left fades into the game's last picture on the right, as the start does.
    c.clear(pal().void);
    text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, "Home");
    label(c, text, 150, "Sample game", "Game Boy Advance · Continue", "gba");
    spine(c, text, 386, "Game Boy Advance", "12", "gba");
    spine(c, text, 470, "Super Nintendo", "9", "snes");
    spine(c, text, 554, "Mega Drive", "7", "megadrive");
    let mut game = vec![0u32; (W * H) as usize];
    let mut g = Canvas::new(&mut game, W as u32, H as u32);
    g.clear(VOID);
    scene_on_screen(&mut g, (240, 160));
    let (from, to) = (W * 30 / 100, W * 75 / 100);
    // Each screen pixel mixed with the game by its own design pixels' columns (one at `n` = 1, as it always was; painted
    // natively the mean of the four, over the screen pixel the page left there).
    let t = |x: i32| (((x - from) * 255) / (to - from)).clamp(0, 255) as u32;
    let (n, stride, cw, ch) = (c.n(), c.stride(), c.w, c.h);
    let g = |x: i32, y: i32| game[(y.min(ch - 1).min(H - 1) * W + x.min(cw - 1).min(W - 1)) as usize];
    for (i, p) in c.pixels_mut().iter_mut().enumerate() {
        let (x, y) = ((i % stride) as i32 * n, (i / stride) as i32 * n);
        if x + n - 1 < from {
            continue;
        }
        *p = if n == 1 {
            mix(*p, g(x, y), t(x))
        } else {
            let under = *p;
            let at = |dx: i32, dy: i32| mix(under, g(x + dx, y + dy), t(x + dx));
            crate::gfx::avg4(at(0, 0), at(1, 0), at(0, 1), at(1, 1))
        };
    }
}

// ---- the menus' feel -------------------------------------------------------------------------------------------

fn look_preview_rows() -> Vec<(&'static str, String)> {
    [("Layout", "Shelf >"), ("Appearance", "Dark"), ("Style", "Barlow"), ("Theme", "Cocoa"),
        ("Text size", "Normal"), ("Motion", "Full")]
        .into_iter().map(|(name, value)| (name, value.to_string())).collect()
}

pub fn motion(c: &mut Canvas, text: &mut Text) {
    // The highlight glides through Look to Motion, with its earlier positions fading.
    c.clear(pal().void);
    let (pad, row, top) = (30, 66, 132);
    let right = c.w - pad;
    for (k, amount) in [(3.0f32, 40u32), (3.5, 70), (4.0, 105), (4.5, 145)] {
        let y = top + (k * row as f32) as i32;
        c.round_rect(pad, y + 4, right - pad, row - 8, (row - 8) / 2, mix(pal().void, pal().select, amount / 2));
    }
    list_page(c, text, "Look\u{200b}", &look_preview_rows(), 5, top);
    hints(c, text, &[("B", "Back"), ("A", "Open")]);
}

/// The Look rows the Big text card's picture shows: the card switches Text size and Motion together. Zoom in the pause
/// menu went to Playing in 0.5.1, so the picture no longer differs on Android (it has no such row, `device::ANDROID_HIDES`).
pub fn easy_to_read_rows() -> Vec<(&'static str, String)> {
    vec![("Appearance", "Dark".into()), ("Style", "Barlow".into()), ("Theme", "Cocoa".into()), ("Text size", "Large".into()), ("Motion", "Reduced".into())]
}

/// A Settings tab with the same Look controls on each platform.
pub fn settings_tabs(c: &mut Canvas, text: &mut Text) {
    use crate::ui_art::{paint_tinted, Art, Icon};
    c.clear(pal().void);
    list_page(c, text, "", &look_preview_rows(), 0, 132);
    let (mid, mut x) = (30 + 35, 66);
    let caps = |c: &mut Canvas, text: &mut Text, x: i32, key: &str| {
        crate::kit::key_cap(c, text, (x, mid - 22, 64, 44), key, 28, mid + crate::type_scale::mid(28), (pal().chip, pal().pill));
    };
    caps(c, text, x, "L1");
    x += 64 + 16;
    for (i, icon) in [Icon::Connections, Icon::Look, Icon::Sound, Icon::Playing, Icon::Play, Icon::Games, Icon::System, Icon::Help].into_iter().enumerate() {
        paint_tinted(c, Art::Icon(icon), x, mid - 16, 2, if i == 1 { pal().chalk } else { pal().dust });
        x += 32;
        if i == 1 {
            x += 12;
            x += text.draw(c, Face::Title, 50, x, 30 + 58, pal().chalk, "Look\u{200b}");
        }
        x += 18;
    }
    caps(c, text, x - 2, "R1");
    hints(c, text, &[("L1/R1", "Category"), ("B", "Back"), ("A", "Open")]);
}

pub fn easy_to_read(c: &mut Canvas, text: &mut Text) {
    // Settings → Look as it is with the card on: the type a quarter larger, whatever the text size in use is now.
    let before = crate::type_scale::get();
    crate::type_scale::set(crate::settings::TextSize::Large);
    c.clear(pal().void);
    let rows = easy_to_read_rows();
    list_page(c, text, "Look", &rows, 3, 132);
    hints(c, text, &[("B", "Back"), ("A", "Switch")]);
    crate::type_scale::set(before);
}

/// Settings › Look with the Theme row on 80s: where the era rooms are chosen.
pub fn era_rooms(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows: Vec<(&str, String)> = vec![
        ("Layout", "Cabinet >".into()),
        ("Appearance", "Dark".into()),
        ("Style", "Barlow".into()),
        ("Theme", "‹ 80s ›".into()),
        ("Text size", "Normal".into()),
    ];
    list_page(c, text, "Look\u{200b}", &rows, 3, 132);
    hints(c, text, &[("B", "Back"), ("< >", "Change")]);
}

pub fn retro_look(c: &mut Canvas, text: &mut Text) {
    // Settings › Look with Retro chosen, painted in Retro (its type, frames, selection bar and the active theme),
    // whatever the style in use is now.
    use crate::font_style::{self, FontStyle};
    let before = font_style::get();
    font_style::set(FontStyle::Retro);
    c.clear(pal().void);
    let rows: Vec<(&str, String)> = vec![
        ("Layout", "Shelf".into()),
        ("Appearance", "Dark".into()),
        ("Style", "Retro".into()),
        ("Theme", crate::palette::colours().label().into()),
        ("Text size", "Normal".into()),
    ];
    list_page(c, text, "Look", &rows, 2, 132);
    hints(c, text, &[("B", "Back"), ("A", "Switch")]);
    font_style::set(before);
}

pub fn sounds(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows = [("Volume", "70%".into()), ("Menu sounds", "‹ 30% ›".into()), ("Case sounds", "On".into())];
    list_page(c, text, "Screen & sound", &rows, 1, 132);
    // A soft click: a short tone that dies away.
    let (x0, y0, w, amp) = (MARGIN + 40, 830, c.w - 2 * MARGIN - 80, 70.0f32);
    for x in 0..w {
        let t = x as f32 / w as f32;
        let v = (t * 90.0).sin() * (-t * 6.0).exp() * amp;
        let h = (v.abs() as i32).max(1);
        c.rect(x0 + x, y0 - h, 1, 2 * h, pal().dust);
    }
    hints(c, text, &[("B", "Back"), ("A", "Change"), ("< >", "How loud")]);
}

pub fn haptics(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows = [("Buttons", "Nintendo".into()), ("Controller setup", ">".into()), ("Haptics", "‹ On ›".into()), ("Game rumble", "On".into())];
    list_page(c, text, "Controls", &rows, 2, 132);
    hints(c, text, &[("B", "Back"), ("A", "Change")]);
}

pub fn leds(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    // The two sticks seen from above, their rings lit blue.
    let (r, g, b) = crate::leds::Hue::Blue.rgb();
    let glow = (r as u32) << 16 | (g as u32) << 8 | b as u32;
    for cx in [W / 2 - 260, W / 2 + 260] {
        let cy = 300;
        for k in (0..6).rev() {
            c.disc(cx, cy, 150 + k * 10, mix(pal().void, glow, 40 + (5 - k as u32) * 20));
        }
        c.ring(cx, cy, 150, 14, glow);
        c.disc(cx, cy, 130, mix(pal().void, 0x2a2a2e, 220));
        c.disc(cx, cy, 96, mix(pal().void, 0x3a3a40, 230));
    }
    let rows = [("Lights", "‹ Colour ›"), ("Colour", "Blue"), ("Brightness", "50%")];
    let (pad, row) = (30, 66);
    for (i, (name, value)) in rows.iter().enumerate() {
        let y = 560 + i as i32 * row;
        let base = y + row / 2 + 13;
        if i == 0 {
            crate::kit::selection(c, pad, y, c.w - 2 * pad, row);
        }
        text.draw(c, Face::Body, 36, pad + 36, base, if i == 0 { pal().ink } else { pal().text }, name);
        crate::kit::row_value(c, text, 36, c.w - pad - 36, base, value, i == 0);
    }
    hints(c, text, &[("B", "Back"), ("< >", "Change")]);
}

// ---- finding and playing -----------------------------------------------------------------------------------------

pub fn search(c: &mut Canvas, text: &mut Text) {
    // A system's list after R2: the letter of the jump over the spines, Search at the top of Home's lists.
    c.clear(pal().void);
    text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, "Game Boy Advance");
    let w = c.w - 2 * MARGIN;
    c.rect(MARGIN, 110, w, 72, pal().spine);
    text.draw(c, Face::Title, 37, MARGIN + 40, 159, pal().chalk, "Search");
    text.draw_right(c, Face::Body, 28, MARGIN + w - 28, 157, pal().dust, "All games");
    label(c, text, 200, "Sample game 6", "Game Boy Advance · Not played yet", "gba");
    for (k, name) in ["Sample game 7", "Sample game 8", "Sample game 9", "Sample game 10", "Sample game 11"]
        .iter()
        .enumerate()
    {
        spine(c, text, 420 + k as i32 * 84, name, "", "gba");
    }
    // The letter: the inverse of the page, as the selected row of the Minimal look.
    let (s, r) = (260, 44);
    let (x, y) = ((W - s) / 2, (H - s) / 2);
    c.round_rect(x, y, s, s, r, mix(pal().void, pal().text, 240));
    let lw = text.width(Face::Title, 200, "S");
    text.draw(c, Face::Title, 200, x + (s - lw) / 2, y + s / 2 + 70, pal().void, "S");
    hints(c, text, &[("A", "Play"), ("L2/R2", "Letter"), ("X", "Details"), ("B", "Back")]);
}

/// The pause menu as 0.1.14 words it when the game keeps its moment (`quit_saves` in main.rs): Load says where it goes,
/// Quit says it saves.
const PAUSE_ROWS: [(&str, &str); 6] = [
    ("Continue", ""),
    ("Save", "1"),
    ("Load", "Where I quit"),
    ("Options", ""),
    ("Quick settings", ""),
    ("Save & quit", ""),
];

/// Settings › Continue where I quit: the pause menu's one Quit, and what the switch makes of it.
pub fn remember_quit(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        paused_game(c);
        let rows: Vec<(&str, String)> = PAUSE_ROWS.iter().map(|(r, v)| (*r, v.to_string())).collect();
        list_page(c, text, "Sample game", &rows, 5, 160);
        let mut y = c.h - 104;
        for line in ["On: the next start continues from this moment.", "Off: only the game's own saves are kept."] {
            text.draw(c, Face::Body, 30, 66, y, 0xcccccc, line);
            y += 44;
        }
    });
}

pub fn run_ahead(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        paused_game(c);
        // The rows of Options → Extras (`options::GROUPS`), with their own choice labels.
        let rows = vec![
            ("Fast-forward speed", "2x".to_string()),
            ("Rewind", "On".to_string()),
            ("Over the game", "Off".to_string()),
            ("Rumble", "Medium".to_string()),
            ("Performance", "Auto".to_string()),
            ("Fan", "Auto".to_string()),
            ("Run-ahead", "‹ 1 frame ›".to_string()),
        ];
        list_page(c, text, "Speed, rumble, fan", &rows, 6, 160);
        let mut y = 160 + rows.len() as i32 * 66 + 60;
        for line in [
            "Cuts 1-2 frames of input lag by predicting ahead.",
            "Auto-disables if a game can't keep full speed.",
        ] {
            text.draw(c, Face::Body, 30, 66, y, 0xcccccc, line);
            y += 44;
        }
    });
}

pub fn runs_on(c: &mut Canvas, text: &mut Text) {
    // A console played on RetroArch: the emulator, RetroArch's own picture settings, Save changes.
    c.clear(pal().void);
    let rows = vec![
        ("Runs on", "‹ RetroArch · mGBA ›".to_string()),
        ("Aspect ratio", "Core provided".to_string()),
        ("Integer scaling", "Off".to_string()),
        ("Smoothing", "Off".to_string()),
        ("Save changes", ">".to_string()),
    ];
    list_page(c, text, "Game Boy Advance", &rows, 0, 132);
    let mut y = 132 + rows.len() as i32 * 66 + 60;
    for line in ["Which emulator plays this console's games.", "Save states don't carry over to another one."] {
        text.draw(c, Face::Body, 30, 66, y, pal().text, line);
        y += 44;
    }
    hints(c, text, &[("B", "Back"), ("< >", "Change")]);
}

// ---- accounts and the system ---------------------------------------------------------------------------------

pub fn achievements(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    // One row, as the page has it: Log out with the account at the right; the status under it.
    let rows = vec![("Log out", "sample_player".to_string())];
    list_page(c, text, "RetroAchievements", &rows, 0, 132);
    text.draw(c, Face::Body, 30, 66, 132 + 66 + 60, pal().text, "Signed in as sample_player");
    // An unlock as it shows over a game: a dark pill with the badge, the title and the points.
    let (w, h) = (760, 132);
    let (x, y) = ((W - w) / 2, 700);
    c.round_rect(x, y, w, h, 28, KEYCAP);
    c.round_rect(x + 22, y + 22, 88, 88, 14, 0xd39a2c);
    c.disc(x + 66, y + 66, 26, 0xf2c14e);
    text.draw(c, Face::Body, 24, x + 134, y + 50, DUST, "Achievement unlocked · 10 points");
    text.draw(c, Face::Title, 37, x + 134, y + 98, CHALK, "First lap");
    hints(c, text, &[("B", "Back"), ("A", "Log out")]);
}

pub fn sync(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows: Vec<(&str, String)> = crate::sync_page::rows()
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, r)| (r.label(), if i < 4 { "On".to_string() } else { "Off".to_string() }))
        .collect();
    list_page(c, text, "Sync", &rows, 2, 132);
    text.draw(c, Face::Body, 30, 66, 132 + 6 * 66 + 60, pal().text, "Up to date with 2 devices.");
    hints(c, text, &[("B", "Back"), ("A", "Change")]);
}

pub fn tailscale(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows = vec![
        ("Tailscale", "On".to_string()),
        ("Log out", "tailnet.example.invalid".to_string()),
        ("Sign in with a key", String::new()),
        ("Name", "pocket".to_string()),
    ];
    list_page(c, text, "Tailscale", &rows, 0, 132);
    let mut y = 132 + 4 * 66 + 60;
    for line in ["Connected as tailnet.example.invalid", "This Pocket: 198.51.100.7, pocket"] {
        text.draw(c, Face::Body, 30, 66, y, pal().text, line);
        y += 44;
    }
    hints(c, text, &[("B", "Back"), ("A", "Change")]);
}

pub fn tools(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let tools = crate::tools::demo();
    let rows: Vec<(&str, String)> = tools.iter().take(8).map(|t| (t.name.as_str(), t.group.label().to_string())).collect();
    list_page(c, text, "Tools", &rows, 1, 132);
    if let Some(t) = tools.get(1) {
        let line = text.fit(Face::Body, 30, &t.about, c.w - 132);
        text.draw(c, Face::Body, 30, 66, 132 + rows.len() as i32 * 66 + 60, pal().text, &line);
    }
    hints(c, text, &[("B", "Back"), ("A", "Start")]);
}

pub fn cozy_extras(c: &mut Canvas, text: &mut Text) {
    use crate::cozy_extras::Extra;
    c.clear(pal().void);
    let rows: Vec<(&str, String)> = Extra::shown().into_iter().take(9).map(|e| (e.label(), if e.default_on() { "On" } else { "Off" }.to_string())).collect();
    list_page(c, text, "Cozy extras", &rows, 0, 132);
    hints(c, text, &[("B", "Back"), ("A", "Change")]);
}

/// A room prop's own pixels (`assets/media/props`), to paint at a whole multiple.
fn prop_sprite(png: &'static [u8]) -> crate::system_art::Sprite {
    crate::system_art::decode(png).unwrap_or(crate::system_art::Sprite { w: 1, h: 1, px: vec![0] })
}

/// The Firefly room's wall over the whole picture in blocks of `k` (the props' pixel size, one grid for all), and its
/// cherry wood shelf board from line `board`: a light lip, the plank's face and its shadow on the room below.
fn firefly_wall(c: &mut Canvas, board: i32, k: i32) {
    let Some(spec) = crate::era_room::spec(crate::era_room::Era::Firefly, pal().is_light()) else {
        c.clear(pal().void);
        return;
    };
    let wall = crate::era_room::wall(spec, c.w, c.h, board, None, None, k);
    crate::cabinet_art::blit(c, &wall, 0, 0, 256, (0, c.h));
    let (lip, face, edge) = (0xb5654f, 0x7c3a2c, 0x52241b);
    c.rect(0, board, c.w, k, lip);
    c.rect(0, board + k, c.w, 6 * k, face);
    c.rect(0, board + 7 * k, c.w, k, edge);
    c.rect(0, board + 8 * k, c.w, k, mix(spec.floor, 0, 120));
}

/// Pixel-art props standing on the board at line `board`, side by side and centred, each at `k` (one pixel size for all);
/// `None` keeps an empty place as wide as the pet.
fn stand_props(c: &mut Canvas, board: i32, k: i32, props: &[Option<&crate::system_art::Sprite>], gap: i32) {
    let widths: Vec<i32> = props.iter().map(|p| p.map_or(45, |s| s.w as i32) * k).collect();
    let total = widths.iter().sum::<i32>() + gap * (props.len() as i32 - 1).max(0);
    let mut x = (c.w - total) / 2;
    for (p, w) in props.iter().zip(&widths) {
        if let Some(sp) = p {
            crate::year_shelf::paint_sprite(c, sp, x, board - sp.h as i32 * k, k, false, 0);
        }
        x += w + gap;
    }
}

/// Room companion as the update tour shows each value: the pet asleep on a Firefly shelf between the lantern, a plant
/// and the cocoa mug; Off leaves its place empty and the rest stands as it was.
pub fn companion_with(c: &mut Canvas, pet: Option<crate::room_props::Pet>) {
    let (board, k) = (H * 80 / 100, 7);
    firefly_wall(c, board, k);
    let plant = prop_sprite(include_bytes!("../assets/media/props/plant.png"));
    let cocoa = prop_sprite(include_bytes!("../assets/media/props/cocoa.png"));
    let lamp = prop_sprite(crate::media::Prop::room_lamp(crate::era_room::Era::Firefly, pal().is_light()).png());
    let sleeping = pet.map(|p| p.resting());
    stand_props(c, board, k, &[Some(&lamp), Some(&plant), sleeping, Some(&cocoa)], 6 * k);
}

/// The registry's picture of Room companion: the cat, as a new device has it.
pub fn companion(c: &mut Canvas, _text: &mut Text) {
    companion_with(c, Some(crate::room_props::Pet::Cat));
}

/// The Firefly theme: the lake at night (by day on the light page) behind the cherry wood shelf, its lantern, a plant
/// and the mug.
pub fn firefly(c: &mut Canvas, _text: &mut Text) {
    let (board, k) = (H * 80 / 100, 6);
    firefly_wall(c, board, k);
    let cocoa = prop_sprite(include_bytes!("../assets/media/props/cocoa.png"));
    let lamp = prop_sprite(crate::media::Prop::room_lamp(crate::era_room::Era::Firefly, pal().is_light()).png());
    let plant = prop_sprite(include_bytes!("../assets/media/props/plant.png"));
    stand_props(c, board, k, &[Some(&lamp), None, Some(&plant), Some(&cocoa)], 8 * k);
}

/// Desk charge mode as it shows while charging: the dark clock, the battery, the last game and the cat by the record player.
pub fn desk_charge(c: &mut Canvas, text: &mut Text) {
    crate::desk_dock::paint(c, text, &crate::desk_dock::sample_snapshot(0));
}

pub fn perf_fan(c: &mut Canvas, text: &mut Text) {
    use crate::perf_fan_page::{self, PerfFanPage};
    c.clear(pal().void);
    let page = PerfFanPage::new(crate::perf_fan::Prefs::default());
    let rows: Vec<(&str, String)> = perf_fan_page::rows().iter().map(|r| (page.label(*r), page.value(*r).to_string())).collect();
    list_page(c, text, perf_fan_page::title(), &rows, 0, 132);
    let mut y = 132 + rows.len() as i32 * 66 + 70;
    text.draw(c, Face::Title, 37, 66, y, pal().chalk, "Now");
    y += 54;
    for (k, v) in [
        ("Hottest", "51 °C"),
        ("Fan", "17%, smooth, Auto"),
        ("Processor", "1.2 / 1.8 / 2.4 GHz"),
        ("Battery", "3.1 W"),
    ] {
        if k == "Fan" && crate::device::no_fan() {
            continue;
        }
        text.draw(c, Face::Body, 30, 66, y, pal().quiet, k);
        text.draw(c, Face::Body, 30, 330, y, pal().text, v);
        y += 44;
    }
    hints(c, text, &[("B", "Back"), ("< >", "Change")]);
}


/// A game at Integer scaling with Pixel Path's line in the band above the picture, placed and painted by
/// `pixel_live` itself from its demo report.
pub fn pixel_path_live(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        c.clear(VOID);
        let Some(strip) = crate::pixel_live::demo("gba") else { return };
        let (px, py, pw, ph) = strip.picture;
        let scene = sample_scene(240, 160);
        c.blit_scaled(&scene, px, py, pw, ph);
        let at = crate::pixel_live::place(&strip, |st| crate::pixel_live::measure(text, &strip, st));
        let (w, h, buf) = crate::pixel_live::paint(text, &strip, at.style);
        let alpha = (at.style.alpha() * 255.0) as u32;
        // Under the line: the game as `blit_scaled` put it there, or the page.
        let under = |x: i32, y: i32| {
            if x >= px && y >= py && x < px + pw && y < py + ph {
                let (sx, sy) = ((x - px) as u64 * scene.w as u64 / pw as u64, (y - py) as u64 * scene.h as u64 / ph as u64);
                scene.px[(sy * scene.w as u64 + sx) as usize]
            } else {
                VOID
            }
        };
        c.per_pixel(at.x, at.x + w, at.y, at.y + h, |x, y| {
            let p = buf[((y - at.y) * w + (x - at.x)) as usize];
            (p != crate::pixel_live::KEY).then(|| mix(under(x, y), p, alpha))
        });
    });
}

/// The pause menu's Players page over the paused game: who has which controller.
pub fn players(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        paused_game(c);
        let rows = [
            ("Player 1", "Pocket".to_string()),
            ("Player 2", "DualSense".to_string()),
            ("Player 3", "8BitDo Pro 2".to_string()),
            ("Player 4", "No controller".to_string()),
        ];
        list_page(c, text, "Players", &rows, 1, 160);
        text.draw(
            c,
            Face::Body,
            30,
            66,
            160 + 4 * 66 + 60,
            0xcccccc,
            "A on a controller makes it the selected player.",
        );
        hints(c, text, &[("A", "This controller"), ("B", "Back")]);
    });
}

/// Credits & links of the Game Boy, from the real credits file, painted by the page itself (`credits_page`).
pub fn console_credits(c: &mut Canvas, text: &mut Text) {
    use crate::credits_page::{CreditsData, CreditsPage};
    let Some(credits) = crate::console_credits::for_system("gb") else {
        c.clear(pal().void);
        return;
    };
    let rest: Vec<_> = credits.family.iter().map(|r| (r.relation, r.name.clone())).collect();
    let data = CreditsData {
        credits,
        console_name: crate::consoles::for_system("gb").map_or("Game Boy".to_string(), |k| k.name.clone()),
        stripe: stripe("gb"),
        same_chip: Vec::new(),
        family_links: Vec::new(),
        family_text: CreditsData::group_text(&rest),
        games: Vec::new(),
        games_more: 0,
        games_ready: true,
    };
    let bg = pal().void;
    CreditsPage::new(data).paint(c, text, None, bg);
}

// ---- 0.8.0 ----------------------------------------------------------------------------------------------------

/// A printed spine as ScreenScraper brings it, standing: the console's band on top, the box's art, a logo, the
/// publisher's mark at the foot. Printed colours, not the palette's: a photo of a box looks the same in both appearances.
/// `kind` varies the print as real boxes do: art on top, the logo on top, or a plain spine with a long title band.
fn printed_spine(c: &mut Canvas, art: &Image, (x, y, w, h): (i32, i32, i32, i32), (base, logo): (u32, u32), system: &str, kind: usize) {
    c.rect(x, y, w, h, base);
    c.rect(x, y, w, h / 9, stripe(system));
    let body = y + h / 9;
    match kind % 3 {
        0 => {
            c.rect(x + 4, body + 6, w - 8, 4, logo);
            c.blit_scaled(art, x + 8, body + 18, w - 16, h * 2 / 5);
            c.round_rect(x + 10, y + h * 3 / 5 + 8, w - 20, h / 5, 10, logo);
            c.rect(x + 18, y + h * 3 / 5 + 8 + h / 10 - 3, w - 36, 6, base);
        }
        1 => {
            c.round_rect(x + 10, body + 16, w - 20, h / 6, 10, logo);
            c.rect(x + 18, body + 16 + h / 12 - 3, w - 36, 6, base);
            c.blit_scaled(art, x + 8, body + 28 + h / 6, w - 16, h / 3);
            c.rect(x + 4, y + h * 4 / 5 - 10, w - 8, 4, logo);
        }
        _ => {
            // A long title printed down the spine, as a band of letters.
            c.rect(x + w / 2 - 14, body + 20, 28, h * 3 / 5, logo);
            for k in 0..8 {
                c.rect(x + w / 2 - 8, body + 30 + k * h * 3 / 40, 16, h / 30, base);
            }
        }
    }
    c.disc(x + w / 2, y + h - h / 14, w / 5, logo);
    // The edge between two boxes.
    c.rect(x + w - 2, y, 2, h, mix(base, 0x000000, 90));
}

/// ScreenScraper (0.8.0): the shelf with real spines standing, a cartridge with its real label, and a box's real back.
pub fn screenscraper(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let art = sample_scene(120, 90);
    // The shelf: nine boxes of three consoles on a board.
    let (top, h, w) = (90, 420, 112);
    let x0 = (c.w - 9 * w) / 2;
    let boxes = [
        (0x1d3f8f, 0xf2f2f2, "snes"),
        (0xb8222a, 0xffd34a, "snes"),
        (0x101418, 0xe8e8e8, "megadrive"),
        (0x22303c, 0xff8a2a, "gba"),
        (0xe9e4d8, 0x2a2a2a, "gba"),
        (0x2c6b3a, 0xf6efe0, "megadrive"),
        (0x5a2a7a, 0xf0d060, "snes"),
        (0x0f0f10, 0xd8263a, "gba"),
        (0xd6d2c8, 0x1d3f8f, "snes"),
    ];
    for (k, (base, logo, system)) in boxes.iter().enumerate() {
        printed_spine(c, &art, (x0 + k as i32 * w, top, w, h), (*base, *logo), system, [0, 2, 1, 0, 1, 2, 0, 2, 1][k]);
    }
    c.rect(x0 - 24, top + h, 9 * w + 48, 26, mix(pal().spine, pal().label, 60));
    game_card::lift_shadow(c, x0 - 24, top + h + 26, 9 * w + 48, pal().t);

    // A cartridge with its real label.
    let (cx, cy, cw, ch) = (MARGIN, 600, 500, 360);
    c.round_rect(cx, cy, cw, ch, 28, 0x8c8f96);
    c.round_rect(cx + 14, cy + 14, cw - 28, ch - 28, 22, 0x9a9da4);
    let (lx, ly, lw, lh) = (cx + 60, cy + 40, cw - 120, ch - 120);
    c.round_rect(lx - 8, ly - 8, lw + 16, lh + 16, 12, 0x6c6f76);
    c.blit_scaled(&art, lx, ly, lw, lh);
    c.rect(lx, ly + lh - 64, lw, 64, 0x1d3f8f);
    text.draw(c, Face::Title, 37, lx + 20, ly + lh - 20, 0xf2f2f2, "Sample game");
    for k in 0..6 {
        c.rect(cx + 70 + k * 64, cy + ch - 40, 36, 24, 0x7a7d84);
    }

    // The box's real back: two screenshots, the blurb, the marks at the foot.
    let (bx, by, bw, bh) = (cx + cw + 60, 580, c.w - MARGIN - (cx + cw + 60), 400);
    c.rect(bx, by, bw, bh, 0x14295e);
    game_card::lift_shadow(c, bx, by + bh, bw, pal().t);
    let shot_w = (bw - 60) / 2;
    for k in 0..2 {
        let sx = bx + 20 + k * (shot_w + 20);
        c.rect(sx - 4, by + 26, shot_w + 8, shot_w * 3 / 4 + 8, 0xf2f2f2);
        c.blit_scaled(&art, sx, by + 30, shot_w, shot_w * 3 / 4);
    }
    let mut y = by + 50 + shot_w * 3 / 4;
    for k in 0..4 {
        c.rect(bx + 20, y, bw - 40 - (k % 2) * 80, 12, 0xc8cfe6);
        y += 28;
    }
    c.rect(bx + 20, by + bh - 70, 56, 56, 0xf2f2f2);
    c.rect(bx + 30, by + bh - 60, 36, 36, 0x101418);
    c.rect(bx + bw - 200, by + bh - 50, 180, 30, 0xf2f2f2);
}

/// Shelves by series (0.8.0): Home ordered by series, a series' games from every console in release order, each with
/// its console's stripe; the games of no series stay on their console's shelf (0.8.2).
pub fn shelf_by_series(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    page_top(c, text, "Home");
    let shelves: [(&str, &[(&str, &str, &str)]); 2] = [
        ("Sample series", &[("Sample game", "1987", "nes"), ("Sample game 2", "1991", "snes"), ("Sample game 3", "1998", "gbc"), ("Sample game 4", "2002", "gba")]),
        ("Sample console", &[("Sample game 5", "1990", "megadrive"), ("Sample game 6", "1993", "megadrive")]),
    ];
    let mut y = 150;
    for (k, (name, games)) in shelves.iter().enumerate() {
        text.draw(c, Face::Title, 50, MARGIN, y, if k == 0 { pal().chalk } else { pal().dust }, name);
        text.draw_right(c, Face::Body, 28, c.w - MARGIN, y, pal().dust, &games.len().to_string());
        y += 24;
        for (title, year, system) in games.iter() {
            spine(c, text, y, title, year, system);
            y += 80;
        }
        y += 56;
    }
    hints(c, text, &[("A", "Open"), ("X", "Details"), ("START", "Settings")]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Painted natively (`n` = 2; the cards paint at the screen's size, but the code must not depend on it): Pixel Path's
    /// line over the game is the old picture bit for bit; the last game (its fade and Barlow) within two steps of rounding.
    #[test]
    fn painted_natively_the_mixed_previews_are_the_old_picture() {
        let (w, h) = ((W / 2) as u32, (H / 2) as u32);
        crate::scaled_layout::set_step((W as u32, H as u32), (w, h));
        let mut t = Text::builtin();
        for (name, paint, most) in [("pixel_path_live", pixel_path_live as fn(&mut Canvas, &mut Text), 0u32), ("last_game", last_game, 2)] {
            let mut design = vec![0u32; (W * H) as usize];
            paint(&mut Canvas::new(&mut design, W as u32, H as u32), &mut t);
            let mut old = vec![0u32; (w * h) as usize];
            crate::scaled_layout::ScaledFrame::default().downscale(&design, (W as u32, H as u32), &mut old, (w, h));
            let mut new = vec![0u32; (w * h) as usize];
            paint(&mut Canvas::screen(&mut new, (w, h), 2), &mut t);
            let worst = old.iter().zip(&new).map(|(a, b)| [0, 8, 16].iter().map(|s| ((a >> s) & 0xff).abs_diff((b >> s) & 0xff)).max().unwrap()).max().unwrap();
            let far = old.iter().zip(&new).filter(|(a, b)| a != b).count();
            assert!(worst <= most, "{name}: {worst} steps apart ({far} pixels differ)");
        }
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    /// RG556 QA 06.12.2026: the Trophies picture beside the update tour's row showed its words at about 9 px. Shown at the
    /// widths of the tour's small pictures, its sizes come out at least at the design's smallest, 21 px; elsewhere they
    /// stay as designed.
    #[test]
    fn words_of_a_small_picture_come_out_readable() {
        assert_eq!(readable(28), 28);
        for w in [200, 235, 300, 372, 411, 620] {
            for px in [28, 30, 60] {
                let shown = shown_at(w, || readable(px));
                assert!(shown as i32 * w >= 21 * W && shown >= px, "w {w}: {px} px -> {shown}");
            }
        }
        assert_eq!(shown_at(1000, || readable(28)), 28);
        assert_eq!(readable(28), 28, "shown_at ends with its paint");
        let _ = std::panic::catch_unwind(|| shown_at(235, || panic!("a paint that fails")));
        assert_eq!(readable(28), 28, "and also when its paint panics");
    }

    #[test]
    fn the_sample_scene_is_not_one_colour() {
        let img = sample_scene(240, 160);
        let mut colours: Vec<u32> = img.px.clone();
        colours.sort();
        colours.dedup();
        assert!(colours.len() > 8);
    }

    #[test]
    fn the_pause_preview_says_save_and_quit() {
        // 0.1.14: with Continue where I quit on, the pause menu's last row is "Save & quit", not "Quit".
        let last = PAUSE_ROWS.last().unwrap().0;
        assert_eq!(last, "Save & quit");
        assert!(PAUSE_ROWS.iter().all(|(r, _)| *r != "Quit"));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod profile_tests {
    use super::*;

    #[test]
    fn tour_previews_show_controls_available_on_the_handheld() {
        const CHILD: &str = "POCKETUI_TEST_TOUR_PREVIEW";
        if let Ok(card) = std::env::var(CHILD) {
            let f = crate::features::FEATURES.iter().find(|feature| feature.id == card).unwrap();
            let mut pixels = vec![0; (W * H) as usize];
            let mut canvas = Canvas::new(&mut pixels, W as u32, H as u32);
            (f.preview)(&mut canvas, &mut Text::builtin());
            crate::text::boxes::finish_canvas(&canvas);
            return;
        }

        let folder = tempfile::tempdir().unwrap();
        let visible = folder.path().join("visible.txt");
        let test = "feature_previews::profile_tests::tour_previews_show_controls_available_on_the_handheld";
        for (card, board, android, want, hidden) in [
            ("settings_at_once", "miniv2", "1", "Layout", "Remote access (SSH)"),
            ("motion", "rg28xx", "0", "Motion", "LEDs"),
            ("sounds", "miniv2", "1", "Menu sounds", "Night light"),
            ("haptics", "rg28xx", "0", "Haptics", "LEDs"),
            ("perf_fan", "rg28xx", "0", "Performance", "Fan"),
            ("easy_to_read", "miniv2", "0", "Style", "Font"),
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact"])
                .env(CHILD, card)
                .env("POCKETUI_VISIBLE_TEXT", &visible)
                .env("POCKETUI_DEVICE", board)
                .env("POCKETUI_ANDROID_PROFILE", android)
                .output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
            let painted = std::fs::read_to_string(&visible).unwrap();
            assert!(painted.lines().any(|line| line == want), "{card}: {painted}");
            assert!(!painted.lines().any(|line| line == hidden), "{card}: {painted}");
        }
    }
}

/// Text size (the update tour's choice): the two sizes side by side, Normal and Large, each with a line as the menus show
/// it. Nothing else of the screen: the choice changes only this.
pub fn text_size(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let half = c.w / 2;
    for (k, (name, title, body)) in [("Normal", 67u32, 28u32), ("Large", 100u32, 42u32)].into_iter().enumerate() {
        let x = 110 + k as i32 * half;
        // Each size on a card of its own, as a page of the menus.
        crate::retro::pill(c, x - 50, 150, half - 120, 780, 28, pal().pill);
        text.draw(c, Face::Body, 32, x, 220, pal().dust, name);
        text.draw(c, Face::Title, title, x, 470, pal().chalk, "Aa");
        text.draw(c, Face::Body, body, x, 640, pal().chalk, "Continue");
        text.draw(c, Face::Body, body, x, 640 + body as i32 * 2, pal().dust, "Super Metroid");
    }
}

/// Trophies (Cozy extras → Trophies): the Cabinet's Trophies shelf with made-up cups, grouped by console under the
/// consoles' plaques, the first one in a soft light. The real cups and plaques, larger than on the shelf (the card shows
/// this picture small); no files.
pub fn trophies(c: &mut Canvas, text: &mut Text) {
    use crate::cabinet_art as art;
    use crate::media::{rescaled, Prop, CUP_SCALE, SHELF_SCALE};
    use crate::trophies::{plaque, Tier};
    c.clear(pal().void);
    // The cups 1.8 times their Cabinet size on a 1080-line screen.
    const K: f32 = 1.8;
    let f = SHELF_SCALE * CUP_SCALE * K;
    // The cabinet's back wall and its boards, in walnut.
    let (x0, x1, floor) = (MARGIN - 20, c.w - MARGIN + 20, 900);
    let wall_top = 420;
    c.rect(x0, wall_top, x1 - x0, floor - wall_top, 0x2b1d15);
    for k in 0..((x1 - x0) / 60) {
        c.rect(x0 + k * 60, wall_top, 2, floor - wall_top, 0x24180f);
    }
    c.rect(x0 - 24, wall_top - 40, x1 - x0 + 48, 40, 0x5a3e2c);
    c.rect(x0 - 24, floor, x1 - x0 + 48, 44, 0x5a3e2c);
    c.rect(x0 - 24, floor, x1 - x0 + 48, 5, 0x6e4c36);
    let groups: [(&str, &str, &[Tier]); 3] = [
        ("snes", "SNES", &[Tier::Gold, Tier::Silver, Tier::Bronze]),
        ("gba", "GBA", &[Tier::Gold, Tier::Silver]),
        ("megadrive", "MD", &[Tier::Silver, Tier::Bronze]),
    ];
    let cups: Vec<Vec<art::Pic>> = groups.iter().map(|(_, _, t)| t.iter().map(|t| rescaled(Prop::Cup(*t).pic(), K)).collect()).collect();
    let (gap, ggap) = ((6.0 * f) as i32, (16.0 * f) as i32);
    let total: i32 = cups.iter().map(|g| g.iter().map(|p| p.w).sum::<i32>() + gap * (g.len() as i32 - 1)).sum::<i32>() + ggap * 2;
    let mut x = (c.w - total) / 2;
    let tallest = cups.iter().flatten().map(|p| p.h).max().unwrap_or(0);
    let mut first = true;
    let lp = readable(30);
    let tab_h = 44.max(lp as i32 + 14);
    for ((system, short, _), g) in groups.iter().zip(&cups) {
        let gx0 = x;
        for p in g {
            if first {
                // The selected cup: a soft light from above.
                art::glow(c, x + p.w / 2, floor - p.h / 3, p.w, p.h * 2 / 3, 0xffd8a0, 0.3);
                first = false;
            }
            art::soft_shadow(c, x + p.w / 6, floor - 4, p.w * 2 / 3, 4, 6, 0.4, (0, c.h));
            art::blit(c, p, x, floor - p.h, 256, (0, c.h));
            x += p.w + gap;
        }
        let cx = (gx0 + x - gap) / 2;
        let pl = plaque(system, f);
        let tab_y = floor - tallest - 24 - tab_h;
        art::blit(c, &pl, cx - pl.w / 2, tab_y - 8 - pl.h, 256, (0, c.h));
        // Shown small, the console's short name alone, large enough to read.
        let label = if lp > 30 { short.to_string() } else { format!("{short} · {}", g.len()) };
        let tw = text.width(Face::Body, lp, &label);
        c.rect(cx - tw / 2 - 12, tab_y, tw + 24, tab_h, pal().label);
        text.draw(c, Face::Body, lp, cx - tw / 2, tab_y + tab_h * 3 / 4, pal().ink, &label);
        x += ggap - gap;
    }
    let (title, small) = (readable(60), readable(28));
    if small > 28 {
        // Shown small: the cup's game and tier only (the row beside it names Trophies), in readable sizes.
        let y = 40 + title as i32;
        text.draw(c, Face::Title, title, MARGIN, y, pal().chalk, "Sample game");
        // The tier with what it means where that fits whole, else its name alone (never cut at the edge).
        let tier = Some(Tier::Gold.english()).filter(|t| text.width(Face::Body, small, t) <= c.w - 2 * MARGIN).unwrap_or("Gold");
        text.draw(c, Face::Body, small, MARGIN, y + 20 + small as i32, pal().dust, tier);
        return;
    }
    text.draw(c, Face::Body, 28, MARGIN, 110, pal().dust, "Trophies");
    text.draw(c, Face::Title, 60, MARGIN, 210, pal().chalk, "Sample game");
    text.draw(c, Face::Body, 28, MARGIN, 270, pal().dust, Tier::Gold.english());
}

/// Settings › Look › Seasons (`seasons`): the Christmas Cabinet the tour shows, a little closer than on Home so the
/// card's small picture still shows the pieces: the cabinet with five sample cases, its lamp and the TV on the top
/// board; the dark fir garland with its bows and warm lights on the board's face, the wreath on the wall and the advent
/// wreath, placed and painted by the season's own code (`seasons::layout`, `season_art`). No file: the art is built in.
pub fn seasons(c: &mut Canvas, text: &mut Text) {
    use crate::cabinet_art::{blit, compartment, top_board};
    use crate::media::{self, Medium, Prop};
    use crate::seasons::{layout, Mode, Rect, Room, Season};
    c.clear(pal().void);
    let (w, h) = (c.w, c.h);
    let z = 1.6; // closer than Home's 768-line room
    let s = z * h as f32 / 1080.0 * 1080.0 / 768.0;
    let (x0, top_h) = (40, (40.0 * z) as i32);
    let show_bottom = h * 60 / 100;
    let board_top = show_bottom - top_h;
    let inner = h * 30 / 100;
    // the cabinet: its compartment under the top board, five cases and the lamp in it
    let wall = compartment(w - 2 * x0, inner, 1);
    blit(c, &wall, x0, show_bottom, 256, (0, h));
    let floor = show_bottom + inner + 3;
    let mut x = x0 + (40.0 * z) as i32;
    // The spines stand in the compartment, under its top board: scaled to most of its height, and nothing of them
    // painted outside it (drawn at 3.4 they rose through the board, the candles and the garland).
    let tall = media::spine(text, Medium::Snes, 1.0, media::case_look("snes", 0x3d5a8a, Medium::Snes, None), "").h.max(1);
    let k = (inner as f32 * 0.82 / tall as f32).min(3.4);
    for (i, color) in [0x3d5a8au32, 0x8a3d3d, 0x3d7a4a, 0x7a5a2a, 0x5a3d7a].into_iter().enumerate() {
        let look = media::case_look("snes", color, Medium::Snes, Some((color, 0xe8dcc0)));
        let spine = media::spine(text, Medium::Snes, k, look, if i == 2 { "Sample game" } else { "" });
        blit(c, &spine, x, floor - spine.h, 256, (show_bottom, floor));
        x += spine.w + 4;
    }
    let lamp = media::rescaled(Prop::Lamp.pic(), z);
    blit(c, &lamp, w * 55 / 100, floor - lamp.h, 256, (0, h));
    // the TV on the top board, at its right end
    let tv = crate::cabinet_tv::body(h as f32 * 0.30 / crate::cabinet_tv::template().body.h as f32);
    let tv_x = w - x0 - 30 - tv.pic.w;
    blit(c, &tv.pic, tv_x, board_top + (6.0 * z) as i32 - tv.pic.h, 256, (0, h));
    let room = Room {
        cabinet: true,
        x0,
        x1: w - x0,
        board_top,
        face_bottom: show_bottom,
        stand: board_top - 6,
        wall_top: h * 12 / 100,
        k: 4,
        s,
        // the TV, the top strip, and the corner where the tour's "Preview: On" pill stands over the picture (it grows with
        // Large text: the wreath hangs clear of it)
        taken: vec![Rect::new(tv_x - (40.0 * z) as i32, 0, w, show_bottom), Rect::new(0, 0, w, h * 12 / 100), Rect::new(0, 0, w * 45 / 100, h * 26 / 100)],
        soft: Vec::new(),
        hang: None,
    };
    let l = layout(&room, Season::Christmas, Mode::On, &|p| {
        let pic = crate::season_art::piece_pic(p, 1);
        (pic.w, pic.h)
    });
    let mut board = top_board(w - 2 * x0, top_h);
    crate::season_art::face(&l, &mut board, x0, board_top, s);
    blit(c, &board, x0, board_top, 256, (0, h));
    for p in crate::season_art::patches(&l, s, board_top, &room.taken) {
        blit(c, &p.pic, p.x, p.y, 256, (0, h));
    }
}

// ---- 0.10.0 ---------------------------------------------------------------------------------------------------

/// Blits `screen` into `tv`'s glass area using its glass mask, then blits `tv.pic` at `(x, y)`.
fn paint_tv_with_screen(c: &mut Canvas, tv: &crate::cabinet_tv::Body, screen: &crate::cabinet_art::Pic, x: i32, y: i32) {
    let mut composed = tv.pic.clone();
    let (gx, gy, gw, gh) = tv.glass;
    for sy in 0..gh.min(screen.h) {
        for sx in 0..gw.min(screen.w) {
            if tv.mask.get((sy * gw + sx) as usize).copied().unwrap_or(false) {
                let px = screen.px[(sy * screen.w + sx) as usize];
                let tx = gx + sx;
                let ty = gy + sy;
                if tx >= 0 && tx < composed.w && ty >= 0 && ty < composed.h {
                    composed.px[(ty * composed.w + tx) as usize] = px;
                }
            }
        }
    }
    crate::cabinet_art::blit(c, &composed, x, y, 256, (0, c.h));
}

/// Blits a system_art `Sprite` scaled to fit `(max_w, max_h)` anchored at bottom-centre `(cx, bottom_y)`.
fn paint_console_sprite(c: &mut Canvas, system: &str, cx: i32, bottom_y: i32, max_w: i32, max_h: i32) {
    let Some(raw) = crate::system_art::get(system) else { return };
    let fitted = raw.fitted(max_w, max_h);
    let pic = crate::cabinet_art::Pic::of(fitted.w as i32, fitted.h as i32, fitted.px);
    let x = cx - pic.w / 2;
    let y = bottom_y - pic.h;
    crate::cabinet_art::soft_shadow(c, x + pic.w / 10, bottom_y - 6, pic.w * 4 / 5, 8, 8, 0.45, (0, c.h));
    crate::cabinet_art::blit(c, &pic, x, y, 256, (0, c.h));
}

/// Settings › Look › Cozy extras › Played games on TV (`tv_played`): the cabinet's top board with a retro CRT TV
/// glowing beside the console, showing a live gameplay scene on its curved glass above the game shelf. Top-left
/// stays calm for the update tour's "Preview: Playing" badge.
pub fn tv_played(c: &mut Canvas, text: &mut Text) {
    use crate::cabinet_art::{blit, compartment, glow, soft_shadow, top_board};
    use crate::cabinet_tv::{body_for, crt, template, TvModel};
    use crate::media::{self, Medium, Prop};
    c.clear(pal().void);
    let (w, h) = (c.w, c.h);
    let z = 1.6;
    let (x0, top_h) = (40, (40.0 * z) as i32);
    let show_bottom = h * 62 / 100;
    let board_top = show_bottom - top_h;
    let inner = h * 30 / 100;

    // Subtle warm backdrop behind the TV on the right; top-left remains clear for the Preview pill.
    glow(c, w * 72 / 100, board_top - h * 18 / 100, w * 32 / 100, h * 30 / 100, 0x8fb8ff, 0.22);

    // Cabinet compartment below the top board with colourful SNES spines and the warm lamp.
    let wall = compartment(w - 2 * x0, inner, 3);
    blit(c, &wall, x0, show_bottom, 256, (0, h));
    let floor = show_bottom + inner + 3;
    let tall = media::spine(text, Medium::Snes, 1.0, media::case_look("snes", 0x3d5a8a, Medium::Snes, None), "").h.max(1);
    let k = (inner as f32 * 0.82 / tall as f32).min(3.4);
    let mut x = x0 + 52;
    let spines = [
        ("snes", 0x3d5a8au32, 0xe8dcc0u32, "Sample game"),
        ("snes", 0x8a3d3d, 0xf2e4c8, ""),
        ("gba", 0x3d7a4a, 0xe8f2dc, ""),
        ("megadrive", 0x2a3248, 0xd8e0f0, ""),
        ("snes", 0x7a5a2a, 0xf2e2b8, ""),
        ("gba", 0x5a3d7a, 0xece0f4, ""),
    ];
    for (sys, col, ink, label) in spines {
        let look = media::case_look(sys, col, Medium::Snes, Some((col, ink)));
        let sp = media::spine(text, Medium::Snes, k, look, label);
        blit(c, &sp, x, floor - sp.h, 256, (show_bottom, floor));
        x += sp.w + 6;
    }
    let lamp = media::rescaled(Prop::Lamp.pic(), z);
    let lamp_x = w - x0 - lamp.w - 48;
    glow(c, lamp_x + lamp.w / 2, floor - lamp.h * 2 / 3, 200, 160, 0xffd28a, 0.26);
    blit(c, &lamp, lamp_x, floor - lamp.h, 256, (0, h));

    // Top walnut board.
    let board = top_board(w - 2 * x0, top_h);
    blit(c, &board, x0, board_top, 256, (0, h));

    // Prominent 80s wood-grain CRT TV on the right of the top board, showing the sample gameplay scene.
    let tv_scale = h as f32 * 0.44 / template().body.h as f32;
    let tv = body_for(TvModel::Wood80s, tv_scale);
    let tv_x = w - x0 - 44 - tv.pic.w;
    let tv_y = board_top + 12 - tv.pic.h;
    soft_shadow(c, tv_x + 24, board_top + 4, tv.pic.w - 48, 12, 10, 0.5, (0, h));
    let scene = sample_scene(240, 180);
    let glass = crt(&scene, tv.glass.2, tv.glass.3);
    paint_tv_with_screen(c, &tv, &glass, tv_x, tv_y);
    // Warm glow cast onto the top board in front of the tube.
    glow(c, tv_x + tv.pic.w / 2, board_top + 14, tv.pic.w * 2 / 3, 44, 0xffd89c, 0.25);

    // Home console sitting beside the TV on the top board.
    let console_cx = (tv_x - 200).max(x0 + 220);
    paint_console_sprite(c, "snes", console_cx, board_top + 10, 300, 160);
}

/// Settings › Look (`look_100`): the start look. The tour shows the player's own Home in the look chosen
/// (`App::tour_live_preview`); this picture stands in where there is none.
pub fn look_choice(c: &mut Canvas, text: &mut Text) {
    look_choice_with(c, text, crate::look_settings::Theme::default());
}

/// Home in one of its looks, with sample games.
pub fn look_choice_with(c: &mut Canvas, text: &mut Text, theme: crate::look_settings::Theme) {
    use crate::cabinet_art::{blit, glow, soft_shadow, top_board, Pic};
    use crate::look_settings::Theme;
    use crate::media::{self, Medium};
    // The Cabinet: its TV and console on the top board, the cases under it.
    if theme == Theme::Cabinet {
        return tv_played(c, text);
    }
    c.clear(pal().void);
    let (w, h) = (c.w, c.h);
    let scene = sample_scene(240, 200);
    let blue = 0x3d5a8a;
    // The selected game's case from the front, `high` pixels tall.
    let front = |text: &mut Text, high: i32| -> Pic {
        let k = high as f32 / media::front_size(Medium::Snes, 1.0).1.max(1) as f32;
        media::front(text, Medium::Snes, k, media::case_look("snes", blue, Medium::Snes, Some((blue, 0xe8dcc0))), "Sample game", Some(&scene), None, "snes")
    };
    match theme {
        Theme::Shelf => {
            let floor = h * 84 / 100;
            let board = top_board(w - 2 * MARGIN, 44);
            blit(c, &board, MARGIN, floor, 256, (0, h));
            let tall = media::spine(text, Medium::Snes, 1.0, media::case_look("snes", blue, Medium::Snes, None), "").h.max(1);
            let k = h as f32 * 0.30 / tall as f32;
            let mut x = MARGIN + 36;
            for (i, col) in [blue, 0x8a3d3d, 0x3d7a4a, 0x7a5a2a, 0x5a3d7a, 0x2a6a72, 0x8a4a68].into_iter().enumerate() {
                let sp = media::spine(text, Medium::Snes, k, media::case_look("snes", col, Medium::Snes, Some((col, 0xf2e8d4))), "");
                if x + sp.w > w - MARGIN - 20 {
                    break;
                }
                let lift = if i == 1 { 26 } else { 0 };
                blit(c, &sp, x, floor - sp.h - lift, 256, (0, floor));
                x += sp.w + 8;
            }
            // The selected game over the row, its words beside it.
            let f = front(text, h * 40 / 100);
            let (fx, fy) = (MARGIN + 36, h * 6 / 100);
            soft_shadow(c, fx + 10, fy + f.h - 6, f.w - 20, 10, 10, 0.4, (0, h));
            blit(c, &f, fx, fy, 256, (0, h));
            let tx = fx + f.w + 48;
            text.draw(c, Face::Title, 56, tx, fy + 90, pal().chalk, "Sample game");
            text.draw(c, Face::Body, 32, tx, fy + 146, pal().dust, "Super Nintendo");
        }
        Theme::Big => {
            let f = front(text, h * 66 / 100);
            let (fx, fy) = ((w - f.w) / 2, h * 8 / 100);
            glow(c, w / 2, fy + f.h / 2, f.w * 3 / 4, f.h * 2 / 3, 0xffd89c, 0.24);
            soft_shadow(c, fx + 14, fy + f.h - 4, f.w - 28, 14, 14, 0.45, (0, h));
            blit(c, &f, fx, fy, 256, (0, h));
            let tw = text.width(Face::Title, 67, "Sample game");
            text.draw(c, Face::Title, 67, (w - tw) / 2, h * 88 / 100, pal().chalk, "Sample game");
        }
        _ => {
            let lw = w * 46 / 100;
            for (k, (sys, col)) in [("snes", blue), ("gba", 0x5a3d7a), ("megadrive", 0x2a3248), ("gb", 0x7a5a2a), ("nes", 0x8a3d3d), ("psx", 0x4a4a52)].into_iter().enumerate() {
                let (y, on) = (h * 12 / 100 + k as i32 * 128, k == 0);
                c.rect(MARGIN, y, lw, 108, if on { pal().label } else { pal().spine });
                c.rect(MARGIN, y, STRIPE, 108, stripe(sys));
                c.rect(MARGIN + 40, y + 36, lw * (70 - k as i32 * 5) / 100, 20, if on { pal().ink } else { pal().chalk });
                c.rect(MARGIN + 40, y + 70, lw * 34 / 100, 12, if on { col } else { pal().dust });
            }
            let rx = MARGIN + lw + 50;
            let f = front(text, h * 52 / 100);
            let f = if f.w > w - MARGIN - rx { media::rescaled(&f, (w - MARGIN - rx) as f32 / f.w as f32) } else { f };
            blit(c, &f, rx, h * 12 / 100, 256, (0, h));
            let y = h * 12 / 100 + f.h;
            text.draw(c, Face::Title, 50, rx, y + 80, pal().chalk, "Sample game");
            text.draw(c, Face::Body, 32, rx, y + 130, pal().dust, "Super Nintendo");
        }
    }
}

/// Settings › Look › Cozy extras › Pocket TV (`pocket_tv_100`): the handheld resting as a little TV.
pub fn pocket_tv(c: &mut Canvas, text: &mut Text) {
    pocket_tv_with(c, text, crate::pocket_tv::Mode::Charging);
}

/// A resting handheld with Pocket TV set to `mode`: Off sleeps with a dark screen, While charging plays on the cable,
/// Always plays on the battery. No words in the picture.
pub fn pocket_tv_with(c: &mut Canvas, text: &mut Text, mode: crate::pocket_tv::Mode) {
    use crate::cabinet_art::{glow, soft_shadow};
    use crate::pocket_tv::Mode;
    use crate::pocket_tv::{paint_stage, StageSnapshot};
    c.clear(pal().void);
    let (w, h) = (c.w, c.h);
    let (bw, bh) = (1080, 600);
    let (bx, by) = ((w - bw) / 2, (h - bh) / 2 - 10);
    let on = mode != Mode::Off;
    if on {
        glow(c, w / 2, h / 2, bw * 5 / 8, bh * 3 / 4, 0xffc98a, 0.26);
    }
    // The charging cable from the handheld's lower edge out of the picture.
    if mode == Mode::Charging {
        c.rect(w / 2 - 10, by + bh, 20, h - by - bh, 0x3a3632);
        c.round_rect(w / 2 - 38, by + bh - 8, 76, 72, 12, 0x5a544c);
    }
    soft_shadow(c, bx + 40, by + bh - 4, bw - 80, 14, 16, 0.45, (0, h));
    let (shell, edge, dark) = (0xd9cdb8, 0xb3a58e, 0x3b3733);
    c.round_rect(bx, by, bw, bh, 84, edge);
    c.round_rect(bx, by, bw, bh - 12, 84, shell);
    // The screen, four to three, in its dark surround.
    let (sw, sh) = (640, 480);
    let (sx, sy) = ((w - sw) / 2, by + (bh - 12 - sh) / 2);
    c.round_rect(sx - 24, sy - 24, sw + 48, sh + 48, 26, 0x1d1b19);
    if on {
        let scene = sample_scene(320, 240);
        let mut px = vec![0u32; (sw * sh) as usize];
        paint_stage(
            &mut Canvas::new(&mut px, sw as u32, sh as u32),
            text,
            &StageSnapshot {
                system: "snes",
                system_label: "Super Nintendo",
                game_title: "Sample game",
                is_favourite: false,
                is_live: false,
                channel_number: 3,
                anchor: (0, 0, sw, sh),
                zoom: 1.0,
                osd_alpha: 0,
                osd_drift: (0, 0),
                static_alpha: None,
                static_seed: 0,
                swap_alpha: 0.0,
                fav_osd: None,
                unplayed_fallback: false,
                live_pic: None,
                primary_img: Some(&scene),
                secondary_img: None,
                confirm_key: "A",
                cancel_key: "B",
            },
        );
        c.blit_scaled(&Image { w: sw as u32, h: sh as u32, px }, sx, sy, sw, sh);
    } else {
        // Asleep: a dark screen and a small moon.
        c.rect(sx, sy, sw, sh, 0x0c0c0d);
        c.disc(w / 2, sy + sh / 2, 46, 0x6a655c);
        c.disc(w / 2 + 22, sy + sh / 2 - 14, 40, 0x0c0c0d);
    }
    // The cross and the four buttons.
    let (dx, dy) = ((bx + sx - 24) / 2 + 4, by + bh / 2 - 60);
    c.round_rect(dx - 21, dy - 66, 42, 132, 9, dark);
    c.round_rect(dx - 66, dy - 21, 132, 42, 9, dark);
    let gx = w - dx;
    for (ox, oy, col) in [(0, -50, 0x4f73a8), (50, 0, 0xb3473d), (0, 50, 0xd0a13c), (-50, 0, 0x4f8a5a)] {
        c.disc(gx + ox, dy + oy, 25, col);
    }
    for k in 0..3 {
        c.round_rect(gx - 42, dy + 150 + k * 22, 84, 8, 4, edge);
    }
    // Its battery over the handheld: with a bolt on the charger, part full on its own.
    if on {
        let (cw, ch) = (112, 54);
        let (x, y) = (w / 2 - cw / 2, by - ch - 48);
        c.round_rect(x, y, cw, ch, 12, pal().soft);
        c.round_rect(x + 5, y + 5, cw - 10, ch - 10, 8, pal().void);
        c.rect(x + cw + 2, y + 17, 8, 20, pal().soft);
        let full = if mode == Mode::Charging { cw - 22 } else { (cw - 22) * 60 / 100 };
        c.round_rect(x + 11, y + 11, full, ch - 22, 4, 0x6fbf73);
        if mode == Mode::Charging {
            let (mx, my) = (x + cw / 2, y + ch / 2);
            for r in 0..46i32 {
                // Two slanted strokes, the lower one a little to the left: a bolt.
                let left = if r < 26 { mx + 8 - r * 7 / 10 } else { mx + 12 - r * 7 / 10 };
                let wide = if r < 20 { 15 } else if r < 26 { 24 } else { (46 - r) * 3 / 4 };
                c.rect(left - 3, my - 23 + r, wide.max(1), 1, 0x26231f);
            }
        }
    }
}

/// Settings › Screen & sound › Lower screen (`lower_screen`): dual-screen handheld composition with the shelf on the
/// upper screen, a sleek hinge bar between them, and the warm console deck with console, case and game info below.
pub fn lower_screen(c: &mut Canvas, text: &mut Text) {
    use crate::cabinet_art::{blit, glow, top_board};
    use crate::media::{self, Medium, Prop};
    c.clear(pal().void);
    let w = c.w;

    // Outer handheld frame holding two stacked screens.
    let (fx, fw) = (130, w - 260);
    let (top_y, top_h) = (44, 456);
    let hinge_h = 26;
    let (bot_y, bot_h) = (top_y + top_h + hinge_h, 496);

    // Upper screen bezel & display: compact shelf with highlighted case.
    c.round_rect(fx - 16, top_y - 16, fw + 32, top_h + 32, 24, pal().keycap);
    c.rect(fx, top_y, fw, top_h, 0x161412);
    let head_px = readable(28);
    text.draw(c, Face::Body, head_px, fx + 32, top_y + 24 + head_px as i32, 0xb8afa2, "Super Nintendo");
    let shelf_floor = top_y + top_h - 46;
    c.rect(fx + 20, shelf_floor, fw - 40, 20, 0x5a3e2c);
    let tall = media::spine(text, Medium::Snes, 1.0, media::case_look("snes", 0x3d5a8a, Medium::Snes, None), "").h.max(1);
    let k = ((top_h - 140) as f32 * 0.85 / tall as f32).min(2.4);
    let cases = [
        (0x3d5a8au32, 0xe8dcc0u32, false),
        (0x8a3d3d, 0xf4e8d0, false),
        (0x3d7a4a, 0xf2f0e4, true),
        (0x7a5a2a, 0xf4e4bc, false),
        (0x5a3d7a, 0xeee0f4, false),
    ];
    let mut cx = fx + 80;
    for (col, ink, sel) in cases {
        let look = media::case_look("snes", col, Medium::Snes, Some((col, ink)));
        let sp = media::spine(text, Medium::Snes, k, look, if sel { "Sample game" } else { "" });
        let lift = if sel { 28 } else { 0 };
        if sel {
            glow(c, cx + sp.w / 2, shelf_floor - sp.h / 2 - lift, sp.w, sp.h * 2 / 3, 0xffd89c, 0.32);
        }
        blit(c, &sp, cx, shelf_floor - sp.h - lift, 256, (top_y, shelf_floor));
        cx += sp.w + 18;
    }

    // Hinge bar between the two displays.
    c.round_rect(fx + 60, top_y + top_h + 6, fw - 120, hinge_h - 12, 6, pal().spine);
    c.disc(fx + fw - 92, top_y + top_h + hinge_h / 2, 5, 0x6cd47a);

    // Lower screen bezel & display: console deck on a warm table with info strip.
    c.round_rect(fx - 16, bot_y - 16, fw + 32, bot_h + 32, 24, pal().keycap);
    c.rect(fx, bot_y, fw, bot_h, 0x221914);
    glow(c, fx + fw * 72 / 100, bot_y + bot_h * 30 / 100, 320, 220, 0xffcc82, 0.28);

    // Wooden desk surface.
    let desk_y = bot_y + bot_h - 168;
    let desk = top_board(fw, 64);
    blit(c, &desk, fx, desk_y, 256, (bot_y, bot_y + bot_h));

    // Lamp on the back right of the lower desk.
    let lamp = media::rescaled(Prop::Lamp.pic(), 1.25);
    blit(c, &lamp, fx + fw - lamp.w - 44, desk_y + 16 - lamp.h, 256, (bot_y, bot_y + bot_h));

    // Console on the centre-left of the desk + game cartridge/box in front.
    paint_console_sprite(c, "snes", fx + fw * 42 / 100, desk_y + 24, 340, 190);
    // Small sample game box standing left of the console.
    let (bx, by, bw, bh) = (fx + 56, desk_y - 134, 118, 152);
    c.round_rect(bx, by, bw, bh, 8, 0x2c6042);
    let art = sample_scene(96, 72);
    c.blit_scaled(&art, bx + 10, by + 12, bw - 20, 72);
    c.rect(bx + 10, by + 96, bw - 20, 12, 0xf0e8d4);
    c.rect(bx + 10, by + 118, bw - 48, 10, 0xb8ccb8);

    // Bottom info strip on the lower screen.
    let strip_y = bot_y + bot_h - 92;
    c.rect(fx + 20, strip_y, fw - 40, 74, 0x181310);
    c.rect(fx + 20, strip_y, 8, 74, stripe("snes"));
    let info_title = readable(30);
    let info_sub = readable(22);
    text.draw(c, Face::Title, info_title, fx + 44, strip_y + 34, 0xf2ece0, "Sample game");
    let meta = "12h 40m · 3 saves";
    if text.width(Face::Body, info_sub, meta) <= fw - 88 {
        text.draw(c, Face::Body, info_sub, fx + 44, strip_y + 62, 0xb8afa2, meta);
    }
}

/// Pause menu › Manual & notes (`game_table`): in-game manual viewer, guides and personal notes over a dimmed game.
pub fn game_table(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        c.clear(VOID);
        // Dimmed paused game backdrop.
        let scene = sample_scene(240, 160);
        c.blit_scaled(&scene, 0, 0, c.w, c.h);
        crate::cabinet_art::dim(c, 0, c.h, 48);

        // Header and tabs (matching `game_table::Tab::label`).
        text.draw(c, Face::Title, 52, MARGIN, 108, pal().chalk, "Manual & notes");
        text.draw_right(c, Face::Body, 28, c.w - MARGIN, 104, pal().dust, "Sample game");
        let tabs = [("Game manual", true), ("Guide", false), ("Notes", false), ("Phone", false)];
        let mut tx = MARGIN;
        for (label, active) in tabs {
            let tw = text.width(Face::Body, 26, label) + 44;
            c.round_rect(tx, 138, tw, 48, 24, if active { pal().label } else { pal().pill });
            text.draw(c, Face::Body, 26, tx + 22, 171, if active { pal().ink } else { pal().chalk }, label);
            tx += tw + 14;
        }

        // Left pane: warm scanned manual page.
        let (mx, my, mw, mh) = (MARGIN, 214, 620, 730);
        c.round_rect(mx, my, mw, mh, 14, 0xf2ead8);
        c.rect(mx + 24, my + 24, mw - 48, 52, 0x2d4878);
        text.draw(c, Face::Title, 32, mx + 40, my + 60, 0xf8f4ea, "CONTROLS & MAP");
        c.blit_scaled(&scene, mx + 24, my + 96, mw - 48, 280);
        let mut ly = my + 410;
        for k in 0..7 {
            let line_w = mw - 48 - if k % 3 == 2 { 130 } else { 0 };
            c.rect(mx + 24, ly, line_w, 16, 0x5c554a);
            ly += 38;
        }
        text.draw_right(c, Face::Body, 22, mx + mw - 24, my + mh - 24, 0x6e665a, "Page 4 / 24");

        // Right pane: personal notes + QR card for phone companion (/table).
        let (nx, nw) = (mx + mw + 36, c.w - MARGIN - (mx + mw + 36));
        c.round_rect(nx, my, nw, 430, 14, pal().pill);
        text.draw(c, Face::Title, 34, nx + 28, my + 56, pal().chalk, "Notes");
        c.rect(nx + 28, my + 74, nw - 56, 2, pal().spine);
        let notes = [
            "Boss is weak to ice.",
            "Hidden key behind the",
            "waterfall in stage 3.",
        ];
        let mut ny = my + 122;
        for line in notes {
            let fit = text.fit(Face::Body, 26, line, nw - 56);
            text.draw(c, Face::Body, 26, nx + 28, ny, pal().soft, &fit);
            ny += 44;
        }

        // Companion QR card below Notes.
        let qy = my + 458;
        let qh = mh - 458;
        c.round_rect(nx, qy, nw, qh, 14, pal().pill);
        // Stylised crisp QR pattern.
        let qs = 144;
        let (qx, qpy) = (nx + 28, qy + (qh - qs) / 2);
        c.round_rect(qx - 8, qpy - 8, qs + 16, qs + 16, 8, 0xf4f0e6);
        let cell = 12;
        for r in 0..12 {
            for col in 0..12 {
                let finder = (r < 3 && col < 3) || (r < 3 && col >= 9) || (r >= 9 && col < 3);
                let data = ((r * 7 + col * 11 + r * col) % 3) == 0;
                if finder || data {
                    c.rect(qx + col * cell, qpy + r * cell, cell, cell, 0x181614);
                }
            }
        }
        let lx = qx + qs + 28;
        text.draw(c, Face::Title, 28, lx, qy + 84, pal().chalk, "/table");
        for (i, line) in ["Read & type", "on your phone"].iter().enumerate() {
            let fit = text.fit(Face::Body, 22, line, nx + nw - lx - 16);
            text.draw(c, Face::Body, 22, lx, qy + 124 + i as i32 * 34, pal().dust, &fit);
        }

        hints(c, text, &[("L1/R1", "Page"), ("A", "Zoom"), ("B", "Back")]);
    });
}

// ---- 0.12.0 ---------------------------------------------------------------------------------------------------

/// Draws a framed card in the current style (notched pixel window in Retro, crisp rounded card in Barlow).
fn preview_card(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), radius: i32, fill: u32, border: u32) {
    if w <= 2 || h <= 2 {
        return;
    }
    if crate::retro::on() {
        crate::retro::window(c, x, y, w, h, radius.min(14), fill);
        let t = (crate::retro::U / 2).max(2);
        c.rect(x + t, y, (w - 2 * t).max(1), t, border);
        c.rect(x + t, y + h - t, (w - 2 * t).max(1), t, border);
        c.rect(x, y + t, t, (h - 2 * t).max(1), border);
        c.rect(x + w - t, y + t, t, (h - 2 * t).max(1), border);
    } else {
        let r = radius.min(w / 2).min(h / 2).max(2);
        c.round_rect(x, y, w, h, r, border);
        c.round_rect(x + 2, y + 2, (w - 4).max(1), (h - 4).max(1), (r - 2).max(1), fill);
    }
}

/// Draws a pill/button in the current style (pixel pill in Retro, smooth pill in Barlow).
fn preview_pill(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), fill: u32) {
    if w <= 1 || h <= 1 {
        return;
    }
    if crate::retro::on() {
        crate::retro::pill(c, x, y, w, h, (h / 4).min(12), fill);
    } else {
        c.round_rect(x, y, w, h, (h / 3).clamp(4, 18), fill);
    }
}

/// Draws a crisp geometric crescent moon (Screen off icon) centred at `(cx, cy)` with radius `r`.
fn paint_moon_icon(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32, back: u32) {
    let r = r.max(4);
    c.disc(cx, cy, r, color);
    c.disc(cx + (r * 2 / 5).max(2), cy - (r / 4).max(1), r, back);
}

/// Draws a crisp geometric companion action glyph (`0` Fast-forward, `1` Screenshot, `2` Mute/speaker, `3` Pause)
/// inside `(x, y, s, s)`.
fn paint_action_glyph(c: &mut Canvas, kind: usize, x: i32, y: i32, s: i32, color: u32, back: u32, muted: bool) {
    let s = s.max(8);
    let u = (s / 10).max(2);
    let tri = |c: &mut Canvas, x0: i32, w: i32| {
        let half = (s / 2).max(1);
        for row in 0..s {
            let reach = w * (half - (row - half).abs()) / half;
            if reach > 0 {
                c.rect(x0, y + row, reach, 1, color);
            }
        }
    };
    match kind {
        0 => {
            tri(c, x, s / 2);
            tri(c, x + s / 2, s / 2);
        }
        1 => {
            c.rect(x + s / 3, y + s / 8, s / 3, (s / 8).max(2), color);
            c.rect(x, y + s / 4, s, (s * 5 / 8).max(4), color);
            let r = (s / 5).max(2);
            c.disc(x + s / 2, y + s / 4 + s * 5 / 16, r + u, back);
            c.disc(x + s / 2, y + s / 4 + s * 5 / 16, (r - u / 2).max(1), color);
        }
        2 => {
            c.rect(x, y + s / 3, (s / 4).max(2), (s / 3).max(3), color);
            for i in 0..(s / 3).max(2) {
                c.rect(x + s / 4 + i, y + s / 3 - i, 1, s / 3 + 2 * i, color);
            }
            let ox = x + s * 2 / 3;
            if muted {
                let d = (s / 3).max(4);
                for i in 0..d {
                    c.rect(ox + i, y + s / 3 + i, u, u, color);
                    c.rect(ox + d - i - u.min(d), y + s / 3 + i, u, u, color);
                }
            } else {
                c.rect(ox, y + s * 3 / 8, u, (s / 4).max(2), color);
                c.rect(ox + 2 * u + 1, y + s / 4, u, (s / 2).max(4), color);
            }
        }
        _ => {
            let bw = (s / 4).max(2);
            c.rect(x + s / 5, y, bw, s, color);
            c.rect(x + s - s / 5 - bw, y, bw, s, color);
        }
    }
}

/// Draws text centred horizontally and vertically in `(x, y, w, h)` only if it fits cleanly without ellipsis.
fn draw_centred_fit(c: &mut Canvas, text: &mut Text, face: Face, px: u32, (x, y, w, h): (i32, i32, i32, i32), color: u32, label: &str) -> bool {
    let tw = text.width(face, px, label);
    if tw > w - 6 || px as i32 > h - 2 {
        return false;
    }
    let baseline = y + h / 2 + (px as i32 * 7 / 20);
    text.draw(c, face, px, x + (w - tw) / 2, baseline, color, label);
    true
}

/// Picks the largest font size in `sizes` where `label` fits inside `max_w` without ellipsis.
fn pick_fit_px(text: &mut Text, face: Face, label: &str, max_w: i32, sizes: &[u32]) -> Option<u32> {
    sizes.iter().copied().find(|&px| text.width(face, px, label) <= max_w)
}

/// Paints what the lower display shows for a chosen `While playing` mode inside `(sx, sy, sw, sh)`, always in the
/// active theme's dark palette. Used both in the upper update-tour close-up and on the real lower display during the
/// live dual-screen tour.
fn paint_lower_mode_screen(
    c: &mut Canvas,
    text: &mut Text,
    (sx, sy, sw, sh): (i32, i32, i32, i32),
    mode: crate::lower_deck::LowerPlayMode,
    full_panel: bool,
) {
    crate::type_scale::unscaled(|| paint_lower_mode_screen_unscaled(c, text, (sx, sy, sw, sh), mode, full_panel));
}

fn paint_lower_mode_screen_unscaled(
    c: &mut Canvas,
    text: &mut Text,
    (sx, sy, sw, sh): (i32, i32, i32, i32),
    mode: crate::lower_deck::LowerPlayMode,
    full_panel: bool,
) {
    use crate::lower_deck::LowerPlayMode;
    let p = pal();
    match mode {
        LowerPlayMode::Off => {
            c.rect(sx, sy, sw, sh, 0x000000);
            let r = (sh / 8).clamp(14, 48);
            let title_px = ((sh / 10) as u32).clamp(16, 38);
            let sub_px = ((sh / 16) as u32).clamp(14, 26);
            let sub_text = "The lower screen stays dark while you play.";
            let sub_lines = if sh >= 220 {
                let w = text.wrap_prose(Face::Body, sub_px, sub_text, (sw - 48).max(80));
                if w.len() <= 2 && w.iter().all(|l| text.width(Face::Body, sub_px, l) <= sw - 40) {
                    w
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            let title_h = title_px as i32 + 10;
            let sub_h = if sub_lines.is_empty() { 0 } else { 10 + sub_lines.len() as i32 * (sub_px as i32 + 10) };
            let block_h = 2 * r + 18 + title_h + sub_h;
            let top = sy + (sh - block_h) / 2;
            let moon_col = mix(p.dust, 0x000000, 90);
            paint_moon_icon(c, sx + sw / 2, top + r, r, moon_col, 0x000000);
            let title_y = top + 2 * r + 18 + title_px as i32;
            if let Some(tpx) = pick_fit_px(text, Face::Title, "Screen off", sw - 32, &[title_px, (title_px * 4 / 5).max(14), 14]) {
                let tw = text.width(Face::Title, tpx, "Screen off");
                text.draw(c, Face::Title, tpx, sx + (sw - tw) / 2, title_y, p.dust, "Screen off");
            }
            if !sub_lines.is_empty() {
                let mut ly = title_y + 16 + sub_px as i32;
                let translating = text.translating();
                text.set_translate(false);
                for line in &sub_lines {
                    let lw = text.width(Face::Body, sub_px, line);
                    text.draw(c, Face::Body, sub_px, sx + (sw - lw) / 2, ly, p.quiet, line);
                    ly += sub_px as i32 + 10;
                }
                text.set_translate(translating);
            }
        }
        LowerPlayMode::ConsoleDesk => {
            c.rect(sx, sy, sw, sh, p.void);
            let pad = (sh / 24).clamp(8, 24);
            let gap = (pad * 2 / 3).max(5);
            let ix = sx + pad;
            let iw = (sw - 2 * pad).max(40);
            let ih = (sh - 2 * pad).max(40);

            // Top bar: Deck | Manual | Trophies ... Screen off.
            let bar_h = (ih * 15 / 100).clamp(24, 52);
            let tab_px = ((bar_h as f32 * 0.46) as u32).clamp(12, 24);
            let moon_r = (bar_h / 4).clamp(5, 11);
            let off_label = "Screen off";
            let off_text_w = text.width(Face::Title, tab_px, off_label);
            let show_off_text = iw >= 340 && off_text_w + moon_r * 2 + 28 < iw * 36 / 100;
            let off_w = if show_off_text { off_text_w + moon_r * 2 + 28 } else { (bar_h * 5 / 4).max(32) };
            let off_r = (ix + iw - off_w, sy + pad, off_w, bar_h);
            preview_pill(c, off_r, p.pill);
            if show_off_text {
                paint_moon_icon(c, off_r.0 + 12 + moon_r, off_r.1 + bar_h / 2, moon_r, p.dust, p.pill);
                let lr = (off_r.0 + 16 + moon_r * 2, off_r.1, off_r.2 - 20 - moon_r * 2, bar_h);
                draw_centred_fit(c, text, Face::Title, tab_px, lr, p.chalk, off_label);
            } else {
                paint_moon_icon(c, off_r.0 + off_r.2 / 2, off_r.1 + bar_h / 2, moon_r, p.dust, p.pill);
            }
            let room_tabs = (off_r.0 - gap - ix).max(40);
            let mut tx = ix;
            for (k, name) in ["Deck", "Manual", "Achievements"].into_iter().enumerate() {
                let tw = (text.width(Face::Title, tab_px, name) + (pad * 2).clamp(16, 36)).max(bar_h * 5 / 4);
                if tx - ix + tw > room_tabs {
                    if k == 0 {
                        let r = (tx, sy + pad, room_tabs, bar_h);
                        preview_pill(c, r, p.select);
                        draw_centred_fit(c, text, Face::Title, tab_px, r, p.ink, name);
                    }
                    break;
                }
                let r = (tx, sy + pad, tw, bar_h);
                preview_pill(c, r, if k == 0 { p.select } else { p.pill });
                draw_centred_fit(c, text, Face::Title, tab_px, r, if k == 0 { p.ink } else { p.chalk }, name);
                tx += tw + gap;
            }

            // Bottom action row: Fast-forward, Screenshot, Mute, Pause menu.
            let act_h = (ih * 22 / 100).clamp(30, 86);
            let act_y = sy + sh - pad - act_h;
            let aw = (iw - 3 * gap) / 4;
            let act_px = ((act_h as f32 * 0.28) as u32).clamp(12, 22);
            let act_labels = ["Fast-forward", "Screenshot", "Mute", "Pause menu"];
            let show_act_text = act_h >= 48 && act_labels.iter().all(|l| text.width(Face::Title, act_px, l) <= aw - 10);
            let glyph_s = if show_act_text { (act_h * 38 / 100).clamp(12, 32) } else { (act_h * 52 / 100).clamp(14, 34) };
            for (k, label) in act_labels.iter().enumerate() {
                let rx = ix + k as i32 * (aw + gap);
                let r = (rx, act_y, aw, act_h);
                let lit = k == 0;
                let (fill, ink) = if lit { (p.amber, p.ink) } else { (p.pill, p.chalk) };
                preview_pill(c, r, fill);
                if show_act_text {
                    let block = glyph_s + 4 + act_px as i32;
                    let gy = r.1 + (r.3 - block) / 2;
                    paint_action_glyph(c, k, r.0 + (r.2 - glyph_s) / 2, gy, glyph_s, ink, fill, false);
                    let lr = (r.0 + 4, gy + glyph_s + 2, r.2 - 8, act_px as i32 + 6);
                    draw_centred_fit(c, text, Face::Title, act_px, lr, ink, label);
                } else {
                    paint_action_glyph(c, k, r.0 + (r.2 - glyph_s) / 2, r.1 + (r.3 - glyph_s) / 2, glyph_s, ink, fill, false);
                }
            }

            // Middle: 4 Save slot cards with thumbnails & Save/Load buttons.
            let slots_top = sy + pad + bar_h + gap;
            let slots_h = (act_y - gap - slots_top).max(32);
            let card_w = (iw - 3 * gap) / 4;
            let inset = (card_w / 18).clamp(4, 10);
            let scene = sample_scene(160, 120);
            let raised = mix(p.spine, p.chalk, 36);
            let sunk = mix(p.spine, p.void, 90);
            let btn_h_want = (slots_h * 22 / 100).clamp(16, 40);
            let name_px = ((slots_h as f32 * 0.11) as u32).clamp(11, 22);
            let show_name = slots_h >= 100;
            let bw = ((card_w - 3 * inset) / 2).max(8);
            let want_btn_px = ((btn_h_want as f32 * 0.56) as u32).clamp(11, 20);
            let btn_px = [want_btn_px, 14, 12, 11].into_iter().find(|&px| {
                btn_h_want >= 20
                    && text.width(Face::Title, px, "Save") <= bw - 4
                    && text.width(Face::Title, px, "Load") <= bw - 4
            });
            let btn_h = if btn_px.is_some() { btn_h_want } else { (slots_h * 15 / 100).clamp(10, 18) };

            for i in 0..4 {
                let cx = ix + i * (card_w + gap);
                let filled = i < 2;
                preview_card(c, (cx, slots_top, card_w, slots_h), 12, p.spine, mix(p.spine, p.chalk, 35));
                let by = slots_top + slots_h - inset - btn_h;
                let name_space = if show_name { name_px as i32 + 8 } else { 4 };
                let pic_h = (by - (slots_top + inset) - name_space - 4).max(12);
                let pic_w = (card_w - 2 * inset).max(12);
                let pic_r = (cx + inset, slots_top + inset, pic_w, pic_h);
                if filled {
                    c.blit_scaled(&scene, pic_r.0, pic_r.1, pic_r.2, pic_r.3);
                } else {
                    c.rect(pic_r.0, pic_r.1, pic_r.2, pic_r.3, mix(p.spine, p.void, 110));
                    if pic_h >= 28 && pic_w >= 64 {
                        let epx = ((pic_h / 4) as u32).clamp(12, 20);
                        draw_centred_fit(c, text, Face::Body, epx, pic_r, p.quiet, "Empty");
                    }
                }
                if show_name {
                    let sname = format!("Slot {}", i + 1);
                    let nr = (cx + inset, pic_r.1 + pic_r.3 + 2, pic_w, name_px as i32 + 6);
                    if text.width(Face::Title, name_px, &sname) <= pic_w {
                        text.draw(c, Face::Title, name_px, nr.0, nr.1 + name_px as i32, p.chalk, &sname);
                    }
                }
                let save_r = (cx + inset, by, bw, btn_h);
                let load_r = (cx + 2 * inset + bw, by, (card_w - 3 * inset - bw).max(8), btn_h);
                let (sf, si) = if filled { (raised, p.chalk) } else { (p.select, p.ink) };
                let (lf, li) = if filled { (p.select, p.ink) } else { (sunk, p.quiet) };
                preview_pill(c, save_r, sf);
                preview_pill(c, load_r, lf);
                if let Some(bpx) = btn_px {
                    draw_centred_fit(c, text, Face::Title, bpx, save_r, si, "Save");
                    draw_centred_fit(c, text, Face::Title, bpx, load_r, li, "Load");
                }
            }
        }
        LowerPlayMode::ManualNotes => {
            c.rect(sx, sy, sw, sh, p.void);
            let pad = (sh / 22).clamp(8, 28);
            let gap = (pad * 3 / 4).max(6);
            let ix = sx + pad;
            let iw = (sw - 2 * pad).max(40);
            let ih = (sh - 2 * pad).max(40);

            // Bottom reading bar matching LowerManualView.java.
            let bar_h = (ih * 14 / 100).clamp(24, 56);
            let bar_y = sy + sh - pad - bar_h;
            c.rect(sx, bar_y - gap / 2 - 1, sw, 1, mix(p.void, p.chalk, 38));

            let bar_px = ((bar_h as f32 * 0.48) as u32).clamp(12, 24);
            let next_w = (text.width(Face::Title, bar_px, "Next") + (pad * 2).clamp(16, 36)).max(bar_h * 5 / 4);
            let next_r = (ix + iw - next_w, bar_y, next_w, bar_h);
            preview_pill(c, next_r, p.select);
            draw_centred_fit(c, text, Face::Title, bar_px, next_r, p.ink, "Next");

            let tabs_room = (next_r.0 - gap - ix).max(40);
            let mut tx = ix;
            for (k, name) in ["Deck", "Manual", "Map", "Box", "Guide"].into_iter().enumerate() {
                let tw = (text.width(Face::Title, bar_px, name) + (pad * 2).clamp(14, 34)).max(bar_h);
                if tx - ix + tw > tabs_room {
                    break;
                }
                let r = (tx, bar_y, tw, bar_h);
                let active = k == 1;
                preview_pill(c, r, if active { p.select } else { p.pill });
                draw_centred_fit(c, text, Face::Title, bar_px, r, if active { p.ink } else { p.chalk }, name);
                tx += tw + gap;
            }

            // Main reading area: warm cream manual page left (~56%), dark Notes & Controls right (~44%).
            let body_y = sy + pad;
            let body_h = (bar_y - gap - body_y).max(40);
            let left_w = iw * 56 / 100;
            let right_x = ix + left_w + gap;
            let right_w = (ix + iw - right_x).max(32);

            // Left: illustrated scanned manual page on warm paper.
            c.round_rect(ix, body_y, left_w, body_h, (pad / 2).clamp(6, 16), 0xf2ead8);
            let mp = (left_w / 18).clamp(8, 24);
            let banner_h = (body_h * 14 / 100).clamp(16, 48);
            c.rect(ix + mp, body_y + mp, (left_w - 2 * mp).max(12), banner_h, 0x2d4878);
            let banner_px = ((banner_h as f32 * 0.56) as u32).clamp(11, 26);
            draw_centred_fit(
                c,
                text,
                Face::Title,
                banner_px,
                (ix + mp, body_y + mp, (left_w - 2 * mp).max(12), banner_h),
                0xf8f4ea,
                "CONTROLS & MAP",
            );
            let art_y = body_y + mp + banner_h + (mp * 2 / 3).max(4);
            let art_h = (body_h * 38 / 100).max(20);
            let scene = sample_scene(180, 120);
            c.blit_scaled(&scene, ix + mp, art_y, (left_w - 2 * mp).max(12), art_h);

            // Clean printed manual paragraphs under the illustration.
            let lines_top = art_y + art_h + (mp * 2 / 3).max(5);
            let foot_h = if body_h >= 180 { 28 } else { 10 };
            let lines_bot = body_y + body_h - mp - foot_h;
            let bar_thick = (body_h / 42).clamp(4, 12);
            let bar_step = (bar_thick * 5 / 2).max(10);
            let mut ly = lines_top;
            let mut k = 0;
            while ly + bar_thick <= lines_bot && k < 6 {
                let trim = if k % 3 == 2 { (left_w - 2 * mp) / 4 } else { 0 };
                c.rect(ix + mp, ly, (left_w - 2 * mp - trim).max(16), bar_thick, 0x6b6255);
                ly += bar_step;
                k += 1;
            }
            if body_h >= 180 {
                let ppx = if full_panel { 22 } else { ((body_h / 20) as u32).clamp(12, 20) };
                let page_lbl = "Page 4 / 24";
                if text.width(Face::Body, ppx, page_lbl) <= left_w - 2 * mp {
                    text.draw_right(c, Face::Body, ppx, ix + left_w - mp, body_y + body_h - mp, 0x6e665a, page_lbl);
                }
            }

            // Right: dark Notes & Controls companion card.
            preview_card(c, (right_x, body_y, right_w, body_h), 12, p.pill, mix(p.pill, p.chalk, 36));
            let np = (right_w / 14).clamp(10, 26);
            let head_px = ((body_h / 13) as u32).clamp(14, 32);
            let body_px = ((body_h / 18) as u32).clamp(12, 24);
            let mut ny = body_y + np + head_px as i32;
            if text.width(Face::Title, head_px, "Notes") <= right_w - 2 * np {
                text.draw(c, Face::Title, head_px, right_x + np, ny, p.chalk, "Notes");
            }
            ny += (np / 2).max(6);
            c.rect(right_x + np, ny, (right_w - 2 * np).max(8), 2, p.spine);
            ny += (np * 2 / 3).max(8);

            let note_lines = ["Boss is weak to ice.", "Hidden key behind the", "waterfall in stage 3."];
            let show_note_text = body_h >= 180
                && note_lines.iter().all(|l| text.width(Face::Body, body_px, l) <= right_w - 2 * np);
            if show_note_text {
                for line in note_lines {
                    ny += body_px as i32 + 4;
                    if ny > body_y + body_h - np {
                        break;
                    }
                    text.draw(c, Face::Body, body_px, right_x + np, ny, p.soft, line);
                    ny += (body_px as i32 / 3).max(4);
                }
            } else {
                // Compact visual note lines when the preview box is short (e.g. 1280x720).
                let lt = (body_h / 42).clamp(4, 10);
                for j in 0..3 {
                    if ny + lt > body_y + body_h - np {
                        break;
                    }
                    let lw = (right_w - 2 * np - (j % 2) * (right_w / 5)).max(16);
                    c.rect(right_x + np, ny, lw, lt, p.dust);
                    ny += lt * 5 / 2;
                }
            }

            // Lower Controls section when there is comfortable height.
            let ctrl_top = ny + (np * 4 / 3).max(16);
            if body_y + body_h - ctrl_top >= head_px as i32 * 3 {
                c.rect(right_x + np, ctrl_top - 8, (right_w - 2 * np).max(8), 2, p.spine);
                let cy = ctrl_top + head_px as i32;
                if text.width(Face::Title, head_px, "Controls") <= right_w - 2 * np {
                    text.draw(c, Face::Title, head_px, right_x + np, cy, p.chalk, "Controls");
                }
                let mut ky = cy + (np * 2 / 3).max(10);
                let kh = (body_px as i32 + 12).clamp(20, 36);
                let kw = (kh * 4 / 3).max(26);
                for cap in ["A", "B", "L1"] {
                    if ky + kh > body_y + body_h - np {
                        break;
                    }
                    preview_pill(c, (right_x + np, ky, kw, kh), p.spine);
                    text.literal(|t| {
                        draw_centred_fit(c, t, Face::Title, body_px, (right_x + np, ky, kw, kh), p.amber, cap);
                    });
                    let bar_x = right_x + np + kw + 12;
                    let bar_w = (right_x + right_w - np - bar_x).max(12);
                    c.rect(bar_x, ky + kh / 2 - 4, bar_w * 3 / 4, 8, p.dust);
                    ky += kh + 8;
                }
            }
        }
    }
}

/// Paints a sleek dual-screen handheld clamshell silhouette inside `(hx, hy, hw, hh)` with gameplay on the upper
/// screen and a miniature reflection of `mode` on the amber-highlighted lower screen. Returns the lower screen's
/// `(right_x, mid_y)` for connecting to a side-by-side close-up.
fn paint_dual_handheld_diagram(
    c: &mut Canvas,
    (hx, hy, hw, hh): (i32, i32, i32, i32),
    mode: crate::lower_deck::LowerPlayMode,
) -> (i32, i32) {
    use crate::lower_deck::LowerPlayMode;
    let p = pal();
    let shell = mix(p.pill, p.chalk, 18);
    let shell_edge = mix(p.band, p.chalk, 50);
    let hinge_h = (hh * 7 / 100).clamp(8, 22);
    let lid_h = (hh - hinge_h) * 47 / 100;
    let base_h = (hh - hinge_h - lid_h).max(24);
    let lid_w = (hw * 88 / 100).max(32);
    let lid_x = hx + (hw - lid_w) / 2;
    let lid_y = hy;
    let hinge_y = lid_y + lid_h;
    let base_y = hinge_y + hinge_h;

    // Upper clamshell lid + vivid gameplay screen.
    preview_card(c, (lid_x, lid_y, lid_w, lid_h), 14, shell, shell_edge);
    let bpad = (lid_h / 10).clamp(5, 16);
    let us = (lid_x + bpad, lid_y + bpad, (lid_w - 2 * bpad).max(16), (lid_h - 2 * bpad).max(12));
    c.rect(us.0 - 2, us.1 - 2, us.2 + 4, us.3 + 4, 0x090808);
    let scene = sample_scene(160, 100);
    c.blit_scaled(&scene, us.0, us.1, us.2, us.3);

    // Hinge bar with green LED.
    let hinge_w = (lid_w * 78 / 100).max(24);
    c.round_rect(hx + (hw - hinge_w) / 2, hinge_y + 2, hinge_w, (hinge_h - 4).max(4), (hinge_h / 2).max(2), mix(shell, 0x000000, 90));
    let led_r = (hinge_h / 4).clamp(2, 5);
    c.disc(hx + (hw + hinge_w) / 2 - led_r * 3, hinge_y + hinge_h / 2, led_r, 0x6cd47a);

    // Lower deck body (wider for subtle D-pad & ABXY wings) + amber-framed lower screen.
    preview_card(c, (hx, base_y, hw, base_h), 14, shell, shell_edge);
    let wing = (hw * 14 / 100).clamp(10, 34);
    let ls_pad = (base_h / 10).clamp(5, 14);
    let ls = (hx + wing, base_y + ls_pad, (hw - 2 * wing).max(20), (base_h - 2 * ls_pad).max(14));

    // Subtle D-pad on left wing and 4 face-button dots on right wing.
    let d_cx = hx + wing / 2;
    let d_cy = base_y + base_h / 2;
    let d_arm = (wing / 3).clamp(4, 12);
    let d_th = (d_arm * 2 / 3).clamp(2, 6);
    let ctrl_col = mix(shell, p.chalk, 55);
    c.rect(d_cx - d_arm, d_cy - d_th / 2, 2 * d_arm, d_th, ctrl_col);
    c.rect(d_cx - d_th / 2, d_cy - d_arm, d_th, 2 * d_arm, ctrl_col);
    let b_cx = hx + hw - wing / 2;
    let b_off = (wing / 4).clamp(4, 10);
    let b_r = (b_off / 2).clamp(2, 4);
    for (dx, dy) in [(0, -b_off), (0, b_off), (-b_off, 0), (b_off, 0)] {
        c.disc(b_cx + dx, d_cy + dy, b_r, ctrl_col);
    }

    // Highlighted lower mini-screen.
    let rim = (ls.3 / 28).clamp(2, 4);
    c.round_rect(ls.0 - rim, ls.1 - rim, ls.2 + 2 * rim, ls.3 + 2 * rim, 6, p.amber);
    match mode {
        LowerPlayMode::Off => {
            c.rect(ls.0, ls.1, ls.2, ls.3, 0x040405);
            paint_moon_icon(c, ls.0 + ls.2 / 2, ls.1 + ls.3 / 2, (ls.3 / 5).clamp(4, 14), mix(p.dust, 0x000000, 100), 0x040405);
        }
        LowerPlayMode::ConsoleDesk => {
            c.rect(ls.0, ls.1, ls.2, ls.3, p.void);
            let m = (ls.3 / 14).max(3);
            let g = (m / 2).max(2);
            let iw = (ls.2 - 2 * m).max(8);
            let th = (ls.3 / 7).max(4);
            c.rect(ls.0 + m, ls.1 + m, iw / 4, th, p.select);
            c.rect(ls.0 + m + iw / 4 + g, ls.1 + m, iw / 4, th, p.pill);
            c.rect(ls.0 + m + iw * 3 / 4, ls.1 + m, iw / 4, th, p.pill);
            let sy = ls.1 + m + th + g;
            let sh = (ls.3 * 46 / 100).max(8);
            let cw = (iw - 3 * g) / 4;
            for i in 0..4 {
                let sx = ls.0 + m + i * (cw + g);
                c.rect(sx, sy, cw, sh, p.spine);
                if i < 2 {
                    c.rect(sx + 2, sy + 2, (cw - 4).max(2), (sh / 2).max(3), 0x5a7fd0);
                }
                c.rect(sx + 2, sy + sh - (sh / 4).max(3), (cw - 4).max(2), (sh / 5).max(2), if i < 2 { p.select } else { p.amber });
            }
            let ay = sy + sh + g;
            let ah = (ls.1 + ls.3 - m - ay).max(4);
            for i in 0..4 {
                c.rect(ls.0 + m + i * (cw + g), ay, cw, ah, if i == 0 { p.amber } else { p.pill });
            }
        }
        LowerPlayMode::ManualNotes => {
            c.rect(ls.0, ls.1, ls.2, ls.3, p.void);
            let m = (ls.3 / 14).max(3);
            let g = (m / 2).max(2);
            let iw = (ls.2 - 2 * m).max(8);
            let bh = (ls.3 / 7).max(4);
            let body_h = (ls.3 - 2 * m - bh - g).max(8);
            let lw = iw * 56 / 100;
            c.rect(ls.0 + m, ls.1 + m, lw, body_h, 0xf2ead8);
            c.rect(ls.0 + m + 2, ls.1 + m + 2, (lw - 4).max(4), (body_h / 5).max(3), 0x2d4878);
            c.rect(ls.0 + m + 2, ls.1 + m + body_h / 4 + 2, (lw - 4).max(4), (body_h / 3).max(4), 0x5a7fd0);
            c.rect(ls.0 + m + lw + g, ls.1 + m, (iw - lw - g).max(4), body_h, p.pill);
            c.rect(ls.0 + m, ls.1 + ls.3 - m - bh, iw / 3, bh, p.select);
            c.rect(ls.0 + m + iw / 3 + g, ls.1 + ls.3 - m - bh, iw / 3, bh, p.pill);
        }
    }
    (hx + hw, ls.1 + ls.3 / 2)
}

/// Settings › Screen & sound › While playing (`while_playing`): adaptive dual-screen preview painted natively at
/// `(rx, ry, rw, rh)` showing the upper game screen + the currently selected lower-screen mode (`Off`,
/// `Console desk`, `Manual & notes`) with zero overlapping labels.
pub fn while_playing_in(c: &mut Canvas, text: &mut Text, (rx, ry, rw, rh): (i32, i32, i32, i32), mode: crate::lower_deck::LowerPlayMode) {
    if rw < 64 || rh < 64 {
        return;
    }
    let outer_border = if pal().is_light() { mix(pal().band, pal().ink, 60) } else { mix(pal().band, pal().chalk, 45) };
    palette::scoped(0, || {
        crate::type_scale::unscaled(|| {
            let p = pal();
            let frame_bg = mix(p.void, 0x0c0a09, 130);
            preview_card(c, (rx, ry, rw, rh), 20, frame_bg, outer_border);
            let pad = (rh / 18).clamp(10, 24);
            let ix = rx + pad;
            let iy = ry + pad;
            let iw = (rw - 2 * pad).max(40);
            let ih = (rh - 2 * pad).max(40);

            if rw * 100 >= rh * 155 {
                // Wide layout (1920x1080, 1280x720, 1024x768, 640x480): dual-screen clamshell left, large close-up right.
                let gap = (iw / 28).clamp(16, 36);
                let left_zone = iw * 36 / 100;
                let hh = ih;
                let hw = left_zone.min(hh * 92 / 100).max(60);
                let hx = ix + (left_zone - hw) / 2;
                let (conn_x, conn_y) = paint_dual_handheld_diagram(c, (hx, iy, hw, hh), mode);

                let right_x = ix + left_zone + gap;
                let right_w = (ix + iw - right_x).max(60);
                // Crisp amber connector arrow pointing from the handheld's lower screen to the close-up.
                let mid_x = (conn_x + right_x) / 2;
                let tri_h = (gap * 3 / 5).clamp(10, 22);
                let half = (tri_h / 2).max(1);
                for row in 0..tri_h {
                    let reach = (half - (row - half).abs()).max(0);
                    if reach > 0 {
                        c.rect(mid_x - half / 2, conn_y - half + row, reach, 1, p.amber);
                    }
                }

                // Close-up of the lower screen framed cleanly.
                let bezel = (ih / 36).clamp(4, 10);
                preview_card(c, (right_x, iy, right_w, ih), 16, 0x090808, mix(p.band, p.amber, 140));
                paint_lower_mode_screen(
                    c,
                    text,
                    (right_x + bezel, iy + bezel, (right_w - 2 * bezel).max(32), (ih - 2 * bezel).max(32)),
                    mode,
                    false,
                );
            } else {
                // Tall/square layout (720x720, 1240x1080): full-width stacked dual-screen clamshell.
                let hinge_h = (ih * 4 / 100).clamp(10, 24);
                let top_h = (ih - hinge_h) * 35 / 100;
                let bot_h = (ih - hinge_h - top_h).max(40);
                let bezel = (ih / 48).clamp(5, 12);

                // Upper screen: live game.
                let top_w = (iw * 90 / 100).max(60);
                let top_x = ix + (iw - top_w) / 2;
                preview_card(c, (top_x, iy, top_w, top_h), 16, 0x0a0909, mix(p.band, p.chalk, 50));
                let scene = sample_scene(240, 140);
                c.blit_scaled(&scene, top_x + bezel, iy + bezel, (top_w - 2 * bezel).max(20), (top_h - 2 * bezel).max(16));

                // Sleek hinge bar.
                let hy = iy + top_h;
                let hw = (top_w * 72 / 100).max(40);
                c.round_rect(ix + (iw - hw) / 2, hy + 2, hw, (hinge_h - 4).max(4), (hinge_h / 2).max(2), mix(p.pill, p.chalk, 35));
                c.disc(ix + (iw + hw) / 2 - 14, hy + hinge_h / 2, (hinge_h / 4).clamp(3, 5), 0x6cd47a);

                // Lower screen: large live view of the selected mode.
                let bot_y = hy + hinge_h;
                preview_card(c, (ix, bot_y, iw, bot_h), 16, 0x090808, mix(p.band, p.amber, 160));
                paint_lower_mode_screen(
                    c,
                    text,
                    (ix + bezel, bot_y + bezel, (iw - 2 * bezel).max(32), (bot_h - 2 * bezel).max(32)),
                    mode,
                    false,
                );
            }
        });
    });
}

/// Registry wrapper for `while_playing` (`1240 x 1080` default).
pub fn while_playing(c: &mut Canvas, text: &mut Text) {
    while_playing_in(c, text, (0, 0, c.w, c.h), crate::lower_deck::LowerPlayMode::ConsoleDesk);
}

/// Paints a crisp geometric headphone-unplug icon centred at `(cx, cy)` with radius `r`.
fn paint_headphones_icon(c: &mut Canvas, cx: i32, cy: i32, r: i32, slash: bool, card_bg: u32) {
    let p = pal();
    let r = r.max(20);
    let thick = (r / 6).clamp(4, 14);
    c.ring(cx, cy + r / 8, r, thick, p.chalk);
    // Clear lower half of headband ring so it reads cleanly as an arch.
    c.rect(cx - r - thick - 2, cy + r / 6, 2 * (r + thick + 2), r + thick + 4, card_bg);
    // Cushioned left and right earcups.
    let cw = (r * 38 / 100).clamp(10, 32);
    let ch = (r * 92 / 100).clamp(24, 76);
    let cr = (cw / 2).max(4);
    c.round_rect(cx - r - cw / 3, cy + r / 10, cw, ch, cr, p.chalk);
    c.round_rect(cx + r - cw * 2 / 3, cy + r / 10, cw, ch, cr, p.chalk);
    // Inner cushion accent.
    let pad_w = (cw / 4).max(3);
    c.rect(cx - r + cw * 2 / 3 - pad_w, cy + r / 10 + ch / 6, pad_w, ch * 2 / 3, p.dust);
    c.rect(cx + r - cw * 2 / 3, cy + r / 10 + ch / 6, pad_w, ch * 2 / 3, p.dust);
    // Small detached 3.5 mm plug below-right to make "unplugged" unmistakable at a glance.
    let px = cx + r + cw / 3 + (r / 5).max(4);
    let py = cy + r / 2 + ch / 3;
    let pw = (r / 4).clamp(6, 16);
    let ph = (r / 2).clamp(12, 32);
    c.round_rect(px, py - ph / 2, pw, ph, (pw / 3).max(2), p.dust);
    c.rect(px + pw / 3, py - ph / 2 - ph * 2 / 5, (pw / 3).max(2), ph * 2 / 5, p.amber);
    if slash {
        let span = (r * 86 / 100).max(16);
        let sw = (r / 7).clamp(5, 13);
        for i in -span..=span {
            c.rect(cx + i - sw / 2, cy + r / 4 - i - sw / 2, sw, sw, p.amber);
        }
    }
}

/// Settings › Screen & sound › Headphone pause (`headphone_pause`): adaptive preview painted natively at
/// `(rx, ry, rw, rh)` showing the full game backdrop, unplugged headphone illustration, pause/mute status and
/// volume strip cleanly proportioned to every resolution.
pub fn headphone_pause_in(c: &mut Canvas, text: &mut Text, (rx, ry, rw, rh): (i32, i32, i32, i32), on: bool) {
    if rw < 64 || rh < 64 {
        return;
    }
    let outer_border = if pal().is_light() { mix(pal().band, pal().ink, 60) } else { mix(pal().band, pal().chalk, 45) };
    palette::scoped(0, || {
        crate::type_scale::unscaled(|| {
            let p = pal();
            preview_card(c, (rx, ry, rw, rh), 20, 0x0b0a09, outer_border);
            let inset = (rh / 40).clamp(4, 10);
            let (ix, iy, iw, ih) = (rx + inset, ry + inset, (rw - 2 * inset).max(32), (rh - 2 * inset).max(32));

            // Full-bleed gameplay scene behind the overlay.
            let scene = sample_scene(240, 160);
            c.blit_scaled(&scene, ix, iy, iw, ih);
            // Dim clearly when Headphone pause is On; stay bright and live when Off.
            c.shade_rect(ix, iy, iw, ih, 0x0d0b0a, if on { 176 } else { 78 });

            // Spacious centered status card filling most of the preview cleanly.
            let card_w = (iw * 84 / 100).min(ih * 22 / 10).max(iw * 72 / 100);
            let card_h = (ih * 78 / 100).clamp(100, ih - 20);
            let card_x = ix + (iw - card_w) / 2;
            let card_y = iy + (ih - card_h) / 2;
            let card_bg = mix(p.void, 0x181412, 190);
            let card_border = if on { mix(p.band, p.amber, 130) } else { mix(p.band, p.chalk, 65) };
            preview_card(c, (card_x, card_y, card_w, card_h), 20, card_bg, card_border);

            let title_text = if on { "Headphone pause" } else { "Game sound on" };
            let sub_text = if on {
                "Audio muted · Game paused"
            } else {
                "Your game keeps playing if headphones disconnect."
            };
            let wide = card_w * 100 >= card_h * 155;

            if wide {
                // Horizontal two-column layout for wide screens (1920x1080, 1280x720, 1024x768, 640x480).
                let pad = (card_h / 10).clamp(12, 32);
                let left_w = card_w * 34 / 100;
                let r = (left_w * 28 / 100).min(card_h * 30 / 100).clamp(24, 72);
                paint_headphones_icon(c, card_x + left_w / 2 - r / 10, card_y + card_h / 2 - r / 5, r, on, card_bg);

                // Vertical divider.
                let div_x = card_x + left_w;
                c.rect(div_x, card_y + pad, 2, (card_h - 2 * pad).max(16), mix(card_bg, p.chalk, 36));

                // Right column: title + status line + volume strip.
                let tx = div_x + pad;
                let tw_max = (card_x + card_w - pad - tx).max(60);
                let t_want = ((card_h / 6) as u32).clamp(20, 46);
                let s_want = ((card_h / 10) as u32).clamp(15, 28);
                let tpx = pick_fit_px(text, Face::Title, title_text, tw_max, &[t_want, t_want * 4 / 5, 22, 18, 15]).unwrap_or(15);
                let spx = pick_fit_px(text, Face::Body, sub_text, tw_max, &[s_want, s_want * 4 / 5, 18, 15, 13]).unwrap_or(13);
                let sub_lines = if text.width(Face::Body, spx, sub_text) <= tw_max {
                    vec![crate::i18n::tr(sub_text)]
                } else {
                    text.wrap_prose_at_most(Face::Body, spx, sub_text, tw_max, 2)
                };
                let vol_h = (card_h / 5).clamp(24, 48);
                let block_h = tpx as i32 + 12 + sub_lines.len() as i32 * (spx as i32 + 8) + 18 + vol_h;
                let top = card_y + (card_h - block_h) / 2;

                // Pause/Play badge beside the title.
                let badge_s = (tpx as i32 * 7 / 10).clamp(14, 30);
                let badge_gap = (badge_s / 2).max(8);
                let title_room = (tw_max - badge_s - badge_gap).max(40);
                let tpx = pick_fit_px(text, Face::Title, title_text, title_room, &[tpx, (tpx * 4 / 5).max(14), 14]).unwrap_or(14);
                let title_base = top + tpx as i32;
                if on {
                    paint_action_glyph(c, 3, tx, title_base - badge_s + 2, badge_s, p.amber, card_bg, false);
                } else {
                    // Live play triangle.
                    let half = (badge_s / 2).max(1);
                    for row in 0..badge_s {
                        let reach = badge_s * (half - (row - half).abs()) / half;
                        if reach > 0 {
                            c.rect(tx, title_base - badge_s + 2 + row, reach, 1, p.amber);
                        }
                    }
                }
                text.draw(c, Face::Title, tpx, tx + badge_s + badge_gap, title_base, p.chalk, title_text);

                let mut sy = title_base + 14 + spx as i32;
                let translating = text.translating();
                text.set_translate(false);
                for line in &sub_lines {
                    if text.width(Face::Body, spx, line) <= tw_max {
                        text.draw(c, Face::Body, spx, tx, sy, if on { p.amber } else { p.soft }, line);
                    }
                    sy += spx as i32 + 8;
                }
                text.set_translate(translating);

                // Volume strip.
                let vy = (sy + 4).min(card_y + card_h - pad - vol_h);
                let vw = tw_max.min(480);
                preview_pill(c, (tx, vy, vw, vol_h), mix(card_bg, p.chalk, 18));
                let spk_s = (vol_h * 56 / 100).clamp(14, 28);
                paint_action_glyph(c, 2, tx + 14, vy + (vol_h - spk_s) / 2, spk_s, p.amber, mix(card_bg, p.chalk, 18), on);
                let seg_x0 = tx + 24 + spk_s;
                let seg_room = (tx + vw - 14 - seg_x0).max(40);
                let n = 10;
                let sg = (seg_room / (n * 4)).clamp(3, 10);
                let sw = ((seg_room - (n - 1) * sg) / n).max(4);
                let sh = (vol_h * 42 / 100).clamp(8, 20);
                for k in 0..n {
                    let col = if on {
                        if k < 3 { mix(p.amber, card_bg, 185) } else { mix(card_bg, p.chalk, 24) }
                    } else if k < 7 {
                        p.amber
                    } else {
                        mix(card_bg, p.chalk, 36)
                    };
                    c.round_rect(seg_x0 + k * (sw + sg), vy + (vol_h - sh) / 2, sw, sh, (sh / 3).max(2), col);
                }
            } else {
                // Vertical stack for square / tall / Pair preview boxes (720x720, 1240x1080, Pair row):
                // center the whole icon + title + subtitle + volume block vertically so tall square cards stay balanced.
                let pad = (card_h / 12).clamp(12, 32);
                let r = (card_h * 17 / 100).min(card_w * 18 / 100).clamp(24, 78);
                let tw_max = (card_w - 2 * pad).max(60);
                let t_want = ((card_h / 9) as u32).clamp(22, 52);
                let s_want = ((card_h / 15) as u32).clamp(16, 30);
                let tpx = pick_fit_px(text, Face::Title, title_text, tw_max, &[t_want, t_want * 4 / 5, 24, 20, 16]).unwrap_or(16);
                let spx = pick_fit_px(text, Face::Body, sub_text, tw_max, &[s_want, s_want * 4 / 5, 18, 15, 13]).unwrap_or(13);
                let sub_lines = if text.width(Face::Body, spx, sub_text) <= tw_max {
                    vec![crate::i18n::tr(sub_text)]
                } else {
                    text.wrap_prose_at_most(Face::Body, spx, sub_text, tw_max, 2)
                };
                let vol_h = (card_h / 9).clamp(28, 52);
                let icon_h = r * 2 + r / 6;
                let gap1 = (card_h / 16).clamp(14, 34);
                let gap2 = (card_h / 28).clamp(10, 20);
                let gap3 = (card_h / 16).clamp(16, 36);
                let sub_h = sub_lines.len() as i32 * (spx as i32 + 8);
                let block_h = icon_h + gap1 + tpx as i32 + gap2 + sub_h + gap3 + vol_h;
                let top = card_y + ((card_h - block_h) / 2).max(pad / 2);

                let icon_cy = top + r;
                paint_headphones_icon(c, card_x + card_w / 2, icon_cy, r, on, card_bg);

                let title_y = top + icon_h + gap1 + tpx as i32;
                let tw = text.width(Face::Title, tpx, title_text);
                text.draw(c, Face::Title, tpx, card_x + (card_w - tw) / 2, title_y, p.chalk, title_text);

                let mut sy = title_y + gap2 + spx as i32;
                let translating = text.translating();
                text.set_translate(false);
                for line in &sub_lines {
                    let lw = text.width(Face::Body, spx, line);
                    if lw <= tw_max {
                        text.draw(c, Face::Body, spx, card_x + (card_w - lw) / 2, sy, if on { p.amber } else { p.soft }, line);
                    }
                    sy += spx as i32 + 8;
                }
                text.set_translate(translating);

                let vw = (tw_max * 82 / 100).min(560).max(160);
                let vx = card_x + (card_w - vw) / 2;
                let vy = (sy + gap3 - 8).min(card_y + card_h - pad - vol_h);
                if vy + vol_h <= card_y + card_h - 6 {
                    preview_pill(c, (vx, vy, vw, vol_h), mix(card_bg, p.chalk, 18));
                    let spk_s = (vol_h * 56 / 100).clamp(14, 28);
                    paint_action_glyph(c, 2, vx + 14, vy + (vol_h - spk_s) / 2, spk_s, p.amber, mix(card_bg, p.chalk, 18), on);
                    let seg_x0 = vx + 24 + spk_s;
                    let seg_room = (vx + vw - 14 - seg_x0).max(40);
                    let n = 10;
                    let sg = (seg_room / (n * 4)).clamp(3, 10);
                    let sw = ((seg_room - (n - 1) * sg) / n).max(4);
                    let sh = (vol_h * 42 / 100).clamp(8, 20);
                    for k in 0..n {
                        let col = if on {
                            if k < 3 { mix(p.amber, card_bg, 185) } else { mix(card_bg, p.chalk, 24) }
                        } else if k < 7 {
                            p.amber
                        } else {
                            mix(card_bg, p.chalk, 36)
                        };
                        c.round_rect(seg_x0 + k * (sw + sg), vy + (vol_h - sh) / 2, sw, sh, (sh / 3).max(2), col);
                    }
                }
            }
        });
    });
}

/// Registry wrapper for `headphone_pause` (`1240 x 1080` default).
pub fn headphone_pause(c: &mut Canvas, text: &mut Text) {
    headphone_pause_in(c, text, (0, 0, c.w, c.h), true);
}

/// Paints the live lower-screen companion view on a dual-screen handheld while the update tour is open above.
pub fn paint_lower_tour_preview(c: &mut Canvas, text: &mut Text, preview: &crate::update_tour::LowerTourPreview) {
    use crate::lower_deck::LowerPlayMode;
    use crate::update_tour::LowerTourPreview;
    match preview {
        LowerTourPreview::WhilePlaying(LowerPlayMode::Off) => {
            palette::scoped(0, || {
                paint_lower_mode_screen(c, text, (0, 0, c.w, c.h), LowerPlayMode::Off, true);
            });
        }
        LowerTourPreview::WhilePlaying(LowerPlayMode::ConsoleDesk) => {
            // Paint the real dark companion deck live on the lower panel so the player sees the exact in-game experience.
            palette::scoped(0, || {
                use crate::companion_deck::{self as deck, Model, Page, Reading, SlotCard, Trophies};
                let scene = std::sync::Arc::new(sample_scene(240, 160));
                let now_secs = 1_760_000_000u64;
                let slots = [
                    SlotCard { filled: true, picture: Some(scene.clone()), saved_at: Some(now_secs - 180) },
                    SlotCard { filled: true, picture: Some(scene), saved_at: Some(now_secs - 3600) },
                    SlotCard::default(),
                    SlotCard::default(),
                ];
                let model = Model {
                    page: Page::Deck,
                    title: crate::i18n::tr("Sample game"),
                    slots,
                    fast_forward: false,
                    muted: false,
                    message: "Console desk".into(),
                    reading: Some(Reading::Manual),
                    trophies: Some(Trophies::Kept(crate::trophy_browser::demo_game_set(false))),
                    now_secs,
                    ..Model::default()
                };
                let touch = deck::touch_px(crate::type_scale::second_ppi(), 0.0, c.h);
                deck::paint(c, text, &model, touch, 0);
            });
        }
        LowerTourPreview::WhilePlaying(LowerPlayMode::ManualNotes) => {
            palette::scoped(0, || {
                paint_lower_mode_screen(c, text, (0, 0, c.w, c.h), LowerPlayMode::ManualNotes, true);
            });
        }
        LowerTourPreview::Companion { version, feature_id, title, detail, enabled, step, total } => {
            let paint = |c: &mut Canvas, text: &mut Text| {
                let p = pal();
                c.clear(p.void);
                let (w, h) = (c.w, c.h);

                let pad = (w.min(h) / 14).clamp(28, 72);
                let header = format!("New in pocket-ui {version}");
                text.draw(c, Face::Body, 26, pad, pad + 26, p.dust, &header);

                // Step progress dots in the top-right corner.
                if *total > 1 {
                    let dot_r = 6;
                    let dot_gap = 22;
                    let start_x = w - pad - (*total as i32 - 1) * dot_gap;
                    let cy = pad + 18;
                    for k in 0..*total {
                        let col = if k == *step { p.amber } else { mix(p.void, p.chalk, 55) };
                        c.disc(start_x + k as i32 * dot_gap, cy, if k == *step { dot_r + 1 } else { dot_r }, col);
                    }
                }

                // Centered calm companion card.
                if *feature_id == Some("headphone_pause") {
                    let card_w = (w - 2 * pad).min(1380);
                    let card_h = (h * 64 / 100).clamp(260, 680);
                    let card_x = (w - card_w) / 2;
                    let card_y = (h - card_h) / 2 + 12;
                    headphone_pause_in(c, text, (card_x, card_y, card_w, card_h), enabled.unwrap_or(true));
                    return;
                }
                let card_w = (w - 2 * pad).min(980);
                let card_h = (h * 56 / 100).clamp(240, 560);
                let card_x = (w - card_w) / 2;
                let card_y = (h - card_h) / 2 + 12;

                preview_card(c, (card_x, card_y, card_w, card_h), 24, p.pill, mix(p.band, p.chalk, 45));
                let ip = (card_w / 14).clamp(24, 56);
                let tw_max = (card_w - 2 * ip).max(120);
                let tpx = pick_fit_px(text, Face::Title, title, tw_max, &[54, 44, 36, 28]).unwrap_or(28);
                let note = detail.unwrap_or("Change any of it in Settings.");
                let nlines = text.wrap_prose_at_most(Face::Body, 26, note, tw_max, 3);
                let line_step = crate::type_scale::line(26, 10);
                let block_h = crate::type_scale::px(tpx) as i32 + 24 + nlines.len() as i32 * line_step;
                let top = card_y + (card_h - block_h) / 2;
                let tw = text.width(Face::Title, tpx, title);
                text.draw(c, Face::Title, tpx, card_x + (card_w - tw) / 2, top + crate::type_scale::px(tpx) as i32, p.chalk, title);

                let mut ny = top + crate::type_scale::px(tpx) as i32 + 26 + crate::type_scale::px(26) as i32;
                let translating = text.translating();
                text.set_translate(false);
                for line in &nlines {
                    let lw = text.width(Face::Body, 26, line);
                    text.draw(c, Face::Body, 26, card_x + (card_w - lw) / 2, ny, p.soft, line);
                    ny += line_step;
                }
                text.set_translate(translating);
            };
            if *feature_id == Some("headphone_pause") {
                palette::scoped(0, || paint(c, text));
            } else {
                paint(c, text);
            }
        }
    }
}

/// Game details › Manual & media › Spin the box (`spin_the_box_012`): a 3D sample case turned in space using the
/// real cuboid painter, with Front, Spine and Back pills beneath.
pub fn spin_the_box(c: &mut Canvas, text: &mut Text) {
    use crate::box_spin::{self, Faces, Side, Tex};
    c.clear(pal().void);
    let (fw, fh) = (260, 360);
    let scene = sample_scene(180, 130);
    let mut fpx = vec![0x22385e; (fw * fh) as usize];
    {
        let mut fc = Canvas::new(&mut fpx, fw as u32, fh as u32);
        fc.rect(0, 0, fw, 26, stripe("snes"));
        fc.blit_scaled(&scene, 20, 44, fw - 40, 190);
        fc.rect(20, 254, fw - 40, 22, 0xf2ece0);
        fc.rect(20, 290, fw - 110, 14, 0xb8c4dc);
    }
    let (sw, sh) = (36, 360);
    let mut spx = vec![0x1c2c48; (sw * sh) as usize];
    {
        let mut sc = Canvas::new(&mut spx, sw as u32, sh as u32);
        sc.rect(0, 0, sw, 40, stripe("snes"));
        sc.rect(10, 80, 16, 180, 0xf2ece0);
    }
    let mut bpx = vec![0x18253d; (fw * fh) as usize];
    {
        let mut bc = Canvas::new(&mut bpx, fw as u32, fh as u32);
        bc.blit_scaled(&scene, 20, 26, (fw - 52) / 2, 92);
        bc.blit_scaled(&scene, 32 + (fw - 52) / 2, 26, (fw - 52) / 2, 92);
        for k in 0..5 {
            bc.rect(20, 142 + k * 28, fw - 40 - (k % 2) * 50, 12, 0xc8d0e4);
        }
    }
    let faces = Faces {
        front: Tex::solid(fw, fh, fpx),
        spine: Tex::solid(sw, sh, spx),
        back: Tex::solid(fw, fh, bpx),
        edge: 0x162034,
        size: (fw as f32, fh as f32, sw as f32),
    };
    let (room, buttons) = box_spin::layout(c.w, c.h, 76, 150);
    box_spin::paint(c, &faces, room, 0.55, 0.14);
    let px = readable(28);
    for (side, (x, y, bw, bh)) in Side::ALL.into_iter().zip(buttons) {
        let on = side == Side::Front;
        c.round_rect(x, y, bw, bh, bh / 2, if on { pal().label } else { pal().pill });
        let w = text.width(Face::Body, px, side.label());
        text.draw(c, Face::Body, px, x + (bw - w) / 2, y + bh / 2 + px as i32 * 7 / 20, if on { pal().ink } else { pal().chalk }, side.label());
    }
}

/// Completed keepsake card (`game_details_pages_012`): a framed keepsake card celebrating a finished game.
pub fn keepsake_card(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let (cw, ch) = (860, 740);
    let (cx, cy) = ((c.w - cw) / 2, (c.h - ch) / 2);
    c.round_rect(cx, cy, cw, ch, 26, pal().amber);
    c.round_rect(cx + 6, cy + 6, cw - 12, ch - 12, 22, pal().label);
    c.rect(cx + 6, cy + 6, 16, ch - 12, stripe("snes"));
    let scene = sample_scene(240, 160);
    c.blit_scaled(&scene, cx + 56, cy + 56, cw - 112, 340);
    text.draw(c, Face::Body, 28, cx + 56, cy + 452, pal().label_dust, "Completed");
    text.draw(c, Face::Title, 56, cx + 56, cy + 528, pal().ink, "Sample game");
    text.draw(c, Face::Body, 28, cx + 56, cy + 592, pal().label_dust, "14h 20m · 5/5 · 12/12");
    game_card::paint_mark(c, cx + cw - 92, cy + 444, Status::Completed, pal().ink);
}

/// Pick several games (`pick_several_012`): spines with amber ticks and the bulk actions sheet beside them.
pub fn pick_several(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    text.draw(c, Face::Body, 28, MARGIN, 72, pal().amber, "3 selected");
    let games = [
        ("Sample game", "snes", true),
        ("Sample game 2", "snes", false),
        ("Sample game 3", "gba", true),
        ("Sample game 4", "gba", true),
        ("Sample game 5", "megadrive", false),
    ];
    let lw = 540;
    for (k, (name, sys, picked)) in games.iter().enumerate() {
        let y = 136 + k as i32 * 92;
        c.rect(MARGIN, y, lw, 76, if k == 0 { pal().label } else { pal().spine });
        c.rect(MARGIN, y, STRIPE, 76, stripe(sys));
        text.draw(c, Face::Title, 34, MARGIN + 34, y + 50, if k == 0 { pal().ink } else { pal().chalk }, name);
        if *picked {
            c.disc(MARGIN + lw - 40, y + 38, 18, pal().amber);
            game_card::paint_mark(c, MARGIN + lw - 40, y + 39, Status::Completed, pal().ink);
        }
    }
    let (sx, sw) = (MARGIN + lw + 36, c.w - MARGIN - (MARGIN + lw + 36));
    c.round_rect(sx, 136, sw, 460, 20, pal().pill);
    text.draw(c, Face::Title, 40, sx + 28, 198, pal().chalk, "3 games");
    for (k, act) in ["Add a label", "Add to Favourites", "Set status", "Hide from the shelf"].iter().enumerate() {
        let y = 236 + k as i32 * 82;
        if k == 0 {
            c.round_rect(sx + 16, y, sw - 32, 68, 14, pal().label);
        }
        text.draw(c, Face::Body, 30, sx + 32, y + 44, if k == 0 { pal().ink } else { pal().chalk }, act);
    }
}

/// Web companion on Android (`web_android_012`): a clean browser preview showing the library on port 8080.
pub fn web_android(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let (bx, by, bw, bh) = (MARGIN, 84, c.w - 2 * MARGIN, c.h - 168);
    c.round_rect(bx, by, bw, bh, 24, pal().pill);
    c.round_rect(bx + 24, by + 24, bw - 48, 64, 32, pal().keycap);
    text.literal(|t| {
        t.draw(c, Face::Body, 28, bx + 54, by + 66, pal().chalk, "http://handheld.local:8080");
    });
    text.draw(c, Face::Title, 48, bx + 36, by + 162, pal().chalk, "Web companion");
    let scene = sample_scene(160, 120);
    let card_w = (bw - 120) / 3;
    for k in 0..3 {
        let cx = bx + 36 + k * (card_w + 24);
        let cy = by + 204;
        c.round_rect(cx, cy, card_w, 400, 16, pal().spine);
        c.blit_scaled(&scene, cx + 16, cy + 16, card_w - 32, 210);
        c.rect(cx + 16, cy + 252, card_w - 60, 20, pal().chalk);
        c.rect(cx + 16, cy + 290, card_w - 110, 14, pal().dust);
        c.round_rect(cx + 16, cy + 336, 110, 36, 18, pal().amber);
    }
    text.draw(c, Face::Body, 28, bx + 36, by + bh - 44, pal().dust, "Settings › Connections › Web companion");
}

/// Android memory card artwork & Save backup (`android_media`): clean storage settings list preview.
pub fn android_media(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows = [
        ("Artwork storage", "microSD card >".to_string()),
        ("Save backup", "On >".to_string()),
        ("Pocket Sync", ">".to_string()),
        ("Updates", ">".to_string()),
    ];
    list_page(c, text, "System", &rows, 0, 132);
    hints(c, text, &[("B", "Back"), ("A", "Open")]);
}

/// Pause menu › Options › Bluetooth (`bluetooth`): paired audio & controllers over a paused game.
pub fn pause_bluetooth(c: &mut Canvas, text: &mut Text) {
    palette::scoped(0, || {
        paused_game(c);
        let rows = [
            ("Bluetooth", "On".to_string()),
            ("Headphones", "Connected".to_string()),
            ("Controller", "Paired".to_string()),
        ];
        list_page(c, text, "Bluetooth", &rows, 1, 160);
        hints(c, text, &[("A", "Connect"), ("B", "Back")]);
    });
}

/// Settings › Games › Move from another card (`card_import`): preview of items to copy safely.
pub fn card_import(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    let rows = [
        ("Games", "124".to_string()),
        ("Saves", "38".to_string()),
        ("BIOS", "12".to_string()),
        ("Box art", "110".to_string()),
    ];
    list_page(c, text, "Move from another card", &rows, 0, 132);
    hints(c, text, &[("A", "Copy"), ("B", "Back")]);
}

/// Night volume (`night_volume_012`): quiet evening volume strip below volume step 1.
pub fn night_volume(c: &mut Canvas, text: &mut Text) {
    c.clear(pal().void);
    text.draw(c, Face::Title, 56, MARGIN, 160, pal().chalk, "Night volume");
    let (bx, by, bw, bh) = (MARGIN, 420, c.w - 2 * MARGIN, 120);
    c.round_rect(bx, by, bw, bh, 24, pal().pill);
    let labels = ["10%", "25%", "50%"];
    let step_w = (bw - 120) / 6;
    for (k, lbl) in labels.iter().enumerate() {
        let sx = bx + 36 + k as i32 * (step_w + 14);
        c.round_rect(sx, by + 24, step_w, 72, 14, pal().amber);
        let lw = text.width(Face::Body, 28, lbl);
        text.draw(c, Face::Body, 28, sx + (step_w - lw) / 2, by + 70, pal().ink, lbl);
    }
    for k in 3..6 {
        let sx = bx + 36 + k as i32 * (step_w + 14);
        c.round_rect(sx, by + 24, step_w, 72, 14, pal().spine);
    }
}
