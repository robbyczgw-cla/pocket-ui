//! Part of the pocket-ui binary: Shelf space's crate in the Shelf look (`pocket_ui::shelf_space`, laid out by
//! `pocket_ui::crate_scene`). The crate is a screen of its own (`Screen::Crate`, "Crate" on Home): the games not on the
//! shelf stand in cardboard boxes on the floor, one box or more per system, the selected one pulled up out of its box
//! and shown large above them as the shelf shows its selection. A takes it out: with a free place on the shelf it goes
//! straight up onto it; with the shelf full the room shows the shelf over the boxes, the player picks the game that goes
//! into the crate for it, and the two swap places (`Swap`), each case carried from where it stood to where it goes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::{self as art, Pic};
use pocket_ui::crate_scene::{self, Case, Laid};
use pocket_ui::palette::*;
use pocket_ui::scene_check::{self, Rests};
use pocket_ui::shelf_space::ShelfSpace;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::app_cabinet::{shelf_layout, show_k, ShelfLayout};
use super::{App, Button, Item, Screen, CANCEL, CONFIRM};

/// Settings → Look's row (`Opens::ShelfSpace`).
pub(crate) const SHELF_SPACE_ROW: &str = "Shelf space";
/// The line under it.
pub(crate) const SHELF_SPACE_LINE: &str = "Only so many games on the shelf, the rest in a crate under it. Against the backlog.";

/// The Shelf look's tallest case (`app_cabinet::TALLEST`).
const TALLEST: f32 = 120.0;

/// The crate's state on screen.
#[derive(Default)]
pub(crate) struct CrateUi {
    /// The crate row's scroll (row pixels at the view's left edge).
    scroll: f32,
    /// Choosing the game that goes into the crate for `Pick::inn` (the shelf is full).
    pub(crate) pick: Option<Pick>,
    /// Two cases on their way.
    pub(crate) swap: Option<Swap>,
    /// Box pictures made for a width and scale: (back, front).
    pics: Vec<((i32, i32), (Rc<Pic>, Rc<Pic>))>,
    /// The crate row's scale (`crate_scene::row_scale`) and everything it was worked out from (`RowKey`).
    scale: Option<(RowKey, f32)>,
    /// The boxes painted in the last frame, (x, w) on the screen in the row's order, the view's ends they stand
    /// between, how many boxes the row has, whether one of them reaches past the view's right end, and whether the row
    /// was at rest (every box whole, the one peeking in from the right, or left out): what the physics check
    /// (`crate_rests`) and `crate:<row>:boxes` hold against the edges (`rest_boxes`).
    painted: Vec<(i32, i32)>,
    edges: (i32, i32),
    boxes: usize,
    more: bool,
    rest: bool,
}

/// The boxes painted at rest (`painted`, (x, w) in the row's order) between the view's ends `(l, r)`: the ones an edge
/// cuts other than the last one peeking in from the right end (`crate_scene::peeking`), how many stand in the one
/// before them, and how much of the view's width they cover, in per cent.
fn rest_boxes(painted: &[(i32, i32)], (l, r): (i32, i32)) -> (Vec<(i32, i32)>, usize, i32) {
    let n = painted.len();
    let cut = painted
        .iter()
        .enumerate()
        .filter(|&(k, &(x, w))| {
            let whole = x >= l && x + w <= r;
            let peek = k + 1 == n && x >= l && x < r && x + w > r;
            !whole && !peek
        })
        .map(|(_, b)| *b)
        .collect();
    let overlaps = painted.windows(2).filter(|p| p[1].0 < p[0].0 + p[0].1).count();
    let cover: i32 = painted.iter().map(|&(x, w)| ((x + w).min(r) - x.max(l)).max(0)).sum();
    (cut, overlaps, cover * 100 / (r - l).max(1))
}

/// What the crate row's scale depends on: the boxes' groups, each case's medium and whether its game is frozen (its
/// size, `case_at`), the shelf's scale and the template pixel's (their bits), and the view's width.
type RowKey = (Vec<usize>, Vec<(pocket_ui::media::Medium, bool)>, u32, u32, i32);

/// A case of `m` standing at `g` screen pixels a template pixel as `App::stand_pic` makes it, without making it: its
/// spine's picture (`media::spine_pic_size`), and a frozen game's top over it (`media::ajar_spine`).
pub(crate) fn case_at(m: pocket_ui::media::Medium, frozen: bool, g: f32) -> Case {
    let (w, h) = pocket_ui::media::spine_pic_size(m, g / pocket_ui::media::shelf_scale());
    let peek = if frozen { pocket_ui::media::ajar_peek(g) } else { 0 };
    Case { w, h: h + peek }
}

/// How many of `items` of each system follow each other (the boxes' groups), and the system of each group.
fn crate_groups(items: &[Item]) -> (Vec<usize>, Vec<usize>) {
    let (mut groups, mut systems) = (Vec::new(), Vec::new());
    for &item in items {
        let s = match item {
            Item::Game(s, _) => s,
            _ => usize::MAX,
        };
        if systems.last() == Some(&s) {
            *groups.last_mut().unwrap() += 1;
        } else {
            systems.push(s);
            groups.push(1);
        }
    }
    (groups, systems)
}

/// The game L1 (`forward` false) or R1 goes to from game `sel` of the crate, console by console (`crate_groups`): R1 the
/// next console's first game, L1 this console's first game and from there the previous console's. At the ends it stays.
fn console_jump(items: &[Item], sel: usize, forward: bool) -> usize {
    let mut start = 0;
    let mut previous = 0;
    for n in crate_groups(items).0 {
        let next = start + n;
        if sel < next {
            return match forward {
                true if next < items.len() => next,
                true => sel,
                false if sel > start => start,
                false => previous,
            };
        }
        (previous, start) = (start, next);
    }
    sel
}

/// `space` with `inn` out of the crate: in `out`'s place, or without `out` on a free one. A place whose game is not
/// among `shown` (the shelf's games the card has) is free too once no other is left. None when nothing can change: `out`
/// left the shelf meanwhile, or `inn` is on it.
fn with_game(space: &ShelfSpace, inn: &Path, out: Option<&Path>, shown: &[PathBuf]) -> Option<ShelfSpace> {
    let mut next = space.clone();
    let changed = match out {
        Some(out) => next.swap(out, inn),
        None => {
            if next.free() == 0 {
                next.forget_missing(|p| shown.iter().any(|s| s == p));
            }
            next.put(inn)
        }
    };
    changed.then_some(next)
}

/// What a game card's Shelf space row does when activated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardCratePlan {
    /// Take the game off the shelf into the crate.
    PutAway,
    /// Put the game from the crate onto a free place on the shelf.
    PutFree,
    /// The shelf is full: open Crate's swap picker with this shelf index offered first.
    SwapPick(usize),
}

/// The game card's Shelf space row (`RowKind::Crate`): only while Shelf space is on and the game is in the local
/// catalog (`local`, excluding non-local RomM entries).
fn card_crate_row_for(space: &ShelfSpace, local: bool, path: &Path, has_on_screen_shelf: bool) -> Option<pocket_ui::game_card_model::CuratorRow> {
    if !space.on() || !local {
        return None;
    }
    let (title, line) = if space.on_shelf(path) {
        ("Into the crate", "Off the shelf, its place free for another game")
    } else if space.free() == 0 && has_on_screen_shelf {
        ("Put on shelf", "Shelf is full · open Crate to swap it in")
    } else {
        ("Put on shelf", "Take it out of the crate onto a free spot")
    };
    Some(pocket_ui::game_card_model::CuratorRow {
        kind: pocket_ui::game_card_model::RowKind::Crate,
        title: title.into(),
        line: line.into(),
    })
}

/// How A on the game card's `RowKind::Crate` row acts for `path`.
fn card_crate_plan(space: &ShelfSpace, local: bool, path: &Path, stalest: Option<usize>) -> Option<CardCratePlan> {
    if !space.on() || !local {
        return None;
    }
    if space.on_shelf(path) {
        return Some(CardCratePlan::PutAway);
    }
    match (space.free() == 0).then_some(stalest).flatten() {
        Some(sel) => Some(CardCratePlan::SwapPick(sel)),
        None => Some(CardCratePlan::PutFree),
    }
}

/// Said when shelf_space.json can't be written.
const NOT_SAVED: &str = "Couldn't save. Is the card full or read-only?";

/// `next` saved in `data_dir` and then the shelf from now on. When the card refuses it the shelf stays as it was and
/// `toast` says so, `over_page` too: the setting is changed on a Settings page, which hides the shelf's own lines.
fn save_shelf(space: &mut ShelfSpace, next: ShelfSpace, data_dir: &Path, toast: &mut Option<(String, Instant)>, over_page: &mut bool) -> bool {
    if let Err(e) = next.save(data_dir) {
        eprintln!("shelf space: not saved: {e}");
        *toast = Some((NOT_SAVED.into(), Instant::now()));
        *over_page = true;
        return false;
    }
    *space = next;
    true
}

pub(crate) struct Pick {
    /// The game from the crate.
    pub(crate) inn: PathBuf,
    /// The selected game of the shelf (index into `App::crate_shelf`).
    pub(crate) sel: usize,
    pub(crate) moved_at: Instant,
}

pub(crate) struct Swap {
    pub(crate) at: Instant,
    pub(crate) inn: PathBuf,
    /// None: the shelf had a free place.
    pub(crate) out: Option<PathBuf>,
    /// The two rows as they were when it started: the shelf's games, and the crate's.
    shelf_before: Vec<Item>,
    crate_before: Vec<Item>,
}

impl Swap {
    fn len(&self) -> Duration {
        pocket_ui::motion::span(pocket_ui::motion::Kind::Move, if self.out.is_some() { crate_scene::SWAP } else { crate_scene::PUT })
    }
}

/// The box picture, decoded once.
pub(crate) fn crate_art() -> &'static pocket_ui::system_art::Sprite {
    static ART: std::sync::OnceLock<pocket_ui::system_art::Sprite> = std::sync::OnceLock::new();
    ART.get_or_init(|| {
        pocket_ui::system_art::decode(include_bytes!("../assets/media/props/crate.png"))
            .unwrap_or(pocket_ui::system_art::Sprite { w: 1, h: 1, px: vec![0] })
    })
}

/// The crate on Home in the Shelf look stands on the board as the box itself, as high as this part of a case (19.11.2026:
/// it was a plain case among the games, with "Crate" on its spine).
pub(crate) const HOME_BOX_OF_CASE: f32 = 0.5;

/// The box on Home at the row's scale `f`: its width (a multiple of four, as every spine's place) and its picture's scale.
pub(crate) fn home_box(f: f32) -> (i32, f32) {
    let k = pocket_ui::media::Medium::Keep.template_size().h as f32 * f * HOME_BOX_OF_CASE / crate_scene::ART_H as f32;
    let w = ((crate_scene::ART_W as f32 * k).round() as i32 + 3) / 4 * 4;
    (w, k)
}

/// Which column of the box picture is column `x` of a box `w` columns wide: the sides as they are, the tape in the
/// middle, plain cardboard between.
fn art_col(x: i32, w: i32) -> i32 {
    use crate_scene::{ART_SIDE, ART_TAPE, ART_W};
    if x < ART_SIDE {
        return x;
    }
    if x >= w - ART_SIDE {
        return ART_W - (w - x);
    }
    let tape = ART_TAPE.1 - ART_TAPE.0;
    let t0 = (w - tape) / 2;
    if (t0..t0 + tape).contains(&x) {
        return ART_TAPE.0 + x - t0;
    }
    // Plain cardboard: three of its columns in turn so the wall keeps its grain.
    let plain = if x < t0 { ART_SIDE + 2 } else { ART_TAPE.1 + 4 };
    plain + (x * 7 % 3)
}

