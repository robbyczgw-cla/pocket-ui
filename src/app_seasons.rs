//! Part of the pocket-ui binary: Settings → Look → Seasons on the Shelf and the Cabinet (`pocket_ui::seasons` places
//! the pieces, `pocket_ui::season_art` paints them).
//!
//! No work per frame (0.9 is static on purpose: weak devices already spend most of a frame on the Cabinet): the
//! season and the setting are read with the room's light (`Room::key`, a change makes the wood again once); the
//! garland or the string of lights is painted into the board's own picture when that is made (the Cabinet's top board,
//! the Shelf's plank, both kept); the pieces on the wall and on the board top are small pictures made once per layout
//! and copied each frame (a few thousand pixels).
//!
//! The pieces never cover a case, a spine, the console, the TV or text: they are placed in what is free in every state
//! of the room (`seasons::layout`): the header's text and the hints are kept clear, the TV's and the console's place
//! (the same on every shelf), and the cases (the garland stays on the board's face, so a shelf sunk behind the top
//! board is never covered). A case taken out of its shelf stands in front of what stands on the board, as the window's
//! sill did; the wall's wreath never hangs where such a case can stand (it would hang half behind it).
//!
//! Calm (06.12.2026, on the Mini V2: "the decorations jump around way too much"): what the pieces are placed
//! from is the screen and the cabinet, never the selection, the row or the scroll. The Cabinet keeps the wall clear of
//! everywhere a case out of any of its shelves can stand (`case_out_reach`), not of the current shelf's case; the Shelf
//! counts the whole plank as taken up to the header, as on a row that scrolls, so a row that fits shows the same.

use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::Pic;
use pocket_ui::season_art::{self, Patch};
use pocket_ui::seasons::{self, Layout, Mode, Rect, Season};

use super::{App, Theme};

/// How long a reading of the date holds (the season changes at midnight; the room's minute poll looks again).
const LOOK_AGAIN: Duration = Duration::from_secs(20);

/// The pieces placed for one layout and their pictures.
pub(crate) struct SeasonArt {
    pub(crate) layout: Layout,
    pub(crate) patches: Vec<Patch>,
    /// The board's top on the screen when they were placed: the patches move with the board when it moves.
    pub(crate) board_top: i32,
    /// The board's picture with the garland or the string on it, made once from the plain one (kept, so a new plain
    /// one is never mistaken for it).
    board: std::cell::RefCell<Option<(Rc<Pic>, Rc<Pic>)>>,
    /// Nothing of the patches is painted above this row (the header's text stays clear while the board moves).
    pub(crate) wall_top: i32,
    /// Placed before the TV and the console had their place (the cabinet's first frame): a guess for where they stand,
    /// so the frame is painted again once the TV knows it (`paint_cabinet`).
    pub(crate) guessed: bool,
}

impl SeasonArt {
    /// `plain` (the board's kept picture, standing at (`bx`, `by`)) with the garland or the string on it: made once.
    pub(crate) fn board(&self, plain: &Rc<Pic>, bx: i32, by: i32, h: i32) -> Rc<Pic> {
        if let Some((src, pic)) = &*self.board.borrow() {
            if Rc::ptr_eq(src, plain) {
                return pic.clone();
            }
        }
        let mut pic = (**plain).clone();
        season_art::face(&self.layout, &mut pic, bx, by, h as f32 / 768.0);
        let pic = Rc::new(pic);
        *self.board.borrow_mut() = Some((plain.clone(), pic.clone()));
        pic
    }
}

/// The seasons' part of `Room::key`: the season and setting, so a change of either makes the wood and the boards again.
pub(crate) fn key(now: Option<(Season, Mode)>) -> u64 {
    match now {
        None => 0,
        Some((season, mode)) => 1 + season as u64 * 4 + mode.index() as u64,
    }
}

/// Screen pixels a pixel of the season's art: the cases' own scale, rounded (2 on 768 lines, 3 on 960 and more).
pub(crate) fn art_k() -> i32 {
    (pocket_ui::media::shelf_scale() * 1.2).round().max(1.0) as i32
}

impl App {
    /// Settings → Look → Seasons set to `m`: kept, and the room made again with it.
    pub(crate) fn set_seasons(&mut self, m: Mode) {
        self.seasons = m;
        self.save_settings();
        self.cabinet.room.seasons = None;
        self.cabinet.room.season_art = None;
        // The look step's previews show Seasons too: made again with the new setting (the first start's Back to it).
        self.look_previews = None;
        self.request_redraw();
    }

