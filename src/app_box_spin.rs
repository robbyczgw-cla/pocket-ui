//! Part of the pocket-ui binary: the lower screen's Game box (`pocket_ui::box_spin`, Settings › Screen & sound › Lower
//! screen: Game box, docs/DUAL-SCREEN.md). While the shelf above rests on a game, the screen below shows that game's case
//! as a box in the hand: its front with the cover (`box_front`, the shelf's own case), its spine (the shelf's, with the
//! real spine photo where there is one) and its back as the game card lays it out (`game_box`, the description and the
//! screenshots), at the case's own proportions. A finger turns it; Front, Spine and Back under it turn it there.
//!
//! The pictures are made once per game and size and again when one of them arrives (a cover, a screenshot, the real
//! back); a turn only maps them. A system or a row that is no game keeps the console desk (`app_console_deck`). The
//! screen is painted while the box moves and then rests (`box_spin::Spin::wake`).
//!
//! The same box on the main screen of every handheld: Game details › Manual & media › Spin the box (`paint_inspect`,
//! the card's `game_card::Inspect` turns it with the buttons and a finger).

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::box_spin::{self, Faces, Side, Spin, Tex};
use pocket_ui::game_card_model::CardData;
use pocket_ui::gfx::Canvas;
use pocket_ui::palette::pal;
use pocket_ui::pad::Button;
use pocket_ui::text::Face;

use super::{App, Item};

/// What the box's pictures were made from: made again when any of it changes.
#[derive(Clone, PartialEq)]
struct MadeKey {
    path: PathBuf,
    room_h: i32,
    front: Option<usize>,
    spine_photo: bool,
    pictures: usize,
    back: Option<u64>,
    look: (pocket_ui::palette::Palette, pocket_ui::font_style::FontStyle, pocket_ui::i18n::Lang, u32),
}

/// The lower screen's box: its turn, its pictures and where its buttons are.
#[derive(Default)]
pub(crate) struct BoxSpin {
    pub(crate) spin: Spin,
    made: Option<(MadeKey, Rc<Faces>)>,
    /// The game's card as its back shows it: made once per game.
    data: Option<(PathBuf, CardData)>,
    /// The calm background at one size and palette.
    backdrop: Option<((i32, i32, u32, i32, i32), Vec<u32>)>,
    /// Front, Spine and Back as painted last, in the canvas's units, and that canvas's size.
    pub(crate) buttons: Option<[(i32, i32, i32, i32); 3]>,
    pub(crate) logical: (i32, i32),
    /// How often the pictures were made (tests: a turn makes none).
    pub(crate) makes: u32,
    /// How long the box itself took to paint last (`box_spin::paint`, POCKETUI_BENCH_FRAMES), and at what detail.
    pub(crate) painted_in: Duration,
    pub(crate) detail: Option<box_spin::Detail>,
}

/// The type size of the buttons' words on the lower screen.
const LABEL: u32 = 28;
/// On the main screen (Spin the box): as a page's lines, beside its hint bar.
const LABEL_MAIN: u32 = 34;

fn key_of(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    h.finish()
}

/// Advances a box spin tick when the lower display holds an active drawing surface; stops the spin cleanly without
/// scheduling 60 Hz wakeups when the surface is gone.
pub(crate) fn box_spin_tick_with(spin: &mut Spin, has_surface: bool, now: Instant) -> Option<Instant> {
    if !has_surface {
        spin.stop_for_surface_loss();
        return None;
    }
    if !spin.moving() {
        // A drag that heard nothing for long ends here (`box_spin::STALE_DRAG`).
        spin.tick(now);
    }
    spin.wake(now)
}

/// Advances Spin the box when idle so an expired stale drag (`box_spin::STALE_DRAG`) is cleaned up once instead of
/// leaving a past deadline that re-wakes the main loop continuously. Returns `(next_wake, needs_redraw)`.
pub(crate) fn inspect_tick_with(insp: &mut pocket_ui::game_card::Inspect, now: Instant) -> (Option<Instant>, bool) {
    let was_dragging = insp.spin.dragging();
    if !insp.spin.moving() {
        insp.spin.tick(now);
    }
    let ended_drag = was_dragging && !insp.spin.dragging();
    if ended_drag {
        insp.finger = false;
    }
    let moving = insp.spin.moving();
    let wake = insp.spin.wake(now).map(|t| if moving { now + Duration::from_micros(16_667) } else { t });
    (wake, moving || ended_drag)
}

impl App {
    /// True when the lower display currently holds an active surface that can receive frames.
    pub(crate) fn second_has_surface(&self) -> bool {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        return self.android_second_has_surface();
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        return self.second.is_some();
    }