/// `paths` as the games of `systems` (`Item::Game`), in `paths`' order; a path no system has is left out.
pub(crate) fn items_in_order(systems: &[pocket_ui::library::System], paths: &[PathBuf]) -> Vec<Item> {
    if paths.is_empty() {
        return Vec::new();
    }
    let place: std::collections::HashMap<&std::path::Path, usize> = paths.iter().enumerate().rev().map(|(i, p)| (p.as_path(), i)).collect();
    let mut found: Vec<Option<Item>> = vec![None; paths.len()];
    let mut left = place.len();
    'card: for (s, sys) in systems.iter().enumerate() {
        for (g, game) in sys.games.iter().enumerate() {
            if let Some(&i) = place.get(game.path.as_path()) {
                if found[i].is_none() {
                    found[i] = Some(Item::Game(s, g));
                    left -= 1;
                    if left == 0 {
                        break 'card;
                    }
                }
            }
        }
    }
    found.into_iter().flatten().collect()
}

impl App {
    /// Shelf space is on: the shelf has a limit and the crate is a screen.
    pub(crate) fn shelf_space_on(&self) -> bool {
        self.shelf_space.on()
    }

    /// The games in the crate: every game not on the shelf, by system and name.
    pub(crate) fn crate_items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for (s, sys) in self.systems.iter().enumerate() {
            for (g, game) in sys.games.iter().enumerate() {
                if !self.shelf_space.on_shelf(&game.path) {
                    out.push(Item::Game(s, g));
                }
            }
        }
        out
    }

    /// How many games are in the crate (its card's line on Home), counted without making the list.
    pub(crate) fn crate_count(&self) -> usize {
        self.systems.iter().map(|sys| sys.games.iter().filter(|g| !self.shelf_space.on_shelf(&g.path)).count()).sum()
    }

    /// The games on the shelf, in its order. One pass over the card's games (the crate room asks on every frame): a search
    /// through every game for each place was 500 × 179,000 path comparisons a frame on the R36S card.
    pub(crate) fn crate_shelf(&self) -> Vec<Item> {
        items_in_order(&self.systems, &self.shelf_space.shelf)
    }

    pub(crate) fn item_of_path(&self, p: &std::path::Path) -> Option<Item> {
        self.systems.iter().enumerate().find_map(|(s, sys)| sys.games.iter().position(|g| g.path == p).map(|g| Item::Game(s, g)))
    }

    fn path_of(&self, item: Item) -> Option<PathBuf> {
        match item {
            Item::Game(s, g) => Some(self.systems[s].games[g].path.clone()),
            _ => None,
        }
    }

    /// Shelf space is off: no game waits to be swapped and none is on its way, and the crate, no screen any more, goes
    /// back to Home with nothing of the Cabinet's or the shelf's scroll left over. True when the crate was in front.
    /// Called by every `rebuild`, so each way Shelf space goes off (Settings over the crate, a setting read again)
    /// ends here.
    pub(crate) fn crate_without_shelf_space(&mut self) -> bool {
        if self.shelf_space_on() {
            return false;
        }
        self.crate_ui.pick = None;
        self.crate_ui.swap = None;
        if self.screen != Screen::Crate {
            return false;
        }
        self.screen = Screen::Home;
        self.home_item = None;
        self.cabinet.clear_scroll();
        true
    }

    /// Something in the crate still moves.
    pub(crate) fn crate_animating(&self, now: Instant) -> bool {
        self.screen == Screen::Crate && (self.crate_ui.swap.is_some() || self.crate_ui.pick.as_ref().is_some_and(|p| now < p.moved_at + Duration::from_millis(400)))
    }

    /// A button in the crate (the Shelf look); true when it was the crate's.
    pub(crate) fn crate_press(&mut self, b: Button) -> bool {
        if self.screen != Screen::Crate {
            return false;
        }
        if self.crate_ui.swap.is_some() {
            // A button ends the way: both are where they go at once.
            self.crate_finish();
            return true;
        }
        if let Some((sel, inn)) = self.crate_ui.pick.as_ref().map(|p| (p.sel, p.inn.clone())) {
            // The games on screen, which are the ones to pick from: a shelf may still name games the card has lost.
            let shelf = self.crate_shelf();
            let n = shelf.len();
            let sel = sel.min(n.saturating_sub(1));
            let now = pocket_ui::frame_clock::now();
            let to = match b {
                Button::Left | Button::Up if sel > 0 => Some(sel - 1),
                Button::Right | Button::Down if sel + 1 < n => Some(sel + 1),
                b if b == CONFIRM => {
                    let out = shelf.get(sel).and_then(|i| self.path_of(*i));
                    self.crate_start(inn, out);
                    None
                }
                b if b == CANCEL => {
                    self.crate_ui.pick = None;
                    None
                }
                _ => None,
            };
            if let (Some(to), Some(p)) = (to, self.crate_ui.pick.as_mut()) {
                p.sel = to;
                p.moved_at = now;
            }
            self.request_redraw();
            return true;
        }
        if b == CONFIRM {
            let Some(inn) = self.items.get(self.sel).and_then(|i| self.path_of(*i)) else { return true };
            // With a free place it goes straight up. The shelf is full: which game makes room? The one played longest ago
            // is offered first. None at all (the card has lost every game of the shelf): it takes one of their places.
            let full = self.shelf_space.free() == 0;
            match full.then(|| self.crate_stalest()).flatten() {
                None => self.crate_start(inn, None),
                Some(sel) => self.crate_ui.pick = Some(Pick { inn, sel, moved_at: pocket_ui::frame_clock::now() }),
            }
            self.request_redraw();
            return true;
        }
        if matches!(b, Button::L1 | Button::R1) {
            self.select(console_jump(&self.items, self.sel, b == Button::R1));
            self.request_redraw();
            return true;
        }
        false
    }

    /// The place among `crate_shelf` of the shelf's game played longest ago (or never), the first offered to make room.
    fn crate_stalest(&self) -> Option<usize> {
        let last = |item: Item| self.path_of(item).and_then(|p| self.recents.list.iter().find(|r| r.path == p)).map_or(0, |r| r.last_played);
        self.crate_shelf().into_iter().enumerate().min_by_key(|&(_, item)| last(item)).map(|(i, _)| i)
    }

    /// `save_shelf` for the app's shelf: false, with a line on the screen, when the card refused it.
    fn shelf_space_commit(&mut self, next: ShelfSpace) -> bool {
        let saved = save_shelf(&mut self.shelf_space, next, &self.data_dir, &mut self.toast, &mut self.toast_over_page);
        if !saved {
            self.request_redraw();
        }
        saved
    }

    /// `inn` goes onto the shelf, in `out`'s place or a free one: saved first, then the two cases go their way over the
    /// rows as they were (`Swap`). A swap that isn't on the card is never shown as one.
    pub(crate) fn crate_start(&mut self, inn: PathBuf, out: Option<PathBuf>) {
        self.crate_ui.pick = None;
        let shelf_before = self.crate_shelf();
        let shown: Vec<PathBuf> = shelf_before.iter().filter_map(|i| self.path_of(*i)).collect();
        let Some(next) = with_game(&self.shelf_space, &inn, out.as_deref(), &shown) else {
            self.rebuild();
            return;
        };
        if !self.shelf_space_commit(next) {
            return;
        }
        self.crate_ui.swap = Some(Swap { at: pocket_ui::frame_clock::now(), inn, out, shelf_before, crate_before: self.items.clone() });
        if pocket_ui::motion::span(pocket_ui::motion::Kind::Move, crate_scene::SWAP).is_zero() {
            self.crate_finish();
        }
    }

    /// The two cases are where they go: the crate's list again, the selection where it was (`rebuild` keeps it within the
    /// list), so the player goes on browsing from there.
    pub(crate) fn crate_finish(&mut self) {
        let Some(swap) = self.crate_ui.swap.take() else { return };
        self.rebuild();
        // Shelf space went off on the way (`crate_without_shelf_space`).
        if !self.shelf_space_on() {
            return;
        }
        self.cabinet.clear_scroll();
        let name = self.item_of_path(&swap.inn).map(|i| self.crate_title(i)).unwrap_or_default();
        self.toast = Some((format!("{name} is on the shelf now"), Instant::now()));
        self.toast_over_page = false;
        self.request_redraw();
    }

    fn crate_title(&self, item: Item) -> String {
        match item {
            Item::Game(s, g) => self.systems[s].games[g].name.clone(),
            _ => String::new(),
        }
    }

    /// The box picture `w` screen pixels wide at scale `k`, cut at its front's top edge: (back, front).
    /// The crate on Home in the Shelf look (`home_box`): the box, its back and front in one picture, with "Crate" in marker
    /// on its front as the crate's boxes have their system's name.
    pub(crate) fn home_box_pic(&mut self, f: f32) -> Rc<Pic> {
        let (w, k) = home_box(f);
        self.box_pic(w, k)
    }

    /// The crate selected on Home, shown large in the room (`stand_front`): the box as wide as a case's front `fw`, on the
    /// bottom of an `fw` x `fh` picture.
    pub(crate) fn home_box_front(&mut self, fw: i32, fh: i32) -> Rc<Pic> {
        let k = (fw as f32 / crate_scene::ART_W as f32).min(fh as f32 / crate_scene::ART_H as f32);
        let w = ((crate_scene::ART_W as f32 * k).round() as i32).min(fw);
        let pic = self.box_pic(w, k);
        let mut out = Pic::new(fw, fh, 0);
        let (x0, y0) = ((fw - pic.w) / 2, fh - pic.h);
        for y in 0..pic.h {
            for x in 0..pic.w {
                if (0..fh).contains(&(y0 + y)) {
                    out.px[((y0 + y) * fw + x0 + x) as usize] = pic.px[(y * pic.w + x) as usize];
                }
            }
        }
        out.changed();
        Rc::new(out)
    }

    /// The box `w` wide at the picture's scale `k`, its back and front in one picture, "Crate" in marker on its front.
    fn box_pic(&mut self, w: i32, k: f32) -> Rc<Pic> {
        let (back, front) = self.crate_pics(w, k);
        let mut pic = Pic::new(w, back.h + front.h, 0);
        pic.px[..back.px.len()].copy_from_slice(&back.px);
        pic.px[back.px.len()..back.px.len() + front.px.len()].copy_from_slice(&front.px);
        let px = ((front.h as f32) * 0.3).clamp(12.0, 34.0) as u32;
        let side = (crate_scene::ART_FRONT.0 as f32 * k) as i32 + 4;
        let _fixed = pocket_ui::type_scale::fixed();
        let word = self.text.fit(Face::Title, px, "Crate", w - 2 * side);
        let tw = self.text.width(Face::Title, px, &word).max(1);
        let th = (px as i32 * 3 / 2).max(1);
        let mut buf = vec![0u32; (tw + 4) as usize * th as usize];
        {
            let mut c = Canvas::new(&mut buf, (tw + 4) as u32, th as u32);
            self.text.draw(&mut c, Face::Title, px, 2, px as i32, 0xffffff, &word);
        }
        let ink = mix(0x3a2616, pal().void, 30);
        let (x0, y0) = ((w - tw) / 2 - 2, back.h + front.h / 2 - px as i32 * 2 / 3);
        for ty in 0..th {
            for tx in 0..tw + 4 {
                let a = buf[(ty * (tw + 4) + tx) as usize] & 0xff;
                if a > 0 {
                    pic.blend(x0 + tx, y0 + ty, ink, a);
                }
            }
        }
        pic.changed();
        Rc::new(pic)
    }

    fn crate_pics(&mut self, w: i32, k: f32) -> (Rc<Pic>, Rc<Pic>) {
        let key = (w, (k * 1000.0) as i32);
        if let Some((_, p)) = self.crate_ui.pics.iter().find(|(kk, _)| *kk == key) {
            return p.clone();
        }
        let art = crate_art();
        let aw = ((w as f32 / k).round() as i32).max(2 * crate_scene::ART_SIDE + 12);
        let h = (crate_scene::ART_H as f32 * k).round() as i32;
        let rim = (crate_scene::ART_RIM as f32 * k).round() as i32;
        let mut back = Pic::new(w, rim, 0);
        let mut front = Pic::new(w, h - rim, 0);
        for y in 0..h {
            let sy = ((y as f32 / k) as i32).min(crate_scene::ART_H - 1);
            for x in 0..w {
                let sx = art_col((x as f32 * aw as f32 / w as f32) as i32, aw).clamp(0, art.w as i32 - 1);
                let px = art.px[(sy * art.w as i32 + sx) as usize];
                if y < rim {
                    back.px[(y * w + x) as usize] = px;
                } else {
                    front.px[((y - rim) * w + x) as usize] = px;
                }
            }
        }
        self.cabinet.room.lit.tint_all(&mut back.px);
        self.cabinet.room.lit.tint_all(&mut front.px);
        let p = (Rc::new(back), Rc::new(front));
        if self.crate_ui.pics.len() > 24 {
            self.crate_ui.pics.clear();
        }
        self.crate_ui.pics.push((key, p.clone()));
        p
    }

    /// The medium of each of `items` and whether its game is frozen: all a case's size depends on (`case_at`). The
    /// medium is worked out once per system along the row, the frozen games are looked up in a set.
    fn case_kinds(&self, items: &[Item]) -> Vec<(pocket_ui::media::Medium, bool)> {
        let frozen: HashSet<&std::path::Path> = self.frozen.iter().map(|p| p.as_path()).collect();
        let mut last = None;
        items
            .iter()
            .map(|&item| {
                let Item::Game(s, _) = item else { return (self.shelf_medium(item), self.is_frozen_item(item)) };
                let m = match last {
                    Some((at, m)) if at == s => m,
                    _ => self.shelf_medium(item),
                };
                last = Some((s, m));
                (m, !frozen.is_empty() && self.item_path(item).is_some_and(|p| frozen.contains(p)))
            })
            .collect()
    }

    /// The crate's row of `items` on a view `view` wide with the shelf's scale `f`: the scale it is painted at
    /// (`crate_scene::row_scale`: every box on the screen when they fit at five sixths of the shelf's size or more; kept
    /// while everything it was worked out from stays the same, `RowKey`), the size of each case at that scale, and how
    /// many of each system follow each other (the boxes' groups) with the system of each group. No case's picture is made
    /// here: a crate of thousands of games would hold hundreds of megabytes of them. The painters ask `stand_pic` for the
    /// cases on the screen.
    fn crate_row(&mut self, items: &[Item], f: f32, view: i32) -> (f32, Vec<Case>, Vec<usize>, Vec<usize>) {
        let (groups, systems) = crate_groups(items);
        let key: RowKey = (groups.clone(), self.case_kinds(items), f.to_bits(), pocket_ui::media::shelf_scale().to_bits(), view);
        let sizes = |g: f32| key.1.iter().map(|&(m, frozen)| case_at(m, frozen, g)).collect::<Vec<_>>();
        let g = match &self.crate_ui.scale {
            Some((k, g)) if *k == key => *g,
            _ => crate_scene::row_scale(&key.0, &sizes, f, view),
        };
        let cases = sizes(g);
        self.crate_ui.scale = Some((key, g));
        (g, cases, groups, systems)
    }

    /// The case of `item` as it stands at scale `f`.
    fn case_pic(&mut self, item: Item, f: f32) -> Rc<Pic> {
        let m = self.shelf_medium(item);
        self.stand_pic(item, m, f)
    }

    /// The boxes along the floor (`floor`: the floor's top) of a row starting at `ox`, the ones `shown` between `left`
    /// and `right` (`crate_scene::shown`; `rest`: the row at rest, each of them whole): their backs, then `between`
    /// (the cases), then their fronts with the system's name on the tape's left.
    #[allow(clippy::too_many_arguments)]
    fn paint_crates(&mut self, c: &mut Canvas, laid: &Laid, systems: &[usize], floor: i32, ox: i32, (left, right): (i32, i32), (shown, rest): (&[bool], bool), between: &mut dyn FnMut(&mut App, &mut Canvas)) {
        let mut fronts = Vec::new();
        self.crate_ui.painted.clear();
        self.crate_ui.edges = (left, right);
        self.crate_ui.boxes = laid.crates.len();
        self.crate_ui.rest = rest;
        self.crate_ui.more = laid.crates.iter().any(|cr| ox + cr.x + cr.w > right);
        // The floor goes on under the row past the view's ends (a box out of view still stands on it).
        scene_check::surface("the floor", floor, 8, (ox - 16).min(left - 16), (ox + laid.len + 16).max(right + 16));
        for (b, cr) in laid.crates.iter().enumerate() {
            let x = ox + cr.x;
            let inner = crate_scene::inner_floor(cr.k);
            scene_check::surface("a box's floor", floor - inner, 1, x + (crate_scene::ART_FRONT.0 as f32 * cr.k) as i32, x + cr.w - ((crate_scene::ART_W - crate_scene::ART_FRONT.1) as f32 * cr.k) as i32);
            if !shown[b] {
                // Out of view, or cut by its edge; still a thing on the floor for the check.
                scene_check::put_with(|| format!("box {b}"), x, floor - (crate_scene::ART_H as f32 * cr.k).round() as i32, cr.w, (crate_scene::ART_H as f32 * cr.k).round() as i32, Rests::Settled, false);
                continue;
            }
            let (back, front) = self.crate_pics(cr.w, cr.k);
            let top = floor - back.h - front.h;
            self.blit_between(c, &back, x, top, 256, (0, c.h), left, right);
            scene_check::set_origin(0, 0);
            scene_check::put_with(|| format!("box {b}"), x, top, cr.w, back.h + front.h, Rests::Settled, false);
            self.crate_ui.painted.push((x, cr.w));
            fronts.push((x, top + back.h, front, systems.get(cr.group).copied(), cr.k));
        }
        between(self, c);
        for (x, y, front, sys, k) in fronts {
            self.blit_between(c, &front, x, y, 256, (0, c.h), left, right);
            // The system's name in marker on the box, left of the tape.
            if let Some(s) = sys.filter(|s| *s < self.systems.len()) {
                let name = super::system_short(&self.systems, &self.systems[s].name);
                let px = ((front.h as f32) * 0.3).clamp(14.0, 34.0) as u32;
                let side = (crate_scene::ART_FRONT.0 as f32 * k) as i32 + 4;
                let ink = mix(0x3a2616, pal().void, 30);
                self.text.literal(|t| {
                    let w = t.width(Face::Title, px, &name);
                    let at = x + (front.w - w) / 2;
                    if w < front.w - 2 * side && at >= left - 2 && at + w <= right + 2 {
                        t.draw(c, Face::Title, px, at, y + front.h / 2 + px as i32 / 3, ink, &name);
                    }
                });
            }
        }
    }

    /// The crate in the Shelf look (`Screen::Crate`).
    pub(crate) fn paint_crate(&mut self, c: &mut Canvas) {
        self.shelf_media_poll();
        self.room_sync();
        let now = pocket_ui::frame_clock::now();
        if self.crate_ui.swap.as_ref().is_some_and(|s| now >= s.at + s.len()) {
            self.crate_finish();
        }
        if self.crate_ui.pick.is_some() || self.crate_ui.swap.is_some() {
            return self.paint_crate_room(c, now);
        }
        let lay = shelf_layout(c.w, c.h, TALLEST);
        // The floor the boxes stand on: the shelf's board along the bottom, as the floorboards' edge.
        let view = lay.right - lay.left;
        let board = self.shelf_board(view + 32, lay.board_h);
        art::blit(c, &board, lay.left - 16, lay.floor, 256, (0, c.h));
        scene_check::surface("the floor", lay.floor, lay.board_h, lay.left - 16, lay.right + 16);
        let items = self.items.clone();
        if items.is_empty() {
            self.paint_crate_empty(c, &lay);
            return;
        }
        let sel = self.sel.min(items.len() - 1);
        // Every box whole on the screen: smaller cases where that fits them all, else the row turns box by box.
        let (g, cases, groups, systems) = self.crate_row(&items, lay.f, view);
        let laid = crate_scene::lay(&groups, &cases, g, crate_scene::room(g));
        let want = crate_scene::rest_scroll(&laid, sel, cases[sel].w, self.crate_ui.scroll, view, view / 5);
        self.crate_ui.scroll = want;
        let ox = lay.left + crate_scene::INSET - want as i32;
        let whole = crate_scene::boxes_fit(&laid, view);
        let shown = crate_scene::shown(&laid, ox, lay.left, lay.right, whole);
        // The selected case comes up out of its box, its spine whole over the box's front.
        let open = self.openness(sel);
        let wall = laid.crates[laid.in_crate[sel]].wall;
        let rise_of = |i: usize, open: f32| ((laid.crates[laid.in_crate[i]].wall as f32 + lay.lift as f32) * open).round() as i32;
        let prev = self.prev_sel.min(items.len() - 1);
        let (left, right) = (lay.left, lay.right);
        self.paint_crates(c, &laid, &systems, lay.floor, ox, (left, right), (&shown, whole), &mut |app, c| {
            for (i, (&item, case)) in items.iter().zip(&cases).enumerate() {
                let x = ox + laid.x[i];
                let foot = lay.floor - laid.floor_lift(i);
                scene_check::set_origin(0, 0);
                if !shown[laid.in_crate[i]] || x + case.w <= left || x >= right {
                    scene_check::put_with(|| format!("case {i}"), x, foot - case.h, case.w, case.h, Rests::Settled, true);
                    continue;
                }
                let pic = app.case_pic(item, g);
                let rise = if i == sel { rise_of(i, open) } else if i == prev { rise_of(i, app.openness(i)) } else { 0 };
                app.blit_between(c, &pic, x, foot - pic.h - rise, 256, (0, c.h), left, right);
                let rests = if rise > 0 { Rests::Raised("the selected case, up out of its box") } else { Rests::Settled };
                scene_check::put_with(|| format!("case {i}"), x, foot - pic.h - rise, pic.w, pic.h, rests, true);
                // A tap counts only on what is painted: a spine cut by the view's edge, its part inside it.
                let (x0, x1) = (x.max(left), (x + pic.w).min(right));
                app.hits.row(Area::new(x0, foot - pic.h - rise, x1 - x0, pic.h - wall / 2), i);
            }
        });
        // The selected game, large, turned to its front, and what it is beside it (as the shelf shows its selection).
        let item = items[sel];
        let sm = self.shelf_medium(item);
        // As high as the tallest case of the crate comes up out of its box: the words never run into it.
        let peak = (0..cases.len()).map(|i| cases[i].h + laid.crates[laid.in_crate[i]].wall + lay.lift + laid.floor_lift(i)).max().unwrap_or(0);
        let (sx, sy, sw, _) = lay.show;
        let sh = (lay.floor - peak - 16 - sy).max(40);
        let show = ShelfLayout { show: (sx, sy, sw, sh), ..lay };
        let k = show_k(&show, sm, &[sm]);
        let (_, front) = self.stand_front(item, sm, k, false);
        if let Some(front) = front {
            let (fx, fy) = (sx, sy + (sh - front.h).max(0) * 2 / 3);
            if pal().void != 0 {
                art::soft_shadow(c, fx + 10, fy + 12, front.w, front.h, 24, 0.45, (0, lay.floor));
            }
            art::blit(c, &front, fx, fy, 256, (sy, sy + sh));
            self.paint_achievements_badge(c, item, (fx, fy, front.w, front.h));
            self.hits.row(Area::new(fx, fy, front.w, front.h), sel);
            let tx = fx + front.w + 48;
            self.paint_shelf_words(c, item, tx, fy.max(sy), sx + sw - tx, sy + sh);
        }
        self.hits.list(sel, items.len(), 30.0, 0.0);
    }

    /// An empty crate: the box on the floor, empty, and a line saying every game stands on the shelf.
    fn paint_crate_empty(&mut self, c: &mut Canvas, lay: &ShelfLayout) {
        let k = lay.f * 1.6;
        let w = (crate_scene::ART_W as f32 * k * 1.4) as i32;
        let laid = Laid { crates: vec![crate_scene::Crate { x: 0, w, wall: ((crate_scene::ART_H - crate_scene::ART_RIM) as f32 * k) as i32, k, cases: 0..0, group: usize::MAX }], x: vec![], in_crate: vec![], len: w };
        let ox = (c.w - w) / 2;
        // The empty box is never left out: where the view is narrower than it, it shows cut at the edges.
        let shown = crate_scene::shown(&laid, ox, lay.left, lay.right, false);
        self.paint_crates(c, &laid, &[], lay.floor, ox, (lay.left, lay.right), (&shown, false), &mut |_, _| {});
        let (sx, sy, _, _) = lay.show;
        self.text.draw(c, Face::Title, 44, sx, sy + 70, pal().chalk, "The crate is empty");
        self.text.draw(c, Face::Body, 28, sx, sy + 116, pal().dust, "Every game is on the shelf.");
    }

    /// The room: the shelf over the boxes, while the player picks the game that makes room and while the two swap.
    fn paint_crate_room(&mut self, c: &mut Canvas, now: Instant) {
        let lay = shelf_layout(c.w, c.h, TALLEST);
        let (left, right) = (lay.left, lay.right);
        let view = right - left;
        let shelf_items = match &self.crate_ui.swap {
            Some(s) => s.shelf_before.clone(),
            None => self.crate_shelf(),
        };
        let crate_items = match &self.crate_ui.swap {
            Some(s) => s.crate_before.clone(),
            None => self.items.clone(),
        };
        let inn = self.crate_ui.swap.as_ref().map(|s| s.inn.clone()).or_else(|| self.crate_ui.pick.as_ref().map(|p| p.inn.clone()));
        let out = self.crate_ui.swap.as_ref().and_then(|s| s.out.clone());
        let inn_item = inn.as_ref().and_then(|p| self.item_of_path(p));
        let out_item = out.as_ref().and_then(|p| self.item_of_path(p));
        let t = self.crate_ui.swap.as_ref().map_or(0.0, |s| (now.saturating_duration_since(s.at).as_secs_f32() / s.len().as_secs_f32().max(0.001)).min(1.0));
        let st = crate_scene::steps(t, out.is_some());
        let (m_out, m_in) = (st.out, st.inn);
        let swapping = self.crate_ui.swap.is_some();

        // Every case the crate holds before or after, for boxes that stay where they are all through: before, all but the
        // one going in (at its place by system and name); after, all but the one coming out.
        let mut both = crate_items;
        let out_is_new = out_item.is_some_and(|o| !both.contains(&o));
        if let (true, Some(o)) = (out_is_new, out_item) {
            both.push(o);
        }
        both.sort_by_key(|i| match i {
            Item::Game(s, g) => (*s, *g),
            _ => (usize::MAX, 0),
        });
        // The cases at the crate row's scale for every case the boxes hold during the scene (`crate_row`), the
        // shelf's over it too: a case keeps its size on its way between a box and the shelf.
        let (f, cases, groups, systems) = self.crate_row(&both, lay.f, view);
        let laid = crate_scene::lay(&groups, &cases, f, crate_scene::room(f));
        // Each case's place before and after, packed from its box's left side.
        let place = |present: &dyn Fn(Item) -> bool| -> Vec<(u64, i32)> {
            let mut out = Vec::new();
            for cr in &laid.crates {
                let mut x = laid.x[cr.cases.start];
                for i in cr.cases.clone() {
                    if present(both[i]) {
                        out.push((i as u64, x));
                        x += cases[i].w;
                    }
                }
            }
            out
        };
        let before = place(&|i| !out_is_new || Some(i) != out_item);
        let after = place(&|i| Some(i) != inn_item || Some(i) == out_item);
        let mid = place(&|_| true);
        let crate_x = if st.crate_close > 0.0 { crate_scene::slide(&mid, &after, st.crate_close) } else { crate_scene::slide(&before, &mid, st.crate_open) };
        let idx_of = |it: Option<Item>| it.and_then(|it| both.iter().position(|x| *x == it));
        let (inn_i, out_i) = (idx_of(inn_item), idx_of(out_item));
        let x_in = |list: &[(u64, i32)], i: Option<usize>| i.and_then(|i| list.iter().find(|(j, _)| *j == i as u64).map(|p| p.1));
        // The crate's scroll: on the case coming out, then on the place of the one going in, then back; by whole boxes
        // where they fit the view (`crate_scene::rest_scroll`), so at rest no box is cut by the edge.
        let rest_on = |list: &[(u64, i32)], i: Option<usize>, now: f32| -> Option<f32> {
            let i = i?;
            if crate_scene::boxes_fit(&laid, view) {
                return Some(crate_scene::page_to(&laid, laid.in_crate[i], now, view));
            }
            let x = x_in(list, Some(i))?;
            Some(crate_scene::scroll_to(now, x, x + 30, laid.len + 2 * crate_scene::INSET, view, view / 4))
        };
        let from_scroll = rest_on(&before, inn_i, 0.0).unwrap_or(0.0);
        let to_scroll = rest_on(&after, out_i, from_scroll).unwrap_or(from_scroll);
        let back_scroll = rest_on(&mid, inn_i, to_scroll).unwrap_or(to_scroll);
        let scroll = from_scroll + (to_scroll - from_scroll) * st.scroll_go + (back_scroll - to_scroll) * st.scroll_back;
        let ox = lay.left + crate_scene::INSET - scroll.round() as i32;
        // Whole boxes only at rest (choosing the game that makes room); while the two swap the row may glide, and the
        // boxes it passes show cut at the edge, as the floor and the cases on their way do.
        let whole = !swapping && crate_scene::boxes_fit(&laid, view);
        let shown = crate_scene::shown(&laid, ox, left, right, whole);

        // The shelf: its board high enough that its tallest case and the lift fit under the title; the boxes on the floor.
        let shelf_cases: Vec<Case> = self.case_kinds(&shelf_items).into_iter().map(|(m, frozen)| case_at(m, frozen, f)).collect();
        // Each game's place on the shelf by its id.
        let mut shelf_at: HashMap<u64, usize> = HashMap::with_capacity(shelf_items.len());
        for (k, &it) in shelf_items.iter().enumerate() {
            shelf_at.entry(item_id(it)).or_insert(k);
        }
        let inn_pic = inn_item.map(|i| self.case_pic(i, f));
        let tallest = shelf_cases.iter().map(|s| s.h).chain(inn_pic.iter().map(|p| p.h)).max().unwrap_or(0);
        let top = lay.show.1;
        let board_y = top + tallest + lay.lift + 8;
        let board = self.shelf_board(view + 32, lay.board_h);
        art::blit(c, &board, lay.left - 16, board_y, 256, (0, c.h));
        if pal().void != 0 {
            art::soft_shadow(c, lay.left - 16, board_y + lay.board_h, view + 32, 10, 12, 0.5, (0, c.h));
        }
        let floor_board = self.shelf_board(view + 32, lay.board_h);
        art::blit(c, &floor_board, lay.left - 16, lay.floor, 256, (0, c.h));
        scene_check::set_origin(0, 0);
        scene_check::surface("the shelf's board", board_y, lay.board_h, lay.left - 16, lay.right + 16);
        scene_check::surface("the floor", lay.floor, lay.board_h, lay.left - 16, lay.right + 16);

        // The shelf's row before and after: the new game in the old one's place (or at the end).
        let mut shelf_after = shelf_items.clone();
        match (out_item, inn_item) {
            (Some(o), Some(i)) => {
                if let Some(k) = shelf_after.iter().position(|x| *x == o) {
                    shelf_after[k] = i;
                }
            }
            (None, Some(i)) if swapping => shelf_after.push(i),
            _ => {}
        }
        let lead = 16;
        let shelf_place = |list: &[Item]| -> Vec<(u64, i32)> {
            let mut x = lead;
            list.iter()
                .map(|it| {
                    let w = if Some(*it) == inn_item { inn_pic.as_ref().map_or(0, |p| p.w) } else { shelf_at.get(&item_id(*it)).map_or(0, |&k| shelf_cases[k].w) };
                    let at = (item_id(*it), x);
                    x += w;
                    at
                })
                .collect()
        };
        let (sb, sa) = (shelf_place(&shelf_items), shelf_place(&shelf_after));
        let shelf_x = crate_scene::slide(&sb, &sa, st.shelf_slide);
        let shelf_len = sa.last().map_or(0, |l| l.1) + 60;
        let pick_sel = self.crate_ui.pick.as_ref().map(|p| p.sel);
        let pick_at = self.crate_ui.pick.as_ref().map(|p| p.moved_at);
        let focus = out_item.and_then(|o| shelf_items.iter().position(|x| *x == o)).or(pick_sel).unwrap_or(0);
        let fx = sb.get(focus).map_or(0, |p| p.1);
        let sscroll = crate_scene::scroll_to(0.0, fx, fx + 30, shelf_len, view, view / 4);
        let sox = lay.left - sscroll as i32;

        // The two on their way: their feet where they stood and where they go, at this moment.
        let crate_foot = |x: i32, i: usize| ((ox + x) as f32, (lay.floor - laid.floor_lift(i)) as f32);
        let inn_way = inn_i.zip(inn_pic.clone()).map(|(i, pic)| {
            // Where it stands in its box: before the other one went in, or after (a box it shares with it made room).
            let x = if st.crate_open > 0.0 { x_in(&mid, Some(i)) } else { x_in(&before, Some(i)) };
            let from = crate_foot(x.unwrap_or(0), i);
            let clear_from = (laid.crates[laid.in_crate[i]].wall + lay.lift) as f32;
            let to_x = sa.iter().find(|p| Some(p.0) == inn_item.map(item_id)).map_or(0, |p| p.1);
            let to = ((sox + to_x) as f32, board_y as f32);
            // Waiting for the game that makes room, it is half out of its box.
            let held = if swapping { m_in } else { crate_scene::Moment { up: 0.55 * pocket_ui::motion::progress(pocket_ui::motion::Kind::Move, pick_at.unwrap_or(now), now, Duration::from_millis(300)), across: 0.0, down: 0.0, slide: 0.0 } };
            (crate_scene::way(held, from, clear_from, to, lay.lift as f32, 24.0 * f), pic)
        });
        let out_way = out_i.zip(out_item).map(|(i, o)| {
            let k = shelf_items.iter().position(|x| *x == o).unwrap_or(0);
            let pic = self.case_pic(shelf_items[k], f);
            let from = ((sox + sb[k].1) as f32, board_y as f32);
            // Where it goes in its box, and where it slides with the others once the gap of the one that came out closes.
            let to = crate_foot(x_in(&crate_x, Some(i)).or(x_in(&mid, Some(i))).unwrap_or(0), i);
            let clear_to = (laid.crates[laid.in_crate[i]].wall + lay.lift) as f32;
            (crate_scene::way(m_out, from, lay.lift as f32, to, clear_to, 24.0 * f), pic)
        });
        // In a box (coming up out of it, or going down into it) a case is behind the box's front.
        let inn_in_box = !swapping || m_in.up < 1.0;
        let out_in_box = swapping && m_out.down > 0.0;

        // The boxes and the cases in them.
        let (lo, ro) = (left, right);
        self.paint_crates(c, &laid, &systems, lay.floor, ox, (lo, ro), (&shown, whole), &mut |app, c| {
            scene_check::set_origin(0, 0);
            for &(id, x) in &crate_x {
                let i = id as usize;
                if Some(i) == inn_i || Some(i) == out_i {
                    continue;
                }
                let (x, foot) = (ox + x, lay.floor - laid.floor_lift(i));
                let case = &cases[i];
                scene_check::put_with(|| format!("case {i}"), x, foot - case.h, case.w, case.h, Rests::Settled, true);
                if shown[laid.in_crate[i]] && x + case.w > lo && x < ro {
                    let pic = app.case_pic(both[i], f);
                    app.blit_between(c, &pic, x, foot - pic.h, 256, (0, c.h), lo, ro);
                }
            }
            // A case in its box shows with its box: none stands in the air where a box left out would be.
            let box_shown = |i: Option<usize>| !whole || i.is_some_and(|i| shown[laid.in_crate[i]]);
            if let (true, Some(((x, y), pic))) = (inn_in_box, inn_way.as_ref()) {
                if box_shown(inn_i) {
                    app.blit_between(c, pic, *x as i32, *y as i32 - pic.h, 256, (0, c.h), lo, ro);
                }
                let why = if swapping && m_in.up >= 1.0 { Rests::Held("in the hand, from the crate to the shelf") } else { Rests::Raised("taken up out of its box, waiting for its place") };
                scene_check::put("the game coming out", *x as i32, *y as i32 - pic.h, pic.w, pic.h, why, true);
            }
            if let (true, Some(((x, y), pic))) = (out_in_box, out_way.as_ref()) {
                if box_shown(out_i) || m_out.down < 1.0 {
                    app.blit_between(c, pic, *x as i32, *y as i32 - pic.h, 256, (0, c.h), lo, ro);
                }
                let why = if m_out.down >= 1.0 { Rests::Settled } else { Rests::Held("in the hand, from the shelf to the crate") };
                scene_check::put("the game going in", *x as i32, *y as i32 - pic.h, pic.w, pic.h, why, true);
            }
        });

        // The shelf's row.
        for (k, &(id, x)) in shelf_x.iter().enumerate() {
            let Some(&j) = shelf_at.get(&id) else { continue };
            if Some(shelf_items[j]) == out_item {
                continue;
            }
            let case = &shelf_cases[j];
            let x = sox + x;
            let rise = match (pick_sel, pick_at) {
                (Some(p), Some(at)) if p == j => (2.0 * lay.lift as f32 * pocket_ui::motion::progress(pocket_ui::motion::Kind::Move, at, now, Duration::from_millis(240))).round() as i32,
                _ => 0,
            };
            let rests = if rise > 0 { Rests::Raised("the game picked to make room, up out of the row") } else { Rests::Settled };
            scene_check::put_with(|| format!("shelf case {k}"), x, board_y - case.h - rise, case.w, case.h, rests, true);
            if x + case.w >= left && x <= right {
                let pic = self.case_pic(shelf_items[j], f);
                self.blit_between(c, &pic, x, board_y - pic.h - rise, 256, (0, c.h), left, right);
                self.hits.row(Area::new(x, board_y - pic.h - rise, pic.w, pic.h), j);
            }
        }
        // Picking the game that makes room, the shelf's row is the list on screen: a tap on a case picks it (on the
        // picked one, swaps), a swipe along the row moves the pick (`touch::HitMap::tap`, `clamp_steps`).
        if let (false, Some(sel)) = (swapping, pick_sel) {
            let pitch = shelf_cases.iter().map(|s| s.w).sum::<i32>() as f32 / shelf_cases.len().max(1) as f32;
            self.hits.list(sel.min(shelf_items.len().saturating_sub(1)), shelf_items.len(), pitch.max(1.0), 0.0);
        }
        if let (false, Some(((x, y), pic))) = (out_in_box, out_way.as_ref()) {
            self.blit_between(c, pic, *x as i32, *y as i32 - pic.h, 256, (0, c.h), left, right);
            scene_check::put("the game going in", *x as i32, *y as i32 - pic.h, pic.w, pic.h, Rests::Held("in the hand, from the shelf to the crate"), true);
        }
        if let (false, Some(((x, y), pic))) = (inn_in_box, inn_way.as_ref()) {
            let why = if m_in.down >= 1.0 { Rests::Settled } else { Rests::Held("in the hand, from the crate to the shelf") };
            self.blit_between(c, pic, *x as i32, *y as i32 - pic.h, 256, (0, c.h), left, right);
            scene_check::put("the game coming out", *x as i32, *y as i32 - pic.h, pic.w, pic.h, why, true);
        }

        // Between the shelf and the boxes: which two change places.
        if !swapping {
            let name = |app: &App, it: Option<Item>| it.map(|i| app.crate_title(i)).unwrap_or_default();
            let picked = pick_sel.and_then(|p| shelf_items.get(p).copied());
            let line = match picked {
                Some(p) => format!("{} goes into the crate for {}", name(self, Some(p)), name(self, inn_item)),
                None => format!("{} goes onto the shelf", name(self, inn_item)),
            };
            // Two lines at most, inside the shelf's ends: a long pair of names in Spanish, Portuguese or Italian ran past
            // the right edge at Large text on 1024x768 (text-fit, 20.11.).
            let lh = pocket_ui::type_scale::px(26) as i32 * 13 / 10;
            let ly = board_y + lay.board_h + 34;
            for (k, l) in self.text.wrap_prose_at_most(Face::Body, 26, &line, right - left, 2).iter().enumerate() {
                self.text.draw(c, Face::Body, 26, left, ly + k as i32 * lh, pal().chalk, l);
            }
        }
    }
}