    /// The season now and the setting, when the room shows them: the Shelf or the Cabinet, Seasons not Off, a season
    /// 0.9 knows; the look step's previews too, so a look is shown as its shelf will be.
    pub(crate) fn room_seasons(&mut self) -> Option<(Season, Mode)> {
        if self.seasons == Mode::Off || !matches!(self.theme, Theme::Shelf | Theme::Cabinet) {
            return None;
        }
        let now = Instant::now();
        match self.cabinet.room.seasons {
            Some((at, s)) if now.duration_since(at) < LOOK_AGAIN => s,
            _ => {
                let s = seasons::now().map(|season| (season, self.seasons));
                self.cabinet.room.seasons = Some((now, s));
                s
            }
        }
    }

    /// The Cabinet's pieces for a screen `w` x `h` whose top board ends at `show_bottom` (`top_h` high), the free wall
    /// starting at `wall_top`, the hints at `hint_top`: placed once per such layout.
    pub(crate) fn cabinet_season(&mut self, w: i32, h: i32, show_bottom: i32, top_h: i32, wall_top: i32, hint_top: i32, rail: Option<i32>) -> Option<Rc<SeasonArt>> {
        let (season, mode) = self.room_seasons()?;
        let k = art_k();
        // The TV's and the console's place (the same on every shelf, `paint_cabinet_tv`): from the console's left edge, or
        // the TV's when no console stands there; before the first frame painted it, the right 56 % of the screen.
        let tv = &self.cabinet.tv;
        // The look step's sample cabinet has no TV (`paint_cabinet_tv`): no place to wait for, none kept free.
        let no_tv = self.sample_cover.is_some();
        // (or placed for another screen size, before a resize: the frame is painted again the same way once it has its place)
        let guessed = !no_tv && ((tv.console_place.is_none() && tv.place.is_none() && tv.left.is_none()) || tv.placed_for != (w, h));
        let reserve = tv.console_place.map(|c| c.0).or(tv.place.map(|p| p.0)).or(tv.left).unwrap_or((w as f32 * 0.44) as i32) - (12.0 * h as f32 / 768.0) as i32;
        let s = h as f32 / 768.0;
        let board_top = show_bottom - top_h;
        // The era room's own pieces (its lamp on the top board, `era_cabinet_taken`) and its rail (a wreath hangs wholly
        // above or under it, never across), and the case out of the shelf's place (below): a piece there would hide behind
        // it, so it moves aside, one step smaller, or is left out (the art reviews of 06.12.2026).
        let mut keep_clear = self.era_cabinet_taken();
        if let Some(y) = rail {
            keep_clear.push((super::app_cabinet::CAB_X, y - (10.0 * s) as i32, w - 2 * super::app_cabinet::CAB_X, (26.0 * s) as i32));
        }
        // Where a case out of any shelf can stand (`case_out_reach`: the same for every shelf and every case), with room for
        // its shadow, down to the board top: the wall's wreath always keeps clear of it (else it is left out), the board's
        // pieces stand there all the same and the case passes in front (`seasons::Room::soft`). Never the current shelf's or
        // case's own place: that moved the pieces with the selection.
        let soft: Vec<Rect> = self
            .case_out_reach(w, show_bottom)
            .map(|(x, y, cw, ch)| {
                let gap = (16.0 * s) as i32;
                Rect::new(x - gap, y - gap, cw + 2 * gap, ch + gap)
            })
            .into_iter()
            .collect();
        // The TV takes its column up to the header; the console beside it only its own height over the board (the wall over
        // it is free: the wreath may hang there, between the case out and the TV). From x and heights only, so a board
        // still sliding into place lays out the same.
        let gap = (12.0 * s) as i32;
        let tv_cols = match (tv.console_place, tv.place) {
            _ if no_tv => Vec::new(),
            (Some((cx, _, _, ch)), Some((px, _, _, _))) => vec![
                Rect::new(cx - gap, board_top - ch - 2 * gap, px - cx + gap, ch + 2 * gap + top_h),
                Rect::new(px - gap, 0, w - px + gap, show_bottom),
            ],
            _ => vec![Rect::new(reserve, 0, w - reserve, show_bottom)],
        };
        let mut parts = vec![season as i64, mode.index() as i64, w as i64, h as i64, show_bottom as i64, top_h as i64, wall_top as i64, hint_top as i64, k as i64, pocket_ui::palette::pal().void as i64, reserve as i64];
        parts.extend(tv_cols.iter().flat_map(|r| [r.x as i64, r.y as i64, r.w as i64, r.h as i64]));
        parts.extend(keep_clear.iter().flat_map(|&(x, y, ew, eh)| [x as i64, y as i64, ew as i64, eh as i64]));
        parts.extend(soft.iter().flat_map(|r| [r.x as i64, r.y as i64, r.w as i64, r.h as i64, 1]));
        // a guess is never taken for the real place, even where both give the same edge
        parts.push(guessed as i64);
        let key = hash(&parts);
        if let Some((kk, art)) = &self.cabinet.room.season_art {
            if *kk == key {
                return Some(art.clone());
            }
        }
        let room = seasons::Room {
            cabinet: true,
            x0: super::app_cabinet::CAB_X,
            x1: w - super::app_cabinet::CAB_X,
            board_top,
            face_bottom: show_bottom,
            // the board seen a little from above: what stands on it has its foot 12 lines into its top (`board_y`)
            stand: board_top - 6,
            wall_top,
            k,
            s,
            taken: tv_cols
                .into_iter()
                .chain([Rect::new(0, 0, w, wall_top), Rect::new(0, hint_top, w, h - hint_top)])
                .chain(keep_clear.iter().map(|&(x, y, ew, eh)| Rect::new(x, y, ew, eh)))
                .collect(),
            soft,
            hang: None,
        };
        let layout = seasons::layout(&room, season, mode, &|p| {
            let pic = season_art::piece_pic(p, 1);
            (pic.w, pic.h)
        });
        // the light of the pieces stays on the wall; on the board it is in the board's own picture (`season_art::face`)
        let patches = season_art::patches(&layout, s, board_top, &room.taken);
        let art = Rc::new(SeasonArt { layout, patches, board_top, board: Default::default(), wall_top, guessed });
        self.cabinet.room.season_art = Some((key, art.clone()));
        Some(art)
    }