    /// Settings › Screen & sound › Lower screen is Game box.
    pub(crate) fn box_spin_on(&self) -> bool {
        self.second_screen_mode() == pocket_ui::second_screen::LowerMode::GameBox
    }

    /// The game the box below is of: the deck's, when it is a game (a system or a row that is no game: None).
    pub(crate) fn box_spin_game(item: Option<Item>, path: Option<&Path>) -> Option<(Item, PathBuf)> {
        let item = item.filter(|i| matches!(i, Item::Game(..) | Item::Recent(_)))?;
        Some((item, path.filter(|p| !p.as_os_str().is_empty())?.to_path_buf()))
    }

    /// The box's turn moves on (`second_screen_tick`): when it wants the next frame. Painted while it moves on its own.
    pub(crate) fn box_spin_tick(&mut self, now: Instant) -> Option<Instant> {
        let has_surface = self.second_has_surface();
        let was_dragging = self.box_spin.spin.dragging();
        let wake = box_spin_tick_with(&mut self.box_spin.spin, has_surface, now);
        if has_surface && (self.box_spin.spin.moving() || (was_dragging && !self.box_spin.spin.dragging())) {
            if let Some(sec) = self.second.as_ref() {
                sec.window.request_redraw();
            }
        }
        wake
    }

    /// A touch on the box below at `(x, y)` in the canvas's units: it turns the box; a tap on Front, Spine or Back turns
    /// it there, a double tap elsewhere back to its front. Painted again.
    pub(crate) fn box_spin_touch(&mut self, phase: pocket_ui::touch::Phase, (x, y): (f32, f32), now: Instant) {
        let (w, h) = self.box_spin.logical;
        let bs = &mut self.box_spin;
        if let Some(tap) = bs.spin.touch(phase, (x, y), (w.max(1) as f32, h.max(1) as f32), now) {
            let hit = bs.buttons.and_then(|b| {
                Side::ALL.into_iter().zip(b).find(|(_, (bx, by, bw, bh))| {
                    x >= *bx as f32 && x < (bx + bw) as f32 && y >= *by as f32 && y < (by + bh) as f32
                })
            });
            match hit {
                Some((side, _)) => {
                    println!("second screen: the box turns to its {}", side.label().trim_end_matches('\u{200b}').to_lowercase());
                    bs.spin.turn_to(side, now);
                }
                None if tap.double => bs.spin.turn_to(Side::Front, now),
                None => {}
            }
        }
        if let Some(sec) = self.second.as_ref() {
            sec.window.request_redraw();
        }
    }

    /// The touch below was taken back (Android's ACTION_CANCEL): no drag stays held, no tap, no flick.
    pub(crate) fn box_spin_cancel(&mut self, now: Instant) {
        self.box_spin.spin.cancel(now);
        if let Some(sec) = self.second.as_mut() {
            sec.touch_cancel();
            sec.window.request_redraw();
        }
    }

    /// Entering or waking from sleep: drops held Spin the box keys, drags, and momentum so a release lost while asleep
    /// never keeps the box turning or wakes the loop while dark.
    pub(crate) fn release_spin_for_sleep(&mut self) {
        if let Some(open) = self.card.as_mut() {
            open.card.cancel_inspect_for_sleep();
        }
        self.box_spin.spin.stop_for_sleep();
    }

    /// One frame of the box of `item` (its ROM `path`) on the lower screen.
    pub(crate) fn paint_box_spin(&mut self, c: &mut Canvas, item: Item, path: &Path) {
        let now = pocket_ui::frame_clock::now();
        let mut bs = std::mem::take(&mut self.box_spin);
        bs.spin.show(Some(key_of(path)));
        bs.spin.tick(now);
        // A thumb's size where the panel's millimetres are known (as the paused deck's Continue).
        let touch = match (pocket_ui::type_scale::second_ppi(), pocket_ui::type_scale::density()) {
            (Some(_), Some(d)) => (d * pocket_ui::type_scale::BRICK_PX_PER_MM * pocket_ui::console_deck::TOUCH_MM).round() as i32,
            _ => 0,
        };
        let turn = (bs.spin.yaw(), bs.spin.pitch(), bs.spin.nearest(), bs.spin.moving() || bs.spin.dragging());
        self.paint_box_stage(c, &mut bs, item, path, (c.w, c.h), (touch, LABEL), turn);
        self.box_spin = bs;
    }