impl App {
    /// Shelf space switched on with `n` places (or to `n` from another number), filled as `fill` says: the games played
    /// last or the favourites first, then by name. Saved; Home and the rows follow.
    pub(crate) fn shelf_space_fill(&mut self, n: u32, fill: pocket_ui::shelf_space::Fill) {
        let recent: Vec<PathBuf> = self.recents.list.iter().map(|r| r.path.clone()).collect();
        let favourites: Vec<PathBuf> = self.favorites.list.iter().map(|f| f.path.clone()).collect();
        let mut all: Vec<(String, PathBuf)> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| (g.name.to_lowercase(), g.path.clone()))).collect();
        all.sort();
        let all: Vec<PathBuf> = all.into_iter().map(|a| a.1).collect();
        let on_card: std::collections::HashSet<&PathBuf> = all.iter().collect();
        let order: Vec<PathBuf> = pocket_ui::shelf_space::order(fill, &recent, &favourites, &all).into_iter().filter(|p| on_card.contains(p)).collect();
        let mut next = self.shelf_space.clone();
        next.forget_missing(|p| on_card.contains(&p.to_path_buf()));
        next.switch_on(n, order);
        if self.shelf_space_commit(next) {
            self.shelf_space_changed(true);
        }
    }

    /// Home's rows, the systems' rows and the crate after the shelf changed.
    fn shelf_space_changed(&mut self, reset_to_start: bool) {
        let at = self.items.get(self.sel).copied();
        self.rebuild();
        if let Some(i) = at.and_then(|at| self.items.iter().position(|x| *x == at)) {
            self.sel = i;
            self.prev_sel = i;
        } else if reset_to_start {
            if self.screen == Screen::Home && !self.kids_live() && !self.big_live() {
                self.sel = Item::first_row(&self.items);
            } else {
                self.sel = 0;
            }
            self.prev_sel = self.sel;
        }
        self.cabinet.clear_scroll();
        self.request_redraw();
    }

    /// Settings → Games → Shelf space's value: "Off", or the places.
    pub(crate) fn shelf_space_value(&self) -> String {
        self.shelf_space.limit.map_or_else(|| "Off".to_string(), |n| n.to_string())
    }

    /// Left/Right (A: forward) on Settings → Games → Shelf space: Off, 10, 20, 50. Off to a number asks which games go on
    /// the shelf (the dialog, `rescue::DialogKind::ShelfSpace`); a number to another keeps what is on the shelf (as far as
    /// it fits, filling up with the games played last); Off puts every game back on the shelf.
    pub(crate) fn shelf_space_step(&mut self, forward: bool) {
        let steps: Vec<Option<u32>> = std::iter::once(None).chain(pocket_ui::shelf_space::CHOICES.iter().map(|n| Some(*n))).collect();
        let at = steps.iter().position(|s| *s == self.shelf_space.limit).unwrap_or(0);
        let next = steps[if forward { (at + 1) % steps.len() } else { (at + steps.len() - 1) % steps.len() }];
        match (self.shelf_space.limit, next) {
            (_, None) => {
                let mut next = self.shelf_space.clone();
                next.switch_off();
                if self.shelf_space_commit(next) {
                    self.shelf_space_changed(true);
                }
            }
            (None, Some(n)) => {
                self.leave = Some(pocket_ui::rescue::Dialog { sel: 1, ..pocket_ui::rescue::Dialog::new(pocket_ui::rescue::DialogKind::ShelfSpace(n)) });
                self.request_redraw();
            }
            (Some(_), Some(n)) => self.shelf_space_fill(n, pocket_ui::shelf_space::Fill::Recent),
        }
        self.save_settings();
    }

    /// The game card's Shelf space row: "Into the crate" while the game stands on the shelf, or "Put on shelf" while
    /// it waits in the crate (only for local catalog games, never non-local server entries).
    pub(crate) fn card_crate_row(&self, path: &std::path::Path) -> Option<pocket_ui::game_card_model::CuratorRow> {
        if !self.shelf_space.on() {
            return None;
        }
        let local = self.item_of_path(path).is_some();
        let has_on_screen_shelf = local && !self.shelf_space.on_shelf(path) && self.shelf_space.free() == 0 && self.crate_stalest().is_some();
        card_crate_row_for(&self.shelf_space, local, path, has_on_screen_shelf)
    }

    /// A on the game card's `RowKind::Crate` row: takes an on-shelf game into the crate, puts a crate game onto a free
    /// spot, or opens the crate's swap picker when the shelf is full.
    pub(crate) fn card_crate_action(&mut self) {
        if !self.shelf_space.on() {
            return;
        }
        let Some(path) = self.card.as_ref().map(|o| o.path.clone()) else { return };
        let Some(item) = self.item_of_path(&path) else { return };
        let stalest = (self.shelf_space.on() && !self.shelf_space.on_shelf(&path) && self.shelf_space.free() == 0)
            .then(|| self.crate_stalest())
            .flatten();
        match card_crate_plan(&self.shelf_space, true, &path, stalest) {
            None => {}
            Some(CardCratePlan::PutAway) => {
                let mut next = self.shelf_space.clone();
                if !next.put_away(&path) || !self.shelf_space_commit(next) {
                    return;
                }
                let name = self.crate_title(item);
                self.card = None;
                self.shelf_space_changed(false);
                self.toast = Some((format!("{name} is in the crate now"), Instant::now()));
                self.toast_over_page = false;
            }
            Some(CardCratePlan::PutFree) => {
                let shown: Vec<PathBuf> = self.crate_shelf().into_iter().filter_map(|i| self.path_of(i)).collect();
                let Some(next) = with_game(&self.shelf_space, &path, None, &shown) else {
                    return;
                };
                if !self.shelf_space_commit(next) {
                    return;
                }
                let name = self.crate_title(item);
                self.card = None;
                self.shelf_space_changed(false);
                self.toast = Some((format!("{name} is on the shelf now"), Instant::now()));
                self.toast_over_page = false;
            }
            Some(CardCratePlan::SwapPick(sel)) => {
                // Clear overlays above Screen::Crate so the swap picker is immediately visible and interactive.
                self.card = None;
                self.console = None;
                self.series.page = None;
                if self.find.is_open() {
                    self.close_search();
                }
                self.switcher = None;
                self.curator.page = None;
                self.home_item = Some(Item::Crate);
                self.screen = Screen::Crate;
                self.rebuild();
                if let Some(at) = self.items.iter().position(|i| *i == item) {
                    self.sel = at;
                    self.prev_sel = at;
                    self.moved_at = Instant::now() - Duration::from_secs(2);
                }
                self.crate_ui.pick = Some(Pick { inn: path, sel, moved_at: pocket_ui::frame_clock::now() });
                self.cabinet.clear_scroll();
                self.request_redraw();
            }
        }
    }

    /// Kept for `app_curator::curator_card_row`: delegates to [`Self::card_crate_action`].
    pub(crate) fn card_into_crate(&mut self) {
        self.card_crate_action();
    }

    /// The crate's hints: A takes the game out (or, picking, swaps), B goes back (or stops picking), X its card.
    pub(crate) fn crate_hints(&self, hints: Vec<(&'static str, &'static str)>) -> Vec<(&'static str, &'static str)> {
        if self.crate_ui.swap.is_some() {
            return vec![];
        }
        if self.crate_ui.pick.is_some() {
            return vec![("A", "Swap"), ("B", "Cancel")];
        }
        if self.items.is_empty() {
            return vec![("B", "Back")];
        }
        let take = if self.shelf_space.free() > 0 { "Onto the shelf" } else { "Swap" };
        let mut out = vec![("A", take), ("B", "Back")];
        out.extend(hints.into_iter().filter(|h| h.0 == "X" || h.0 == "SELECT" || h.0 == "START"));
        out
    }

    /// `--snapshot crate:<row>[:pick:<k>|:swap:<k>:<ms>|:home|:ask|:clip:<k>|:rests|:boxes|:cost|:press:<buttons>]`: the crate in the Shelf look on the snapshot's
    /// library, with Shelf space on (`POCKETUI_SNAPSHOT_SHELF_SPACE`, 10 places when not given), game `<row>` of the crate
    /// selected; `pick:<k>`: making room, the shelf's game `<k>` picked; `swap:<k>:<ms>`: `<ms>` into the swap with it
    /// (`<k>` = `free`: onto a free place); `home`: Home with the Crate row selected; `ask`: the question of switching it on; `clip:<k>`: the whole way as 60 frames a second into `<out>.rgb` (raw `bgr0`);
    /// `rests`: the physics check of every selection, every pick and swaps at twenty moments each (`scene_check`);
    /// `boxes`: every selection at rest, the boxes painted and the ones the view's edge cuts (`crate_boxes`);
    /// `cost`: the spines a frame asks for and its CPU time, at rest, picking and swapping (`crate_cost`);
    /// `press:<buttons>`: buttons pressed one after the other, what each did in words (`crate_presses`).
    pub(crate) fn crate_snapshot(&mut self, rest: &str, w: u32, h: u32, out: &str) {
        self.shelf_snapshot(":shelf");
        // `POCKETUI_SNAPSHOT_SHELF_SPACE`: the places (10 when not given), filled with the games played last.
        let n = std::env::var("POCKETUI_SNAPSHOT_SHELF_SPACE").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let press = rest.split(':').nth(1) == Some("press");
        // Buttons are pressed on the library's own shelf, with any game on it that the card has lost.
        if !press || !self.shelf_space_on() {
            self.shelf_space_fill(n, pocket_ui::shelf_space::Fill::Recent);
        }
        self.cabinet.inline = true;
        self.screen = super::Screen::Crate;
        self.rebuild();
        let parts: Vec<&str> = rest.split(':').collect();
        let row: usize = parts.first().and_then(|r| r.parse().ok()).unwrap_or(0);
        self.sel = row.min(self.items.len().saturating_sub(1));
        self.prev_sel = self.sel;
        self.moved_at = Instant::now() - Duration::from_secs(2);
        let mut buf = vec![0u32; (w * h) as usize];
        let base = Instant::now();
        let inn = self.items.get(self.sel).and_then(|i| self.path_of(*i));
        let out_of = |app: &App, k: &str| -> Option<PathBuf> { k.parse::<usize>().ok().and_then(|k| app.shelf_space.shelf.get(k).cloned()) };
        match parts.get(1).copied() {
            Some("pick") => {
                let k = parts.get(2).and_then(|k| k.parse().ok()).unwrap_or(0);
                self.crate_ui.pick = inn.map(|inn| Pick { inn, sel: k, moved_at: pocket_ui::frame_clock::now() - Duration::from_secs(2) });
            }
            Some("swap") => {
                let ms: u64 = parts.get(3).and_then(|m| m.parse().ok()).unwrap_or(0);
                let out = parts.get(2).and_then(|k| out_of(self, k));
                if out.is_none() {
                    self.shelf_space.limit = Some(self.shelf_space.shelf.len() as u32 + 1);
                }
                if let Some(inn) = inn {
                    self.crate_start(inn, out);
                }
                if let Some(s) = self.crate_ui.swap.as_mut() {
                    s.at = base;
                }
                pocket_ui::frame_clock::freeze(base + Duration::from_millis(ms));
            }
            // Home with the Crate row selected; the question that comes with switching it on.
            Some("home") => {
                self.screen = super::Screen::Home;
                self.rebuild();
                self.sel = self.items.iter().position(|i| *i == Item::Crate).unwrap_or(0);
                self.prev_sel = self.sel;
            }
            // Home with the crate: every selection checked for what rests where, and the crate's size as recorded.
            Some("home-rests") => {
                self.screen = super::Screen::Home;
                self.rebuild();
                return self.home_rests(w, h);
            }
            Some("ask") => {
                self.leave = Some(pocket_ui::rescue::Dialog { sel: 1, ..pocket_ui::rescue::Dialog::new(pocket_ui::rescue::DialogKind::ShelfSpace(n)) });
            }
            Some("clip") => return self.crate_clip(parts.get(2).copied().unwrap_or("0"), w, h, out),
            Some("rests") => return self.crate_rests(w, h),
            Some("boxes") => return self.crate_boxes(w, h),
            Some("cost") => return self.crate_cost(w, h),
            Some("press") => return self.crate_presses(parts.get(2).copied().unwrap_or("")),
            _ => {}
        }
        let mut c = super::snap_canvas(&mut buf, w, h);
        self.paint(&mut c);
        // The question over the page, as the real draw puts it (`paint_leave`).
        self.paint_leave(&mut c);
        super::write_png(&buf, w, h, out);
        pocket_ui::frame_clock::thaw();
    }

    /// `crate:<row>:press:<button>,…`: each button pressed as a player's is (`press`), then one line: `crate press <button>
    /// sel=<i> of=<games> pick=<place on the shelf, or -> way=<0|1> game=<selected> toast=<line, or ->`. `land`: the two
    /// cases are where they go. `refuse`: from here on nothing can be written into the data folder.
    fn crate_presses(&mut self, buttons: &str) {
        for name in buttons.split(',') {
            match name {
                "l1" => self.press(Button::L1),
                "r1" => self.press(Button::R1),
                "repeat-l1" => self.repeat_step(Button::L1),
                "repeat-r1" => self.repeat_step(Button::R1),
                "left" => self.press(Button::Left),
                "right" => self.press(Button::Right),
                "a" => self.press(CONFIRM),
                "b" => self.press(CANCEL),
                "land" => self.crate_finish(),
                // A folder inside a file.
                "refuse" => self.data_dir = self.data_dir.join("settings.json"),
                _ => panic!("crate press: no button {name:?}"),
            }
            println!(
                "crate press {name} sel={} of={} pick={} way={} game={} toast={}",
                self.sel,
                self.items.len(),
                self.crate_ui.pick.as_ref().map_or("-".into(), |p| p.sel.to_string()),
                u8::from(self.crate_ui.swap.is_some()),
                self.items.get(self.sel).map(|i| self.crate_title(*i)).unwrap_or_default(),
                self.toast.as_ref().map_or("-", |t| t.0.as_str()),
            );
        }
    }

    /// The clip: the crate, two moves to the right, A, the shelf's stalest game picked, one to the right, A, the swap,
    /// and a moment after; 60 frames a second on the frame clock, into `<out>.rgb`.
    fn crate_clip(&mut self, k: &str, w: u32, h: u32, out: &str) {
        use std::io::Write;
        let mut file = std::io::BufWriter::new(std::fs::File::create(format!("{out}.rgb")).expect("clip file"));
        let mut buf = vec![0u32; (w * h) as usize];
        let base = Instant::now() + Duration::from_secs(3600);
        let free = k == "free";
        if free {
            self.shelf_space.limit = Some(self.shelf_space.shelf.len() as u32 + 1);
        }
        // (frame, button)
        let script: &[(u32, Button)] = &[(40, Button::Right), (70, Button::Right), (130, CONFIRM), (190, Button::Right), (250, CONFIRM)];
        let end = 250 + (pocket_ui::motion::span(pocket_ui::motion::Kind::Move, crate_scene::SWAP).as_millis() as u32 * 60 / 1000) + 90;
        let mut moved_frame = 0u32;
        for frame in 0..end {
            let t = base + Duration::from_micros(frame as u64 * 16_667);
            pocket_ui::frame_clock::freeze(t);
            for &(at, b) in script {
                if at == frame {
                    if b == Button::Right && self.crate_ui.pick.is_none() && self.crate_ui.swap.is_none() {
                        self.prev_sel = self.sel;
                        self.sel = (self.sel + 1).min(self.items.len().saturating_sub(1));
                        moved_frame = frame;
                    } else {
                        self.crate_press(b);
                    }
                    if let Some(p) = self.crate_ui.pick.as_mut() {
                        if p.moved_at > t || frame == at {
                            p.moved_at = t;
                        }
                    }
                    if let Some(s) = self.crate_ui.swap.as_mut() {
                        if frame == at {
                            s.at = t;
                        }
                    }
                }
            }
            // The lift's clock is the real one (`pull_progress`): the move as long ago as on the frame clock.
            self.moved_at = Instant::now() - Duration::from_micros((frame - moved_frame) as u64 * 16_667) - if moved_frame == 0 { Duration::from_secs(2) } else { Duration::ZERO };
            self.paint(&mut super::snap_canvas(&mut buf, w, h));
            // Painted natively, the panel's picture is at the buffer's front (`snap_canvas`).
            let n = super::snapshot_native(w, h).map_or((w * h) as usize, |p| (p.0 * p.1) as usize);
            let bytes: Vec<u8> = buf[..n].iter().flat_map(|p| p.to_le_bytes()).collect();
            file.write_all(&bytes).expect("clip frame");
        }
        pocket_ui::frame_clock::thaw();
        let (pw, ph) = super::snapshot_native(w, h).unwrap_or((w, h));
        println!("crate clip frames={end} size={pw}x{ph}");
    }

    /// Nothing floats in the crate (`scene_check`, tests/scene_rests.rs): every selection of the crate at eight moments of
    /// its way up; picking each game of the shelf; a swap with the first, the middle and the last game of the shelf and
    /// one onto a free place, twenty moments each. Prints `rests frames=… faults=…`, what was seen and each fault.
    /// `crate:<row>:home-rests`: Home in the Shelf look with Shelf space on, every selection at five moments of its way up,
    /// checked by `scene_check`; and the crate as it stands in the row (`home crate <w>x<h>`): the box, wider than high.
    fn home_rests(&mut self, w: u32, h: u32) {
        let mut buf = vec![0u32; (w * h) as usize];
        scene_check::record(true);
        let (mut frames, mut faults, mut sizes) = (0, Vec::new(), Vec::new());
        let at = self.items.iter().position(|i| *i == Item::Crate);
        for i in 0..self.items.len() {
            self.prev_sel = self.sel;
            self.sel = i;
            for ms in [0u64, 60, 160, 400, 800] {
                self.moved_at = Instant::now() - Duration::from_millis(ms);
                scene_check::take();
                self.paint(&mut super::snap_canvas(&mut buf, w, h));
                frames += 1;
                let (objs, surfaces) = scene_check::take();
                if let Some(o) = at.and_then(|c| objs.iter().find(|o| o.what == format!("case {c}") || o.what == format!("shelf 0 case {c}"))) {
                    sizes.push((o.w, o.h));
                }
                for f in scene_check::check(&objs, &surfaces) {
                    faults.push(format!("home, row {i} selected, {ms} ms: {f}"));
                }
            }
        }
        scene_check::record(false);
        println!("rests frames={frames} faults={}", faults.len());
        if let Some((cw, ch)) = sizes.iter().max_by_key(|s| s.0) {
            println!("home crate {cw}x{ch}");
        }
        for f in faults.iter().take(40) {
            println!("rests fault: {f}");
        }
    }

    /// `crate:<row>:boxes`: the crate at rest with each of its games selected in turn, one line each: `crate boxes
    /// sel=<i> painted=<n> of=<m> cut=<k> overlap=<k> peek=<0|1> cover=<per cent> more=<0|1> rest=<0|1>`, the boxes
    /// painted, the row's boxes, the painted ones the view's edge cuts other than the one peeking in from the right
    /// (`rest_boxes`), the ones standing in the box before them, whether the last one peeks in, how much of the view's
    /// width they cover, whether a box reaches past the view's right end, and whether the row stood at rest by whole
    /// boxes (`crate_scene::boxes_fit`).
    fn crate_boxes(&mut self, w: u32, h: u32) {
        let mut buf = vec![0u32; (w * h) as usize];
        for i in 0..self.items.len() {
            self.prev_sel = self.sel;
            self.sel = i;
            self.moved_at = Instant::now() - Duration::from_secs(2);
            self.paint(&mut super::snap_canvas(&mut buf, w, h));
            let (l, r) = self.crate_ui.edges;
            let (cut, overlap, cover) = rest_boxes(&self.crate_ui.painted, (l, r));
            let peek = self.crate_ui.painted.last().is_some_and(|&(x, bw)| x + bw > r);
            println!(
                "crate boxes sel={i} painted={} of={} cut={} overlap={overlap} peek={} cover={cover} more={} rest={}",
                self.crate_ui.painted.len(),
                self.crate_ui.boxes,
                cut.len(),
                u8::from(peek),
                u8::from(self.crate_ui.more),
                u8::from(self.crate_ui.rest)
            );
        }
    }

    /// `crate:<row>:cost`: what a frame of the crate takes, one line each: `crate cost what=<scene> crate=<games>
    /// shelf=<games> spines=<n> bytes=<n> cpu_us=<n>`, the spines the frame asked for (`stand_pic`) with their pixels'
    /// bytes, and the thread's CPU time of the same frame painted again (the least of three, every picture made). The
    /// scenes: the first, the middle and the last game selected; from the middle one the shelf's first, middle and last
    /// game picked to make room; and the swap with the shelf's middle game at five moments.
    fn crate_cost(&mut self, w: u32, h: u32) {
        let mut buf = vec![0u32; (w * h) as usize];
        let (n, shelf) = (self.items.len(), self.shelf_space.shelf.len());
        let mut cost = |app: &mut App, what: String| {
            app.paint(&mut super::snap_canvas(&mut buf, w, h));
            let (spines, bytes) = app.cabinet.spines_of_frame();
            let cpu = (0..3)
                .map(|_| {
                    let t = super::app_cabinet::thread_cpu();
                    app.paint(&mut super::snap_canvas(&mut buf, w, h));
                    super::app_cabinet::thread_cpu() - t
                })
                .min()
                .unwrap_or_default();
            println!("crate cost what={what} crate={n} shelf={shelf} spines={spines} bytes={bytes} cpu_us={}", cpu.as_micros());
        };
        for i in [0, n / 2, n.saturating_sub(1)] {
            (self.sel, self.prev_sel) = (i, i);
            cost(self, format!("select:{i}"));
        }
        (self.sel, self.prev_sel) = (n / 2, n / 2);
        let Some(inn) = self.items.get(self.sel).and_then(|i| self.path_of(*i)) else { return };
        let base = Instant::now();
        pocket_ui::frame_clock::freeze(base);
        for k in [0, shelf / 2, shelf.saturating_sub(1)] {
            self.crate_ui.pick = Some(Pick { inn: inn.clone(), sel: k, moved_at: base - Duration::from_secs(2) });
            cost(self, format!("pick:{k}"));
        }
        let out = self.shelf_space.shelf.get(shelf / 2).cloned();
        self.crate_start(inn, out);
        for percent in [0u32, 25, 50, 75, 95] {
            let Some(len) = self.crate_ui.swap.as_ref().map(|s| s.len()) else { break };
            if let Some(s) = self.crate_ui.swap.as_mut() {
                s.at = base;
            }
            pocket_ui::frame_clock::freeze(base + len * percent / 100);
            cost(self, format!("swap:{percent}"));
        }
        self.crate_ui.swap = None;
        pocket_ui::frame_clock::thaw();
    }

    fn crate_rests(&mut self, w: u32, h: u32) {
        let mut buf = vec![0u32; (w * h) as usize];
        scene_check::record(true);
        let (mut frames, mut faults) = (0, Vec::new());
        let mut kinds = std::collections::BTreeSet::new();
        let mut check = |app: &mut App, what: String, frames: &mut u32, faults: &mut Vec<String>, buf: &mut Vec<u32>| {
            scene_check::take();
            app.paint(&mut super::snap_canvas(buf, w, h));
            *frames += 1;
            let (objs, surfaces) = scene_check::take();
            kinds.extend(objs.iter().map(|o| o.what.replace(|c: char| c.is_ascii_digit(), "#").replace("##", "#").replace("##", "#")));
            kinds.extend(surfaces.iter().map(|s| format!("surface: {}", s.what)));
            for f in scene_check::check(&objs, &surfaces) {
                faults.push(format!("{what}: {f}"));
            }
            // At rest a box stands whole on the screen or is not in the picture, but for the last one peeking in from the
            // right end: never cut by the screen's edge otherwise.
            let (l, r) = app.crate_ui.edges;
            if app.crate_ui.rest {
                for (x, bw) in rest_boxes(&app.crate_ui.painted, (l, r)).0 {
                    faults.push(format!("{what}: a box at {x}..{} is cut by the edge of the view {l}..{r}", x + bw));
                }
            }
        };
        let base = Instant::now();
        // Every selection, eight moments of its way up out of the box.
        for i in 0..self.items.len() {
            self.prev_sel = self.sel;
            self.sel = i;
            for ms in [0u64, 30, 60, 100, 160, 250, 400, 800] {
                self.moved_at = Instant::now() - Duration::from_millis(ms);
                check(self, format!("crate case {i} selected, {ms} ms"), &mut frames, &mut faults, &mut buf);
            }
        }
        self.moved_at = Instant::now() - Duration::from_secs(2);
        let n = self.shelf_space.shelf.len();
        let rows = [0, self.items.len() / 2, self.items.len().saturating_sub(1)];
        for &row in &rows {
            self.sel = row.min(self.items.len().saturating_sub(1));
            let Some(inn) = self.items.get(self.sel).and_then(|i| self.path_of(*i)) else { continue };
            for k in 0..n {
                self.crate_ui.pick = Some(Pick { inn: inn.clone(), sel: k, moved_at: base - Duration::from_secs(2) });
                pocket_ui::frame_clock::freeze(base);
                check(self, format!("crate case {row} out, shelf game {k} picked"), &mut frames, &mut faults, &mut buf);
            }
            self.crate_ui.pick = None;
            let saved = self.shelf_space.clone();
            for k in [Some(0), Some(n / 2), Some(n.saturating_sub(1)), None] {
                let out = k.and_then(|k| self.shelf_space.shelf.get(k).cloned());
                if out.is_none() {
                    self.shelf_space.limit = Some(n as u32 + 1);
                }
                self.crate_start(inn.clone(), out);
                for step in 0..=20u32 {
                    let len = self.crate_ui.swap.as_ref().map_or(Duration::ZERO, |s| s.len());
                    if let Some(s) = self.crate_ui.swap.as_mut() {
                        s.at = base;
                    }
                    // Short of its end: the end itself finishes the swap (the next frame is the crate again).
                    pocket_ui::frame_clock::freeze(base + len.mul_f32(step as f32 / 20.0) - if step == 20 { Duration::from_millis(1) } else { Duration::ZERO });
                    check(self, format!("crate case {row} swapped with shelf game {k:?}, {}0 %", step / 2), &mut frames, &mut faults, &mut buf);
                }
                self.crate_ui.swap = None;
                self.shelf_space = saved.clone();
            }
        }
        pocket_ui::frame_clock::thaw();
        scene_check::record(false);
        println!("rests frames={frames} faults={}", faults.len());
        println!("rests seen: {}", kinds.into_iter().collect::<Vec<_>>().join(" | "));
        for f in faults.iter().take(40) {
            println!("rests fault: {f}");
        }
    }
}