    /// The Shelf look's pieces for a screen `w` x `h` with its plank from `x0` to `x1` at `floor` (`board_h` thick, the
    /// selection's bar `bar` high on it), the header from `top` up, the hints at `hint_top`: all of them the same on every
    /// row. Everything over the plank counts as taken up to the header (a row that scrolls fills it, the shown front and its
    /// words stand over it; what a row that fits leaves free is not free on the next row), so the string of lights on the
    /// plank's edge is what the Shelf shows, on every row the same (06.12.2026: the wreath came and went, and moved, with
    /// the row's length and its tallest case).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shelf_season(&mut self, w: i32, h: i32, x0: i32, x1: i32, floor: i32, board_h: i32, bar: i32, top: i32, hint_top: i32) -> Option<Rc<SeasonArt>> {
        let (season, mode) = self.room_seasons()?;
        let k = art_k();
        let key = hash(&[season as i64, mode.index() as i64, w as i64, h as i64, x0 as i64, x1 as i64, floor as i64, board_h as i64, bar as i64, top as i64, hint_top as i64, k as i64, 8, pocket_ui::palette::pal().void as i64]);
        if let Some((kk, art)) = &self.cabinet.room.season_art {
            if *kk == key {
                return Some(art.clone());
            }
        }
        let s = h as f32 / 768.0;
        let room = seasons::Room {
            cabinet: false,
            x0,
            x1,
            // the string runs under the selection's white bar
            board_top: floor + bar,
            face_bottom: floor + board_h,
            stand: floor,
            wall_top: top,
            k,
            s,
            taken: vec![Rect::new(0, 0, w, top), Rect::new(x0, top, x1 - x0, floor - top), Rect::new(0, hint_top, w, h - hint_top)],
            soft: Vec::new(),
            // A face under 8 screen pixels (640x480, drawn at two canvas pixels a screen pixel) shows the
            // bulbs as a row of dots: the string hangs from the plank's lower edge there, above the hint bar.
            hang: {
                let px = pocket_ui::scaled_layout::step() as i32;
                ((board_h - bar) / px.max(1) < 8).then_some((hint_top, px))
            },
        };
        let layout = seasons::layout(&room, season, mode, &|p| {
            let pic = season_art::piece_pic(p, 1);
            (pic.w, pic.h)
        });
        let patches = season_art::patches(&layout, s, floor, &room.taken);
        let art = Rc::new(SeasonArt { layout, patches, board_top: floor, board: Default::default(), wall_top: top, guessed: false });
        self.cabinet.room.season_art = Some((key, art.clone()));
        Some(art)
    }
}