    /// The box of `item` turned `yaw` and tilted `pitch` on its calm page in the top `area` of `c`, with Front, Spine and
    /// Back under it or beside it (the side `shown` lit), at least `touch` tall, their words `label` big. The buttons are
    /// kept in `bs`. While it `moves`, a panel larger than 640x480 maps it at half detail (`box_spin::Detail`); the frame
    /// it comes to rest in is whole.
    fn paint_box_stage(&mut self, c: &mut Canvas, bs: &mut BoxSpin, item: Item, path: &Path, (w, h): (i32, i32), (touch, label): (i32, u32), (yaw, pitch, shown, moves): (f32, f32, Side, bool)) {
        let p = pal();
        let label_px = pocket_ui::type_scale::px(label) as i32;
        let widest = Side::ALL.iter().map(|s| self.text.width(Face::Body, label, s.label())).max().unwrap_or(0);
        let (room, buttons) = box_spin::layout(w, h, touch.max(label_px * 2), widest);
        let faces = self.box_spin_faces(bs, item, path, room);
        // The calm page behind: a soft light where the box is held, the box's shadow under its foot.
        let (fw, fh) = faces.as_ref().map_or((1.0, 1.0), |f| (f.size.0 / f.size.1.max(1.0), 1.0));
        let scale = faces.as_ref().map_or(room.3 as f32 / 2.0, |f| box_spin::fit(f.size, room));
        let back_key = (c.w, c.h, p.void, (fw * 100.0) as i32, scale as i32);
        if bs.backdrop.as_ref().is_none_or(|(k, _)| *k != back_key) {
            bs.backdrop = Some((back_key, backdrop(c.w, c.h, room, p.void, (fw * scale, fh * scale))));
        }
        if let Some((_, px)) = bs.backdrop.as_ref() {
            c.copy_design(0, 0, c.w as usize, px, None);
        }
        if let Some(faces) = faces {
            let n = c.n().max(1);
            let detail = if moves && box_spin::coarse_while_moving(c.w / n, c.h / n) { box_spin::Detail::Half } else { box_spin::Detail::Full };
            let t0 = Instant::now();
            box_spin::paint_at(c, &faces, room, yaw, pitch, detail);
            bs.painted_in = t0.elapsed();
            bs.detail = Some(detail);
        }
        // Front, Spine, Back: the side nearest in the selection's colour.
        let retro = pocket_ui::retro::on();
        for (side, (x, y, bw, bh)) in Side::ALL.into_iter().zip(buttons) {
            let on = side == shown;
            let fill = if on { p.select } else { p.pill };
            if retro {
                pocket_ui::retro::plain_bar(c, x, y, bw, bh, fill);
            } else {
                c.round_rect(x, y, bw, bh, (bh / 2).min(18 * c.h / 720), fill);
            }
            let word = self.text.fit(Face::Body, label, side.label(), bw - 16);
            let tw = self.text.width(Face::Body, label, &word);
            self.text.draw(c, Face::Body, label, x + (bw - tw) / 2, y + (bh + label_px) / 2 - label_px / 6, if on { p.ink } else { p.chalk }, &word);
            pocket_ui::shares::mark(["box-front", "box-spine", "box-back"][side as usize], x, y, bw, bh);
        }
        bs.buttons = Some(buttons);
        bs.logical = (c.w, c.h);
    }

    /// Game details › Manual & media › Spin the box: the open card's box on the whole screen, above the hint bar. The turn
    /// is the card's (`game_card::Inspect`): moved on to now here, painted while it moves (`inspect_wake`).
    pub(crate) fn paint_inspect(&mut self, c: &mut Canvas) {
        let now = pocket_ui::frame_clock::now();
        let Some((item, path)) = self.card.as_ref().filter(|o| o.card.inspect().is_some()).map(|o| (o.item, o.path.clone())) else { return };
        let Some(insp) = self.card.as_mut().and_then(|o| o.card.inspect_mut()) else { return };
        let was_dragging = insp.spin.dragging();
        insp.spin.tick(now);
        if was_dragging && !insp.spin.dragging() {
            insp.finger = false;
        }
        let turn = (insp.spin.yaw(), insp.spin.pitch(), insp.spin.nearest(), insp.spin.moving() || insp.spin.dragging());
        let mut bs = std::mem::take(&mut self.box_inspect);
        // Above the hint bar; the buttons as tall as two lines of their words (the page's type follows the panel's size).
        let area = (c.w, pocket_ui::kit::hint_bar_top(c.h));
        self.paint_box_stage(c, &mut bs, item, &path, area, (0, LABEL_MAIN), turn);
        self.box_inspect = bs;
        if let Some(open) = self.card.as_ref() {
            open.card.paint_inspect_hints(c, &mut self.text);
        }
    }

    /// Advances the open Spin the box when idle (cleaning up expired stale drags once), requests a redraw when moving
    /// or settling back to full detail, and returns when the main loop should wake next (None: at rest).
    pub(crate) fn inspect_tick(&mut self, now: Instant) -> Option<Instant> {
        let insp = self.card.as_mut().and_then(|o| o.card.inspect_mut())?;
        let (wake, redraw) = inspect_tick_with(insp, now);
        if redraw {
            self.request_redraw();
        }
        wake
    }