/// A game's id in a row (its system and place).
fn item_id(i: Item) -> u64 {
    match i {
        Item::Game(s, g) => ((s as u64) << 32) | g as u64,
        _ => u64::MAX,
    }
}

use pocket_ui::gfx::{mix, Canvas};

#[cfg(test)]
mod big_card_tests {
    use super::*;
    use pocket_ui::library::{Game, System};

    fn card(systems: &[(&str, usize)]) -> Vec<System> {
        systems
            .iter()
            .map(|&(name, n)| System {
                name: name.into(),
                fullname: name.into(),
                emulator: None,
                core: None,
                emulators: Vec::new(),
                games: (0..n).map(|i| Game { name: format!("{name} {i:06}"), path: format!("/storage/roms/{name}/Game {i:06}.zip").into() }).collect(),
                parts: Vec::new(),
            })
            .collect()
    }

    /// The crate room asks for the shelf's games on every frame (`paint_crate_room`). The R36S card: 179,000 games, a
    /// full shelf of 500. A search through every game per place was 90 million path comparisons a frame; one pass is
    /// cheap. Thread CPU, so a loaded host doesn't fail it.
    #[test]
    fn the_shelf_of_a_big_card_is_found_in_one_pass() {
        let systems = card(&[("zxspectrum", 22_000), ("snes", 13_500), ("gba", 6_000), ("arcade", 137_000)]);
        let paths: Vec<PathBuf> = systems.iter().flat_map(|s| s.games.iter().step_by(357).map(|g| g.path.clone())).take(500).collect();
        assert_eq!(paths.len(), 500);
        let t = crate::app_cabinet::thread_cpu();
        let items = items_in_order(&systems, &paths);
        let took = crate::app_cabinet::thread_cpu() - t;
        assert_eq!(items.len(), 500);
        assert!(took < Duration::from_millis(500), "500 shelf places on 178,500 games took {took:?} of CPU");
    }