/// The pieces on the wall and the board top, with the board's top now at `board_top` (it moves when the showcase
/// opens): the patches move with it.
pub(crate) fn paint_patches(c: &mut pocket_ui::gfx::Canvas, art: &SeasonArt, board_top: i32, record: bool) {
    let dy = board_top - art.board_top;
    // `--snapshot seasons-walk:…` (below): where this frame painted every piece, the garland and the string included.
    WALK_SEEN.with(|w| {
        if let Some(seen) = w.borrow_mut().as_mut() {
            *seen = format!("{:?} dy={dy} wall={}", art.layout.items, art.wall_top);
            // the wreath with its ribbon, on the screen this frame, and the board's top it was placed for
            let wreath = art.layout.items.iter().find_map(|p| match *p {
                pocket_ui::seasons::Placed::Ribbon { ny, x, w, y, k, .. } => {
                    let piece = art.layout.items.iter().find_map(|q| match *q {
                        pocket_ui::seasons::Placed::Sprite { piece: piece @ (pocket_ui::seasons::Piece::Wreath | pocket_ui::seasons::Piece::WreathSmall), .. } => Some(piece),
                        _ => None,
                    })?;
                    let h = pocket_ui::season_art::piece_pic(piece, k).h;
                    Some((x, ny + dy, w, y + h - ny))
                }
                _ => None,
            });
            WALK_WREATH.with(|r| *r.borrow_mut() = (wreath, art.board_top));
            WALK_HINT.with(|h| h.set(pocket_ui::kit::hint_bar_top(c.h)));
        }
    });
    for p in &art.patches {
        pocket_ui::cabinet_art::blit(c, &p.pic, p.x, p.y + dy, 256, (art.wall_top, c.h));
    }
    if record && pocket_ui::scene_check::recording() {
        // `scene_check` (the Cabinet's; the Shelf records in its tiles' coordinates): the wreath hangs on the wall (a case taken out passes in front, ", out"), what stands on the
        // board stands on it (not solid: a case taken out stands in front of it), the garland and the string are in the
        // board's picture.
        use pocket_ui::scene_check::{self as sc, Rests};
        use pocket_ui::seasons::{Piece, Placed};
        sc::set_origin(0, 0);
        let wall_top = art.layout.items.iter().filter_map(|p| if let Placed::Ribbon { ny, .. } = p { Some(*ny) } else { None }).min();
        if let Some(top) = wall_top {
            sc::wall("the wall behind the season's wreath", 0, top + dy - 2, c.w, board_top, Some(", out"));
        }
        for p in &art.layout.items {
            if let Placed::Sprite { piece, x, y, k } = *p {
                let pic = pocket_ui::season_art::piece_pic(piece, k);
                match piece {
                    Piece::Wreath | Piece::WreathSmall => sc::put("the season's wreath", x, y + dy, pic.w, pic.h, Rests::Hung, true),
                    Piece::Bow => {}
                    _ => sc::put(format!("the season's {piece:?}"), x, y + dy, pic.w, pic.h, Rests::Settled, false),
                }
            }
        }
    }
}

/// What `paint` painted of the season, as `seasons-walk`'s `decor=` says it ("none": nothing), for a test's report line.
pub(crate) fn decor_painted(paint: impl FnOnce()) -> String {
    let before = WALK_SEEN.with(|s| s.replace(Some("none".into())));
    paint();
    WALK_SEEN.with(|s| s.replace(before)).unwrap_or_default()
}

fn hash(v: &[i64]) -> u64 {
    v.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3))
}