    /// When the open box wants its next frame (None: at rest, the screen sleeps).
    pub(crate) fn inspect_wake(&self, now: Instant) -> Option<Instant> {
        self.card.as_ref().and_then(|o| o.card.inspect()).and_then(|i| i.spin.wake(now))
    }

    /// A touch on the main screen while the box is open, at `(x, y)` screen pixels of a `w` x `h` screen. True when the
    /// box took it: a finger that came down above the hint bar turns the box (its moves and lift too); one on the bar
    /// is the bar's.
    pub(crate) fn inspect_touch(&mut self, phase: pocket_ui::touch::Phase, (x, y): (f32, f32), (w, h): (u32, u32), now: Instant) -> bool {
        use pocket_ui::touch::Phase;
        let (lw, lh) = self.box_inspect.logical;
        let (lw, lh) = (if lw > 0 { lw } else { w as i32 }, if lh > 0 { lh } else { h as i32 });
        // Screen pixels to the page's units (a panel painted at another size than its pixels).
        let (x, y) = (x * lw as f32 / w.max(1) as f32, y * lh as f32 / h.max(1) as f32);
        let buttons = self.box_inspect.buttons;
        let Some(insp) = self.card.as_mut().and_then(|o| o.card.inspect_mut()) else { return false };
        if phase == Phase::Down {
            insp.finger = (y as i32) < pocket_ui::kit::hint_bar_top(lh);
        }
        if !insp.finger {
            return false;
        }
        if phase == Phase::Up {
            insp.finger = false;
        }
        if let Some(side) = insp.touch(phase, (x, y), (lw as f32, lh as f32), buttons, now) {
            println!("spin the box: turns to its {}", side.label().trim_end_matches('\u{200b}').to_lowercase());
        }
        true
    }

    /// The box's six sides for `item`, made at the size it is shown in `room`: again only when a picture of it changed.
    fn box_spin_faces(&mut self, bs: &mut BoxSpin, item: Item, path: &Path, room: (i32, i32, i32, i32)) -> Option<Rc<Faces>> {
        let (system, name, _) = self.card_game(item)?;
        // The pictures at about the size the box stands on screen, so the front is mapped about one to one.
        let case_h = (room.3 as f32 * 0.82).round().max(64.0) as i32;
        self.cabinet_poll();
        let (m, look, front) = self.box_front(item, case_h);
        let photo = self.spine_photo(&system, path);
        let card_w = room.2;
        let pictures = self.card_pictures(item, card_w);
        let real_back = self.real_back(&system, path, room.2, room.3);
        let key = MadeKey {
            path: path.to_path_buf(),
            room_h: case_h,
            front: front.as_ref().map(|f| Rc::as_ptr(f) as usize),
            spine_photo: photo.is_some(),
            pictures: pictures.iter().filter(|p| p.image.is_some()).count(),
            back: real_back.as_ref().map(|b| b.fingerprint()),
            look: (pal(), self.text.style(), pocket_ui::i18n::current(), pocket_ui::type_scale::px(24)),
        };
        if let Some((k, f)) = bs.made.as_ref() {
            if *k == key {
                return Some(f.clone());
            }
        }
        let t0 = Instant::now();
        // The front: the shelf's case with its cover; a home-made front (the title on tape) for a game without box art,
        // a plain one of the case's colour while the cover is read.
        let k = case_h as f32 / m.size().front_h.max(1) as f32;
        let front = front.or_else(|| {
            let (fw, fh) = pocket_ui::media::front_size(m, k);
            self.homemade_front(item, fw, fh)
        });
        let (front_tex, fw, fh) = match front.as_deref() {
            Some(f) => (Tex::new(f.w, f.h, f.px.clone()), f.w, f.h),
            None => {
                let (fw, fh) = pocket_ui::media::front_size(m, k);
                (Tex::plain(look.color), fw.max(1), fh.max(1))
            }
        };
        let title = pocket_ui::media::printed_title(&name, item.title_is_name()).into_owned();
        let spine = self.spine_or_photo(photo.as_deref(), m, k, look, &title, 37.0 * k.max(1.0));
        let spine_tex = Tex::new(spine.w, spine.h, spine.px.clone());
        let edge = pocket_ui::cabinet::spine_color(&spine.px).unwrap_or(look.band);
        // The back: the card's back at the case's own size and proportions.
        if bs.data.as_ref().is_none_or(|(p, _)| p != path) {
            bs.data = Some((path.to_path_buf(), self.box_spin_card(&system, &name, path)));
        }
        let back_tex = {
            let data = &bs.data.as_ref().expect("just made").1;
            let console = pocket_ui::system_art::get(&system);
            let kind = pocket_ui::media::Game::of(&system, &path.to_string_lossy());
            let inputs = pocket_ui::game_box::Inputs {
                medium: m, kind, look, front: front.as_deref(), game: None, cover: None, console, back: real_back.as_deref(), back_zoom: None, moving: &[],
            };
            let mut px = vec![pal().void; (fw * fh) as usize];
            let mut canvas = Canvas::new(&mut px, fw as u32, fh as u32);
            let mut view = pocket_ui::game_box::BoxView::default();
            view.paint_back_only(&mut canvas, &mut self.text, data, &pictures, &inputs);
            Tex::solid(fw, fh, px)
        };
        let depth = spine.w as f32 * fh as f32 / spine.h.max(1) as f32;
        let faces = Rc::new(Faces { front: front_tex, spine: spine_tex, back: back_tex, edge, size: (fw as f32, fh as f32, depth.max(2.0)) });
        bs.makes += 1;
        println!("second screen: the box of {} made in {:?}", path.display(), t0.elapsed());
        bs.made = Some((key, faces.clone()));
        Some(faces)
    }