    /// In the shelf's order, not the card's; a game gone from the card is left out; the same game in two places is
    /// the first one, as the search by path found it.
    #[test]
    fn the_shelf_keeps_its_own_order_and_leaves_out_what_the_card_lost() {
        let systems = card(&[("gba", 3), ("snes", 2)]);
        let p = |s: &str, i: usize| PathBuf::from(format!("/storage/roms/{s}/Game {i:06}.zip"));
        let shelf = [p("snes", 1), p("gba", 2), p("nes", 0), p("gba", 0)];
        assert_eq!(items_in_order(&systems, &shelf), [Item::Game(1, 1), Item::Game(0, 2), Item::Game(0, 0)]);
        assert!(items_in_order(&systems, &[]).is_empty());
        let mut twice = systems.clone();
        let again = twice[0].games[1].clone();
        twice[1].games.push(again);
        assert_eq!(items_in_order(&twice, &[p("gba", 1)]), [Item::Game(0, 1)]);
    }
}

#[cfg(test)]
mod swap_tests {
    use super::*;

    /// Three consoles of 7, 1 and 12 games: L1/R1 go from console to console, however many games a box has.
    #[test]
    fn l1_and_r1_go_through_the_crate_console_by_console() {
        let items: Vec<Item> = [(0, 7), (2, 1), (5, 12)].iter().flat_map(|&(s, n)| (0..n).map(move |g| Item::Game(s, g))).collect();
        let walk = |mut at: usize, forward: bool, n: usize| -> Vec<usize> {
            (0..n)
                .map(|_| {
                    at = console_jump(&items, at, forward);
                    at
                })
                .collect()
        };
        assert_eq!(walk(3, true, 4), [7, 8, 8, 8], "R1: each next console's first game, and the last console stays");
        assert_eq!(console_jump(&items, 13, true), 13, "no console after the last: the selection stays");
        assert_eq!(walk(13, false, 5), [8, 7, 0, 0, 0], "L1: this console's first game, then each previous console's");
        assert_eq!((console_jump(&[], 0, true), console_jump(&[], 0, false)), (0, 0), "an empty crate");
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(format!("/roms/{s}"))
    }