thread_local! {
    /// While a `seasons-walk` snapshot runs: what the last frame painted of the season (`paint_patches`), "none" before.
    static WALK_SEEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The same frame's wreath with its ribbon (x, y, w, h on the screen, None: no wreath) and the board top it was placed for.
    static WALK_WREATH: std::cell::RefCell<(Option<(i32, i32, i32, i32)>, i32)> = const { std::cell::RefCell::new((None, 0)) };
    /// The same frame's hint bar top (what stands under it is not seen).
    static WALK_HINT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

impl App {
    /// `--snapshot seasons-walk:<shelf|cabinet>:<keys>` (tests/seasons_calm.rs, the review clips): Home in that look, then
    /// every key of `keys` pressed as on the pad (`r` `l` `u` `d` Right Left Up Down, `L` `R` the shoulders, `a` `b`, `.` none)
    /// and the frames after it painted as the device paints them, about 60 a second for `POCKETUI_SEASONS_WALK_MS` (500 ms)
    /// after each key, so the case coming out, the shelf gliding and the next shelf coming up are all seen. Prints a line a
    /// frame: `seasons-walk frame=<n> key=<k> ms=<since the key> home=<1: Home's shelf or cabinet painted it>
    /// hint=<the hint bar's top> wreath=<x,y,w,h of the wreath with its ribbon, or -> out=<the selected case's front, Cabinet, or -> reach=<where a case
    /// out of any shelf can stand, Cabinet, or -> decor=<where every piece of the season was painted, or none>`;
    /// `POCKETUI_SEASONS_WALK_DIR=<dir>` also writes each frame there (`<n>.png`).
    pub(crate) fn seasons_walk_snapshot(&mut self, rest: &str, w: u32, h: u32) {
        use pocket_ui::pad::Button;
        let (look, keys) = rest.split_once(':').unwrap_or((rest, ""));
        let sys = std::env::var("POCKETUI_SEASONS_WALK_SYSTEM").unwrap_or_else(|_| "snes".into());
        self.shelf_snapshot(&format!("{sys}:{}", if look == "cabinet" { "cabinet" } else { "shelf" }));
        if look == "cabinet" {
            // As `cabinet_snapshot`: the cabinet starts on the list looks' first entry (Continue), its pictures read at once.
            self.sel = super::Item::first_row(&self.items);
            self.prev_sel = self.sel;
        }
        let dir = std::env::var("POCKETUI_SEASONS_WALK_DIR").ok().filter(|d| !d.is_empty());
        if let Some(d) = &dir {
            let _ = std::fs::create_dir_all(d);
        }
        let span = Duration::from_millis(std::env::var("POCKETUI_SEASONS_WALK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(500));
        let mut buf = vec![0u32; (w * h) as usize];
        WALK_SEEN.with(|s| *s.borrow_mut() = Some("none".into()));
        let mut n = 0u32;
        // Advance the animation clock synthetically in 60 Hz steps (no wall-clock sleep)
        // so every frame of case pull, shelf glide and scroll paints identically at full speed.
        let mut clock = pocket_ui::frame_clock::hold();
        let step = Duration::from_micros(16_667);
        // First Home settled, then each key and the frames after it.
        for key in std::iter::once('-').chain(keys.chars()) {
            pocket_ui::frame_clock::freeze(clock);
            let b = match key {
                'r' => Some(Button::Right),
                'l' => Some(Button::Left),
                'u' => Some(Button::Up),
                'd' => Some(Button::Down),
                'L' => Some(Button::L1),
                'R' => Some(Button::R1),
                'a' => Some(super::CONFIRM),
                'b' => Some(super::CANCEL),
                _ => None,
            };
            if let Some(b) = b {
                self.press(b);
                self.held = None;
            }
            let at = clock;
            let mut k = 0u32;
            loop {
                let elapsed = step * k;
                clock = at + elapsed;
                pocket_ui::frame_clock::freeze(clock);
                let ms = elapsed.as_millis();
                WALK_SEEN.with(|s| *s.borrow_mut() = Some("none".into()));
                WALK_WREATH.with(|r| *r.borrow_mut() = (None, 0));
                self.paint(&mut super::snap_canvas(&mut buf, w, h));
                let seen = WALK_SEEN.with(|s| s.borrow().clone()).unwrap_or_default();
                // whether the frame is Home's shelf or cabinet (a key may lead off it: Up past the top shelf)
                let home = self.painted == super::app_where::Painter::Home && matches!(self.screen, super::Screen::Home | super::Screen::Games(_));
                let (wreath, board_top) = WALK_WREATH.with(|r| *r.borrow());
                // (the board top is known only from a frame that painted the season: none, no reach either)
                let (out, reach) = if look == "cabinet" && wreath.is_some() { self.case_out_rects(w as i32, board_top) } else { (None, None) };
                let rect = |r: Option<(i32, i32, i32, i32)>| r.map_or("-".to_string(), |(x, y, w, h)| format!("{x},{y},{w},{h}"));
                println!("seasons-walk frame={n} key={key} ms={ms} home={} hint={} wreath={} out={} reach={} decor={seen}", home as u8, WALK_HINT.with(|h| h.get()), rect(wreath), rect(out), rect(reach));
                if let Some(d) = &dir {
                    super::write_png(&buf, w, h, &format!("{d}/{n:04}.png"));
                }
                n += 1;
                if elapsed >= span {
                    clock += step;
                    break;
                }
                k += 1;
            }
        }
        pocket_ui::frame_clock::thaw();
        WALK_SEEN.with(|s| *s.borrow_mut() = None);
    }
}

impl App {
    /// Your look's picture: the player's Home in look `v` of `Theme::ALL`, as Settings › Look previews it. All four are
    /// painted at once (`render_look_previews`) and kept while the tour asks for another one.
    fn tour_look_preview(&mut self, v: usize) -> Option<pocket_ui::image::Image> {
        self.refresh_look_previews();
        self.look_previews.as_ref().and_then(|(all, _)| all.get(v).cloned())
    }

    /// The update tour's picture of choice `i` with value `v` (`update_tour::LIVE`): Seasons set to it, Home as it is now
    /// painted at the screen's size by the shelf's own code, in the look, style, appearance and library in use, so the
    /// picture is exactly what the shelf will show; None in a look Seasons doesn't decorate (Split, Easy) and outside the
    /// seasons 0.9 knows, where Home shows nothing for any value (the registry's picture then, with its "Preview: On").
    /// Made once per value when the choice comes to it (a frame's work, then kept by the tour). Only the page is painted
    /// (`paint_home_page`), not what Home tells once (a save conflict, a power-off note): those wait for the real Home.
    pub(crate) fn tour_live_preview(&mut self, i: usize, v: usize) -> Option<pocket_ui::image::Image> {
        let id = pocket_ui::features::FEATURES.get(i)?.id;
        if id == "look_100" {
            return self.tour_look_preview(v);
        }
        if id != "seasons" || !matches!(self.theme, Theme::Shelf | Theme::Cabinet) || self.screen != super::Screen::Home || seasons::now().is_none() {
            return None;
        }
        let mode = Mode::from_index(v as u8);
        let was = self.seasons;
        let set = |app: &mut App, m: Mode| {
            if app.seasons != m {
                app.seasons = m;
                app.cabinet.room.seasons = None;
                app.cabinet.room.season_art = None;
            }
        };
        set(self, mode);
        // The shelf at rest, its touch targets and glides left as they are for the real frames after the tour.
        let hits = std::mem::take(&mut self.hits);
        let motion = std::mem::take(&mut self.motion);
        let (toast, notice) = (self.toast.take(), self.notice.take());
        let (w, h) = self.screen_size();
        let mut buf = vec![0u32; (w * h) as usize];
        // `POCKETUI_TOUR_LIVE_REPORT=1` (tests/seasons_calm.rs): where the picture's pieces are, as `seasons-walk` says it.
        let report = std::env::var_os("POCKETUI_TOUR_LIVE_REPORT").is_some();
        let walking = WALK_SEEN.with(|s| s.borrow().clone());
        if report {
            WALK_SEEN.with(|s| *s.borrow_mut() = Some("none".into()));
        }
        {
            let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
            // As `App::paint` has it: the Shelf look in the column on a wide Linux screen (`app_column`), as the look step does.
            let page = |app: &mut App, c: &mut pocket_ui::gfx::Canvas| {
                app.paint_home_page(c, true, false);
            };
            if self.theme == Theme::Shelf && !super::app_column::shelf_fills_width() {
                self.in_column(&mut c, page);
            } else {
                page(self, &mut c);
            }
        }
        if report {
            let seen = WALK_SEEN.with(|s| std::mem::replace(&mut *s.borrow_mut(), walking)).unwrap_or_default();
            println!("tour-live value={v} decor={seen}");
        }
        set(self, was);
        self.hits = hits;
        self.motion = motion;
        (self.toast, self.notice) = (toast, notice);
        Some(pocket_ui::image::Image { w, h, px: buf })
    }
}