    /// The game's card as its back shows it, from what is here: the game's facts, the player's EmulationStation gamelist,
    /// RomM, a Wikipedia text already read. Nothing is fetched for it (the card above fetches when it opens).
    fn box_spin_card(&mut self, system: &str, name: &str, path: &Path) -> CardData {
        let info = self.game_info(system, path).map(|i| i.sayable());
        let mut data = self.card_data(system, name, path, info.as_ref());
        data.leave_out_unsayable();
        let article = info.as_ref().and_then(|i| i.enwiki.clone());
        let cached = article.as_ref().and_then(|t| pocket_ui::wiki_text::cached(&self.data_dir, t));
        if let Some(e) = self.gamelist.index.get(system, path) {
            pocket_ui::gamelist::fill_card(&mut data, e, cached.is_some());
            data.leave_out_unsayable();
        }
        if matches!(data.summary, pocket_ui::game_card_model::Summary::None) {
            if let Some(text) = self.romm.loaded().and_then(|r| r.catalog.as_ref()).and_then(|c| c.find(system, path)).and_then(|e| e.summary.clone()) {
                data.summary = pocket_ui::game_card_model::Summary::Romm(text);
            }
        }
        if let (Some(text), Some(title)) = (cached, article) {
            data.summary = pocket_ui::game_card_model::Summary::Wikipedia { text, title };
        }
        data
    }