    /// Settings → Games → Shelf space switched off while the card can't be written: it stays on, and the line that says so
    /// shows over the Settings page. Written, it is off without a line.
    #[test]
    fn a_setting_the_card_refuses_is_told_over_settings_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a file");
        std::fs::write(&file, "x").unwrap();
        let mut space = ShelfSpace::default();
        space.switch_on(10, [p("a")]);
        let mut off = space.clone();
        off.switch_off();

        let (mut toast, mut over_page) = (None, false);
        assert!(!save_shelf(&mut space, off.clone(), &file, &mut toast, &mut over_page), "a file is no data folder");
        assert!(over_page, "the line must show over Settings");
        assert_eq!(toast.map(|t| t.0).as_deref(), Some(NOT_SAVED));
        assert_eq!(space.limit, Some(10), "the setting stays as it was");

        let (mut toast, mut over_page) = (None, false);
        assert!(save_shelf(&mut space, off, dir.path(), &mut toast, &mut over_page));
        assert!(toast.is_none() && !over_page && space.limit.is_none());
    }

    #[test]
    fn a_game_takes_the_picked_ones_place_or_a_free_one_or_nothing_changes() {
        let mut space = ShelfSpace::default();
        space.switch_on(3, [p("lost"), p("a"), p("b")]);
        let shown = [p("a"), p("b")];
        assert_eq!(with_game(&space, &p("x"), Some(&p("b")), &shown).unwrap().shelf, [p("lost"), p("a"), p("x")]);
        assert!(with_game(&space, &p("x"), Some(&p("gone")), &shown).is_none(), "the picked game left the shelf meanwhile");
        assert!(with_game(&space, &p("a"), Some(&p("b")), &shown).is_none(), "it is on the shelf already");
        assert_eq!(with_game(&space, &p("x"), None, &shown).unwrap().shelf, [p("a"), p("b"), p("x")], "a lost game's place is free");
        assert!(with_game(&space, &p("x"), None, &[p("lost"), p("a"), p("b")]).is_none(), "a full shelf has no place without a pick");
    }

    /// Game card's Shelf space row (`RowKind::Crate`): hidden when off or for non-local server games; shows
    /// "Into the crate" for on-shelf games and "Put on shelf" for local crate games, choosing a free spot directly or
    /// the deliberate swap picker (`SwapPick`) when the shelf is full.
    #[test]
    fn card_put_on_shelf_handles_local_free_full_and_non_local_games() {
        let off = ShelfSpace::default();
        assert!(card_crate_row_for(&off, true, &p("a"), false).is_none(), "off: no row");
        assert_eq!(card_crate_plan(&off, true, &p("a"), None), None);

        let mut space = ShelfSpace::default();
        space.switch_on(2, [p("a"), p("b")]);
        // Non-local (e.g. RomM OffShelf) games never offer Put on shelf.
        assert!(card_crate_row_for(&space, false, &p("romm-only"), true).is_none());
        assert_eq!(card_crate_plan(&space, false, &p("romm-only"), Some(0)), None);

        // Local game already on the shelf: Into the crate.
        let on_row = card_crate_row_for(&space, true, &p("a"), true).expect("on-shelf row");
        assert_eq!(on_row.kind, pocket_ui::game_card_model::RowKind::Crate);
        assert_eq!(on_row.title, "Into the crate");
        assert_eq!(card_crate_plan(&space, true, &p("a"), Some(0)), Some(CardCratePlan::PutAway));

        // Local crate game with a full shelf: Put on shelf opens deliberate swap picker on stalest shelf game.
        let full_row = card_crate_row_for(&space, true, &p("c"), true).expect("full-shelf row");
        assert_eq!(full_row.kind, pocket_ui::game_card_model::RowKind::Crate);
        assert_eq!(full_row.title, "Put on shelf");
        assert_eq!(full_row.line, "Shelf is full · open Crate to swap it in");
        assert_eq!(card_crate_plan(&space, true, &p("c"), Some(1)), Some(CardCratePlan::SwapPick(1)));

        // Full limit, but every shelf path is missing from the card (`stalest == None`): puts straight on a free spot.
        let missing_row = card_crate_row_for(&space, true, &p("c"), false).expect("missing-shelf row");
        assert_eq!(missing_row.title, "Put on shelf");
        assert_eq!(missing_row.line, "Take it out of the crate onto a free spot");
        assert_eq!(card_crate_plan(&space, true, &p("c"), None), Some(CardCratePlan::PutFree));

        // Local crate game with a free spot: Put on shelf goes straight onto the shelf and saves atomically.
        assert!(space.put_away(&p("b")));
        let free_row = card_crate_row_for(&space, true, &p("c"), false).expect("free-spot row");
        assert_eq!(free_row.title, "Put on shelf");
        assert_eq!(free_row.line, "Take it out of the crate onto a free spot");
        assert_eq!(card_crate_plan(&space, true, &p("c"), None), Some(CardCratePlan::PutFree));

        let dir = tempfile::tempdir().unwrap();
        let next = with_game(&space, &p("c"), None, &[p("a")]).expect("free spot accepts c");
        let (mut toast, mut over_page) = (None, false);
        assert!(save_shelf(&mut space, next, dir.path(), &mut toast, &mut over_page));
        assert!(space.on_shelf(&p("c")) && space.free() == 0);
        assert_eq!(ShelfSpace::load(dir.path()), space);
    }
}

#[cfg(test)]
mod row_fit_tests {
    use super::*;
    use pocket_ui::media::Medium;

    /// The crate is laid out from `case_at` and paints `stand_pic`'s pictures: both have the same size for every medium,
    /// closed and as a frozen game's open case, at the scales the crate's row uses.
    #[test]
    fn a_case_is_laid_out_in_the_size_its_picture_is_made() {
        use pocket_ui::media;
        use pocket_ui::cabinet_art::Look;
        let mut text = pocket_ui::text::Text::new();
        let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
        let systems = [
            "gb", "gbc", "gba", "snes", "nes", "n64", "megadrive", "mastersystem", "gamegear", "pcengine", "neogeo", "ngp", "wonderswan", "lynx", "atari2600", "nds", "3ds", "psx", "ps2", "gamecube", "wii", "psp",
            "dreamcast", "saturn", "xbox", "arcade", "ports", "pico-8", "c64", "amiga", "zxspectrum", "fds", "dos", "psvita",
        ];
        for g in [1.0, 1.5, 2.0, 2.5, 3.0, 3.0 * 20.0 / 24.0, 3.0 * 17.0 / 24.0, 4.0] {
            let k = g / media::shelf_scale();
            for m in Medium::ALL {
                for tape in [false, true] {
                    let look = Look { tape, ..look };
                    let pic = media::spine_with(&mut text, m, k, look, "Made-up Quest", 24.0);
                    assert_eq!((pic.w, pic.h), { let c = case_at(m, false, g); (c.w, c.h) }, "{m:?} at {g}, tape {tape}");
                }
            }
            for system in systems {
                let m = Medium::of(system);
                let spine = media::spine_with(&mut text, m, k, look, "Made-up Quest", 24.0);
                let ajar = media::ajar_spine(&mut text, spine, media::game_in(system, std::path::Path::new("/roms/Game (USA).rom")), g, look);
                assert_eq!((ajar.w, ajar.h), { let c = case_at(m, true, g); (c.w, c.h) }, "{system} ({m:?}) open at {g}");
            }
        }
    }