    /// `--snapshot second:box:<system>:<name>[:<moves>]`: the Game box below, its moves (comma separated) played through
    /// the same touch path as a finger: `deg=<d>` and `tilt=<d>` set it straight there, `drag=<x0>-<x1>[-<y1>]` a drag
    /// across (shares of the width; down to a share of the height) lifted after it stopped, `flick=<x0>-<x1>` one let go
    /// moving, `tap=front|spine|back` its button, `double` a double tap on the box, `cancel=<x0>-<x1>` a drag the system
    /// took back, `game=<name>` the shelf moving on to another game of the system. After the moves the box runs on to
    /// rest at 60 Hz (simulated time), then it is painted.
    pub(crate) fn box_spin_snapshot(&mut self, moves: &str, item: Option<Item>, c: &mut Canvas) -> Option<Item> {
        let mut item = item;
        let t0 = Instant::now();
        let mut now = t0;
        let mut at = |ms: u64| {
            now += Duration::from_millis(ms);
            now
        };
        // The canvas's size and the buttons come from a first paint.
        let paint = |app: &mut App, c: &mut Canvas, item: Option<Item>| {
            if let Some((it, path)) = item.and_then(|i| app.card_game(i).map(|g| (i, g.2))) {
                app.paint_in_appearance(c, &mut |app, c| {
                    let panel = (c.w.max(1) as u32, c.h.max(1) as u32);
                    pocket_ui::type_scale::on_second_display(panel, panel, || app.paint_box_spin(c, it, &path));
                });
            }
        };
        paint(self, c, item);
        let (w, h) = (self.box_spin.logical.0 as f32, self.box_spin.logical.1 as f32);
        for m in moves.split(',').filter(|m| !m.is_empty()) {
            let (what, arg) = m.split_once('=').unwrap_or((m, ""));
            let nums: Vec<f32> = arg.split('-').filter_map(|v| v.parse().ok()).collect();
            use pocket_ui::touch::Phase;
            let line = |app: &mut App, from: (f32, f32), to: (f32, f32), at: &mut dyn FnMut(u64) -> Instant| {
                app.box_spin_touch(Phase::Down, (from.0 * w, from.1 * h), at(16));
                for i in 1..=8 {
                    let t = i as f32 / 8.0;
                    app.box_spin_touch(Phase::Move, ((from.0 + (to.0 - from.0) * t) * w, (from.1 + (to.1 - from.1) * t) * h), at(16));
                }
            };
            match what {
                "deg" => self.box_spin.spin.set(nums.first().copied().unwrap_or(0.0).to_radians(), self.box_spin.spin.pitch()),
                "tilt" => self.box_spin.spin.set(self.box_spin.spin.yaw(), nums.first().copied().unwrap_or(0.0).to_radians()),
                "drag" | "flick" | "cancel" => {
                    let (x0, x1) = (nums.first().copied().unwrap_or(0.3), nums.get(1).copied().unwrap_or(0.7));
                    let y1 = nums.get(2).copied().unwrap_or(0.45);
                    line(self, (x0, 0.45), (x1, y1), &mut at);
                    match what {
                        "cancel" => self.box_spin_cancel(at(4)),
                        "flick" => self.box_spin_touch(Phase::Up, (x1 * w, y1 * h), at(4)),
                        _ => {
                            let _ = at(200);
                            self.box_spin_touch(Phase::Up, (x1 * w, y1 * h), at(0));
                        }
                    }
                }
                "tap" => {
                    let i = ["front", "spine", "back"].iter().position(|s| *s == arg).unwrap_or(0);
                    if let Some((x, y, bw, bh)) = self.box_spin.buttons.map(|b| b[i]) {
                        let p = ((x + bw / 2) as f32, (y + bh / 2) as f32);
                        self.box_spin_touch(Phase::Down, p, at(16));
                        self.box_spin_touch(Phase::Up, p, at(60));
                    }
                }
                "double" => {
                    for _ in 0..2 {
                        self.box_spin_touch(Phase::Down, (0.5 * w, 0.4 * h), at(80));
                        self.box_spin_touch(Phase::Up, (0.5 * w, 0.4 * h), at(60));
                    }
                }
                "game" => {
                    let s = item.and_then(|i| match i { Item::Game(s, _) => Some(s), _ => None });
                    let next = s.and_then(|s| {
                        let g = self.systems[s].games.iter().position(|g| g.name.to_lowercase().contains(&arg.to_lowercase()))?;
                        Some(Item::Game(s, g))
                    });
                    if next.is_some() {
                        item = next;
                        // As the deck below follows the shelf: the new game's box is painted.
                        paint(self, c, item);
                    }
                }
                _ => {}
            }
            // Run on to rest at 60 Hz (an angle set straight stays as set).
            let mut rested = matches!(what, "deg" | "tilt");
            for _ in 0..if rested { 0 } else { 600 } {
                let t = at(16);
                if !self.box_spin.spin.tick(t) {
                    rested = true;
                    break;
                }
            }
            println!("box spin: after {m} the box is at {:.1} degrees, tilt {:.1}, {}", self.box_spin.spin.degrees(), self.box_spin.spin.pitch().to_degrees(), if rested { "at rest" } else { "still moving" });
        }
        // Painted twice, as a running window does: the first frame asks for the pictures, the second has them.
        paint(self, c, item);
        paint(self, c, item);
        println!("box spin: dragging {} moving {} makes {}", self.box_spin.spin.dragging(), self.box_spin.spin.moving(), self.box_spin.makes);
        item
    }
}

impl App {
    /// `--snapshot spin:<system>:<name>[:<moves>]`, step one: the card is open on its Game details; the player's keys go
    /// to Manual & media, down its rows to Spin the box and A, as a player's do (`card_input_at`). False when it did
    /// not open.
    pub(crate) fn spin_snapshot_open(&mut self, now: Instant) -> bool {
        use pocket_ui::game_card::{Action, Mode, Section};
        for b in [Button::Down, Button::Right, Button::East] {
            self.card_input_at(b, now);
        }
        for _ in 0..12 {
            let at = match self.card.as_ref().map(|o| &o.card.mode) {
                Some(Mode::Section { section: Section::Media, sel, actions }) => actions.get(*sel).copied(),
                _ => break,
            };
            if at == Some(Action::Inspect) {
                self.card_input_at(Button::East, now);
                break;
            }
            self.card_input_at(Button::Down, now);
        }
        self.card.as_ref().is_some_and(|o| o.card.inspect().is_some())
    }