    /// The screens the Shelf look is laid out on (`scaled_layout`): 640x480 and 720x480 at twice their size, the CubeXX's
    /// 720x720 at 1440x1440 (and 720x720 as it is), the Brick's 1024x768, the Smart Pro's 1280x720, 1280x800, the Mini
    /// V2's 1240x1080, 1920x1080, and an Android phone upright (720x1600).
    const SCREENS: [(i32, i32); 10] = [(1280, 960), (1440, 960), (1440, 1440), (720, 720), (1024, 768), (1280, 720), (1280, 800), (1240, 1080), (1920, 1080), (720, 1600)];

    /// A library's consoles in the crate's order: a mix of cartridge boxes and discs, and the widest spines only.
    const MIXED: [Medium; 6] = [Medium::Gba, Medium::Snes, Medium::Ps1, Medium::MegaDrive, Medium::N64, Medium::Gb];
    const WIDEST: [Medium; 6] = [Medium::Snes; 6];

    /// On every screen, with 1 to 6 consoles of 1 to 14 games (a full box), moving through every game and back as the
    /// painter scrolls (`crate_scene::rest_scroll`): where the boxes fit the view, each box at rest is whole on the screen
    /// or not in the picture but for the last one peeking in from the right end, no two stand in each other, the
    /// selected game's box is whole on it, and with more boxes to the right they cover at least three fifths of the
    /// view's floor; where a box is wider than the view even at the
    /// least scale, the row scrolls case by case and the selected case stands whole in view. The cases are made smaller
    /// than five sixths of the shelf's only for a box to fit alone, never under two thirds, and not at all when the
    /// boxes fit at its own size; four consoles of seven games (a mix of cartridge boxes and discs) all stand on the
    /// Smart Pro's 1280x720 at once, and a full box of the widest spines stands whole on the CubeXX's 720x720.
    #[test]
    fn every_box_of_the_crate_is_whole_on_the_screen_or_not_in_the_picture() {
        for (w, h) in SCREENS {
            let lay = shelf_layout(w, h, TALLEST);
            let view = lay.right - lay.left;
            for media in [MIXED, WIDEST] {
                for consoles in 1..=6usize {
                    for games in 1..=crate_scene::PER_BOX {
                        let at = format!("{w}x{h}, {consoles} consoles of {games} games ({:?} first)", media[0]);
                        let kinds: Vec<Medium> = media[..consoles].iter().flat_map(|&m| std::iter::repeat_n(m, games)).collect();
                        let groups = vec![games; consoles];
                        let sizes = |g: f32| kinds.iter().map(|&m| case_at(m, false, g)).collect::<Vec<_>>();
                        let g = crate_scene::row_scale(&groups, &sizes, lay.f, view);
                        let least = lay.f * crate_scene::BOX_LEAST_24THS as f32 / 24.0;
                        assert!(g <= lay.f && g >= least - 0.001, "{at}: the spines at {g} screen pixels a template pixel, the shelf's at {}", lay.f);
                        let own = crate_scene::lay(&groups, &sizes(lay.f), lay.f, crate_scene::room(lay.f));
                        if own.len + 2 * crate_scene::INSET <= view {
                            assert_eq!(g, lay.f, "{at}: the boxes fit at the shelf's size, yet the spines were made smaller");
                        }
                        let cases = sizes(g);
                        let laid = crate_scene::lay(&groups, &cases, g, crate_scene::room(g));
                        let fit = crate_scene::boxes_fit(&laid, view);
                        if !fit {
                            let small = crate_scene::lay(&groups, &sizes(least), least, crate_scene::room(least));
                            assert!(!crate_scene::boxes_fit(&small, view), "{at}: a box is cut, yet every box fits at {least}");
                            assert_eq!(g, least, "{at}: the row scrolls case by case, yet its cases are not at their least");
                        }
                        if matches!((w, h), (1440, 1440) | (720, 720)) && media == WIDEST && games == crate_scene::PER_BOX {
                            assert!(fit, "{at}: a full box of the widest spines is cut at rest");
                        }
                        let all = (w, h) == (1280, 720) && media == MIXED && consoles <= 4 && games <= 7;
                        let mut scroll = 0.0;
                        for sel in (0..kinds.len()).chain((0..kinds.len()).rev()) {
                            scroll = crate_scene::rest_scroll(&laid, sel, cases[sel].w, scroll, view, view / 5);
                            let ox = lay.left + crate_scene::INSET - scroll as i32;
                            if !fit {
                                let x = ox + laid.x[sel];
                                assert!(x >= lay.left && x + cases[sel].w <= lay.right, "{at}: game {sel} selected stands at {x}..{}, out of the view {}..{}", x + cases[sel].w, lay.left, lay.right);
                                continue;
                            }
                            let shown = crate_scene::shown(&laid, ox, lay.left, lay.right, true);
                            let painted: Vec<(i32, i32)> = laid.crates.iter().zip(&shown).filter(|(_, on)| **on).map(|(cr, _)| (ox + cr.x, cr.w)).collect();
                            let (cut, overlap, cover) = rest_boxes(&painted, (lay.left, lay.right));
                            assert!(cut.is_empty(), "{at}, game {sel} selected: boxes {cut:?} cut by the view's edge {}..{} (only the last may peek in from the right)", lay.left, lay.right);
                            assert_eq!(overlap, 0, "{at}, game {sel} selected: boxes stand in each other: {painted:?}");
                            let b = &laid.crates[laid.in_crate[sel]];
                            let bx = ox + b.x;
                            assert!(bx >= lay.left && bx + b.w <= lay.right, "{at}: game {sel} selected, its box at {bx}..{} is not whole on the screen", bx + b.w);
                            if laid.crates.iter().any(|cr| ox + cr.x + cr.w > lay.right) {
                                assert!(cover * 5 >= 100 * crate_scene::COVER_FIFTHS, "{at}, game {sel} selected: more boxes to the right, yet the boxes cover {cover} % of the floor: {painted:?}");
                            }
                            if all {
                                assert_eq!(painted.len(), laid.crates.len(), "{at}, game {sel} selected: {} of {} boxes on the screen", painted.len(), laid.crates.len());
                                assert!(painted.iter().all(|&(x, bw)| x + bw <= lay.right), "{at}, game {sel} selected: a box peeks in, yet all of them fit");
                            }
                        }
                    }
                }
            }
        }
    }
}