    /// Step two: `moves` (comma separated) played from `now` through the same paths as a player's keys and finger, each
    /// run on to rest at 60 Hz (simulated time): `right=<ms>`, `left=`, `up=`, `down=` a direction held that long and let
    /// go, `l1`, `r1`, `a`, `b` a press, `deg=<d>` and `tilt=<d>` set it straight there, `drag=<x0>-<x1>` a finger across
    /// (shares of the width) lifted after it stopped, `flick=<x0>-<x1>` one let go moving, `tap=front|spine|back` its
    /// button. A line for each move says where it is. When the moves end (simulated).
    pub(crate) fn spin_snapshot_moves(&mut self, moves: &str, mut now: Instant) -> Instant {
        use pocket_ui::touch::Phase;
        let tick = |app: &mut App, t: Instant| app.card.as_mut().and_then(|o| o.card.inspect_mut()).is_some_and(|i| i.spin.tick(t));
        for m in moves.split(',').filter(|m| !m.is_empty()) {
            let (what, arg) = m.split_once('=').unwrap_or((m, ""));
            let nums: Vec<f32> = arg.split('-').filter_map(|v| v.parse().ok()).collect();
            let (w, h) = self.box_inspect.logical;
            let screen = (w.max(1) as u32, h.max(1) as u32);
            let mut step = |ms: u64| {
                now += Duration::from_millis(ms);
                now
            };
            let dir = match what {
                "right" => Some(Button::Right),
                "left" => Some(Button::Left),
                "up" => Some(Button::Up),
                "down" => Some(Button::Down),
                _ => None,
            };
            if let Some(b) = dir {
                let t = step(0);
                self.card_input_at(b, t);
                for _ in 0..(nums.first().copied().unwrap_or(0.0) as u64 / 16) {
                    let t = step(16);
                    tick(self, t);
                }
                let t = step(8);
                self.card_release(b, t);
            }
            match what {
                "l1" => self.card_input_at(Button::L1, step(16)),
                "r1" => self.card_input_at(Button::R1, step(16)),
                "a" => self.card_input_at(Button::East, step(16)),
                "b" => self.card_input_at(Button::South, step(16)),
                "deg" | "tilt" => {
                    if let Some(i) = self.card.as_mut().and_then(|o| o.card.inspect_mut()) {
                        let v = nums.first().copied().unwrap_or(0.0).to_radians();
                        let (yaw, pitch) = if what == "deg" { (v, i.spin.pitch()) } else { (i.spin.yaw(), v) };
                        i.spin.set(yaw, pitch);
                    }
                }
                "drag" | "flick" => {
                    let (x0, x1) = (nums.first().copied().unwrap_or(0.3), nums.get(1).copied().unwrap_or(0.7));
                    let y = 0.4 * h as f32;
                    self.inspect_touch(Phase::Down, (x0 * w as f32, y), screen, step(16));
                    for k in 1..=8 {
                        let x = (x0 + (x1 - x0) * k as f32 / 8.0) * w as f32;
                        self.inspect_touch(Phase::Move, (x, y), screen, step(16));
                    }
                    let lift = if what == "flick" { step(4) } else { step(200) };
                    self.inspect_touch(Phase::Up, (x1 * w as f32, y), screen, lift);
                }
                "tap" => {
                    let i = ["front", "spine", "back"].iter().position(|s| *s == arg).unwrap_or(0);
                    if let Some((x, y, bw, bh)) = self.box_inspect.buttons.map(|b| b[i]) {
                        let p = ((x + bw / 2) as f32, (y + bh / 2) as f32);
                        self.inspect_touch(Phase::Down, p, screen, step(16));
                        self.inspect_touch(Phase::Up, p, screen, step(60));
                    }
                }
                _ => {}
            }
            // Run on to rest at 60 Hz (an angle set straight stays as set).
            let mut rested = matches!(what, "deg" | "tilt");
            for _ in 0..if rested { 0 } else { 600 } {
                let t = step(16);
                if !tick(self, t) {
                    rested = true;
                    break;
                }
            }
            match self.card.as_ref().and_then(|o| o.card.inspect()) {
                Some(i) => println!("spin the box: after {m} the box is at {:.1} degrees, tilt {:.1}, {}", i.spin.degrees(), i.spin.pitch().to_degrees(), if rested { "at rest" } else { "still moving" }),
                None => println!("spin the box: after {m} the box is closed"),
            }
        }
        let wake = self.inspect_wake(now);
        println!("spin the box: open {} wake {}", self.card.as_ref().is_some_and(|o| o.card.inspect().is_some()), if wake.is_some() { "frames" } else { "none" });
        now
    }

    /// POCKETUI_BENCH_FRAMES on Spin the box: `n` frames of the box turning by 4 degrees each, their thread CPU time.
    /// `moving`: as it turns (a held button, held down through the frames); else each frame a still box at that angle.
    pub(crate) fn spin_bench_turn(&mut self, k: u32, moving: bool) {
        if let Some(i) = self.card.as_mut().and_then(|o| o.card.inspect_mut()) {
            i.spin.set((k as f32 * 4.0).to_radians(), 0.0);
            i.spin.keys(i8::from(moving), 0, pocket_ui::frame_clock::now());
        }
    }
}

/// The page behind the box: its colour, a soft light where the box is held, and its shadow under the foot of a box
/// `(w, h)` pixels standing front on in the middle of `room`.
fn backdrop(w: i32, h: i32, room: (i32, i32, i32, i32), void: u32, (bw, bh): (f32, f32)) -> Vec<u32> {
    let (cx, cy) = (room.0 as f32 + room.2 as f32 / 2.0, room.1 as f32 + room.3 as f32 / 2.0);
    let reach = (room.2.max(room.3) as f32 * 0.75).max(1.0);
    let lift = if pocket_ui::cabinet::luma(void) < 128 { 0xffffff } else { 0x000000 };
    let (sx, sy) = ((bw * 0.55).max(8.0), (bh * 0.045).max(4.0));
    let shadow_y = cy + bh / 2.0 + bh * 0.05;
    let mut px = vec![void; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = ((x as f32 - cx) / reach, (y as f32 - cy) / reach);
            let light = (1.0 - (dx * dx + dy * dy).sqrt()).max(0.0);
            let mut col = pocket_ui::gfx::mix(void, lift, (light * light * 26.0) as u32);
            let (ex, ey) = ((x as f32 - cx) / sx, (y as f32 - shadow_y) / sy);
            let d = ex * ex + ey * ey;
            if d < 4.0 {
                let k = (-(d * 1.2)).exp() * 0.42;
                col = pocket_ui::gfx::mix(col, 0x000000, (k * 256.0) as u32);
            }
            px[(y * w + x) as usize] = col;
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::touch::Phase;

    #[test]
    fn box_spin_tick_stops_immediately_when_surface_is_lost() {
        let t0 = Instant::now();
        let mut spin = Spin::default();
        spin.touch(Phase::Down, (100.0, 300.0), (1280.0, 960.0), t0);
        spin.touch(Phase::Move, (600.0, 320.0), (1280.0, 960.0), t0 + Duration::from_millis(20));
        spin.touch(Phase::Up, (600.0, 320.0), (1280.0, 960.0), t0 + Duration::from_millis(24));
        assert!(box_spin_tick_with(&mut spin, true, t0 + Duration::from_millis(40)).is_some(), "active flick schedules 60 Hz frame while surface exists");
        assert!(box_spin_tick_with(&mut spin, false, t0 + Duration::from_millis(56)).is_none(), "surface loss stops 60 Hz spin wakeup");
        assert!(!spin.moving() && !spin.dragging(), "surface loss clears spin momentum and drag");
        assert!(box_spin_tick_with(&mut spin, true, t0 + Duration::from_millis(72)).is_none(), "returning surface stays calm until touched again");
    }

    #[test]
    fn inspect_tick_cleans_up_stale_drag_after_3s_with_no_wake_loop() {
        use pocket_ui::game_card::{Action, Mode, Section};
        let mut card = pocket_ui::game_card::Card::new(CardData { title: "Test".into(), ..Default::default() });
        card.show_details();
        let t0 = Instant::now();
        for b in [Button::Down, Button::Right, Button::East] {
            card.press_at(b, t0);
        }
        for _ in 0..12 {
            let at = match &card.mode {
                Mode::Section { section: Section::Media, sel, actions } => actions.get(*sel).copied(),
                _ => break,
            };
            if at == Some(Action::Inspect) {
                assert_eq!(card.press_at(Button::East, t0), pocket_ui::game_card::Out::Inspect);
                break;
            }
            card.press_at(Button::Down, t0);
        }
        assert!(card.inspect().is_some(), "Spin the box opened via Manual & media");

        let insp = card.inspect_mut().unwrap();
        insp.finger = true;
        insp.touch(Phase::Down, (300.0, 300.0), (1280.0, 720.0), None, t0);
        assert!(insp.spin.dragging());

        // Before the 3 s stale-drag deadline: one future wake at the deadline, no needless redraw.
        let (wake_mid, redraw_mid) = inspect_tick_with(insp, t0 + Duration::from_secs(1));
        let deadline = wake_mid.expect("stale drag schedules one future cleanup wake");
        assert!(deadline > t0 + Duration::from_secs(3), "deadline is past 3 s");
        assert!(!redraw_mid, "still finger does not request idle redraws");

        // At the expired deadline: cleans up the stale drag once, requests one full-detail redraw, and returns None.
        let (wake_expired, redraw_expired) = inspect_tick_with(insp, deadline);
        assert!(!insp.spin.dragging(), "stale drag must be cleared once expired");
        assert!(!insp.finger, "finger flag clears with stale drag");
        assert!(redraw_expired, "one final redraw restores full detail at rest");
        assert_eq!(wake_expired, None, "at rest after stale drag expiry: no tight wake loop");

        // Subsequent idle polls stay completely asleep.
        let (wake_after, redraw_after) = inspect_tick_with(insp, deadline + Duration::from_millis(16));
        assert_eq!(wake_after, None);
        assert!(!redraw_after);
    }
}
