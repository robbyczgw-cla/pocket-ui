//! Several games changed together: Cozy extras → "Pick several games" on a game's card (`game_card::details`).
//!
//! The card closes and the shelf marks its game. A marks or unmarks the game in front, the moves stay the shelf's own,
//! every marked game wears a tick, and the top line counts them ("3 selected"). START opens what can be done to all of
//! them at once, a sheet over the shelf (`app_curator::Page::Pick`): a label, Favourites, a status, Hide from the shelf.
//! B leaves and changes nothing. SELECT stays the shelf's (a tap: the search, held: Recent games), and X and Y do
//! nothing while picking, so no card or star comes up by mistake. There is no delete here on purpose: a slip over
//! several games at once stays easy to take back (hidden games come back from Settings).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use pocket_ui::curator_page::{Sheet, SheetOut};
use pocket_ui::gfx::Canvas;
use pocket_ui::library_meta::Status;
use pocket_ui::pad::Button;
use pocket_ui::palette::pal;
use pocket_ui::touch::Target;

use super::app_curator::Page;
use super::{App, Item, Screen, Theme, CANCEL, CONFIRM};

/// The games marked so far, in the order they were marked: (system, name, path).
#[derive(Default)]
pub(crate) struct Picked {
    pub games: Vec<(String, String, PathBuf)>,
}

impl Picked {
    fn has(&self, path: &std::path::Path) -> bool {
        self.games.iter().any(|g| g.2 == path)
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.games.iter().map(|g| g.2.clone()).collect()
    }
}

/// What the sheet over the shelf lists.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    /// What can be done to the marked games, one row each.
    Actions(Vec<Act>),
    /// The player's labels; the ids line up with the rows.
    Label(Vec<u32>),
    /// `Status::ALL`, in its order.
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Label,
    FavouriteOn,
    FavouriteOff,
    Status,
    Hide,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Label => "Add a label",
            Act::FavouriteOn => "Add to Favourites",
            Act::FavouriteOff => "Remove from Favourites",
            Act::Status => "Set status",
            Act::Hide => "Hide from the shelf",
        }
    }
}

/// "1 game", "3 games": translated in turn where a line says `{t}`.
pub(crate) fn games_word(n: usize) -> String {
    if n == 1 { "1 game".to_string() } else { format!("{n} games") }
}

/// The toast after hiding: how many, and where they come back.
pub(crate) fn hidden_toast(n: usize, android: bool) -> String {
    match (n, android) {
        (1, true) => "1 game hidden. Settings › Games › Hidden games brings it back.".into(),
        (1, false) => "1 game hidden. Settings › System › Storage brings it back.".into(),
        (n, true) => format!("{n} games hidden. Settings › Games › Hidden games brings them back."),
        (n, false) => format!("{n} games hidden. Settings › System › Storage brings them back."),
    }
}

/// The top line while picking.
pub(crate) fn selected_line(n: usize) -> String {
    format!("{n} selected")
}

impl App {
    /// Whether the card of `item` offers "Pick several games": a game on a shelf list of the Shelf, Split or Cabinet look,
    /// the one in front (not a card opened from the search, a connection or Recent games over a game).
    pub(crate) fn pick_offered(&self, item: Item) -> bool {
        matches!(item, Item::Game(..))
            && self.items.get(self.sel) == Some(&item)
            && !self.big_live()
            && !self.kids_live()
            && self.screen != Screen::Crate
            && self.theme != Theme::Big
            && self.running.is_none()
            && self.curator.page.is_none()
            && !self.find.is_open()
            && self.console.is_none()
    }

    /// While picking: the games marked so far.
    pub(crate) fn picking(&self) -> Option<usize> {
        self.pick.as_ref().map(|p| p.games.len())
    }

    fn pick_game(&self, item: Item) -> Option<(String, String, PathBuf)> {
        let Item::Game(s, g) = item else { return None };
        let sys = self.systems.get(s)?;
        let game = sys.games.get(g)?;
        Some((sys.name.clone(), game.name.clone(), game.path.clone()))
    }

    /// A on Cozy extras' "Pick several games": the card closes, its game is the first one marked.
    pub(crate) fn pick_start(&mut self) {
        let Some(open) = self.card.take() else { return };
        self.cabinet.pending_press = None;
        let first = self.items.get(self.sel).copied().filter(|i| *i == open.item).and_then(|i| self.pick_game(i));
        self.pick = Some(Picked { games: first.into_iter().collect() });
        self.toast = None;
    }

    /// A press on the shelf while picking: true when picking took it. The moves (and SELECT) go on to the shelf.
    pub(crate) fn pick_press(&mut self, b: Button) -> bool {
        if self.pick.is_none() {
            return false;
        }
        match b {
            b if b == CONFIRM => match self.items.get(self.sel).copied().and_then(|i| self.pick_game(i)) {
                Some(game) => {
                    let picked = self.pick.as_mut().expect("picking");
                    match picked.games.iter().position(|g| g.2 == game.2) {
                        Some(at) => {
                            picked.games.remove(at);
                        }
                        None => picked.games.push(game),
                    }
                }
                None => pocket_ui::ui_sound::refuse(),
            },
            // B: back to the shelf as it was, nothing changed.
            b if b == CANCEL => self.pick = None,
            Button::Start => {
                // Its release opens Settings on the shelf; here it was the sheet's.
                self.start_tap.disarm();
                if self.picking() == Some(0) {
                    self.toast = Some(("Mark a game with A first.".to_string(), Instant::now()));
                } else {
                    self.open_pick_sheet();
                }
            }
            // The card, the star and the box wait until picking ends.
            Button::North | Button::West | Button::R3 => {}
            _ => return false,
        }
        true
    }

    /// The bar's keys while picking.
    pub(crate) fn pick_hints(&self) -> Option<Vec<(&'static str, &'static str)>> {
        let picked = self.pick.as_ref()?;
        let on = self.items.get(self.sel).copied().and_then(|i| self.pick_game(i)).map(|g| picked.has(&g.2));
        let a = match on {
            Some(true) => "Unmark",
            _ => "Mark",
        };
        Some(vec![("A", a), ("START", "Actions"), ("B", "Cancel")])
    }

    /// A tick on every marked game the look shows: on the top of a spine or a case, at the corner of a large front, at the
    /// end of a list row.
    pub(crate) fn paint_pick_marks(&mut self, c: &mut Canvas) {
        let Some(picked) = self.pick.as_ref() else { return };
        let marked: HashSet<&std::path::Path> = picked.games.iter().map(|g| g.2.as_path()).collect();
        let is_marked = |item: Item| match item {
            Item::Game(s, g) => self.systems.get(s).and_then(|sys| sys.games.get(g)).is_some_and(|game| marked.contains(game.path.as_path())),
            _ => false,
        };
        // The Cabinet's own record of its cases; the other looks' rows are their touch areas.
        let shown: Vec<((i32, i32, i32, i32), Item)> = if self.theme == Theme::Cabinet {
            self.cabinet_cases_drawn()
        } else {
            self.hits
                .targets()
                .iter()
                .filter_map(|(a, t)| match *t {
                    Target::Row(i) => Some(((a.x, a.y, a.w, a.h), *self.items.get(i)?)),
                    _ => None,
                })
                .collect()
        };
        let at: Vec<(i32, i32, i32, i32)> = shown.into_iter().filter(|(_, item)| is_marked(*item)).map(|(a, _)| a).collect();
        for (x, y, w, h) in at {
            pick_tick(c, tick_place((x, y, w, h), TICK_R), TICK_R);
        }
    }

    /// The room a list row keeps at its end for the tick of a marked game while picking; 0 for every other row.
    pub(crate) fn pick_tick_room(&self, item: Item) -> i32 {
        let marked = self.pick.as_ref().is_some_and(|p| self.pick_game(item).is_some_and(|g| p.has(&g.2)));
        if marked { 2 * TICK_R + 24 } else { 0 }
    }

    /// START while picking: what can be done to every marked game.
    fn open_pick_sheet(&mut self) {
        let Some(picked) = self.pick.as_ref() else { return };
        let starred = picked.games.iter().filter(|g| self.favorites.contains(&g.2)).count();
        let mut acts = vec![Act::Label];
        if starred < picked.games.len() {
            acts.push(Act::FavouriteOn);
        }
        if starred > 0 {
            acts.push(Act::FavouriteOff);
        }
        acts.extend([Act::Status, Act::Hide]);
        let sheet = Sheet {
            title: games_word(picked.games.len()),
            rows: acts.iter().map(|a| (a.label().to_string(), None)).collect(),
            sel: 0,
            single: false,
            adjust: None,
        };
        self.curator.page = Some(Page::Pick { sheet, step: Step::Actions(acts) });
    }

    /// A press on the sheet over the shelf (`app_curator::curator_input`); the page that stays, if any.
    pub(crate) fn pick_sheet_press(&mut self, mut sheet: Sheet, step: Step, b: Button) -> Option<Page> {
        match sheet.press(b) {
            SheetOut::None | SheetOut::Adjust(..) => Some(Page::Pick { sheet, step }),
            // B on the actions: back to picking, the marks kept; on a list of labels or statuses: back to the actions.
            SheetOut::Back => match step {
                Step::Actions(_) => None,
                _ => {
                    self.open_pick_sheet();
                    self.curator.page.take()
                }
            },
            SheetOut::Pick(i) => match step {
                Step::Actions(acts) => match acts.get(i).copied() {
                    Some(Act::Label) => {
                        let labels: Vec<(u32, String)> = self.library.stickers().iter().map(|s| (s.id, s.name.clone())).collect();
                        if labels.is_empty() {
                            self.toast = Some(("No labels yet. Make one on a game's card.".to_string(), Instant::now()));
                            return Some(Page::Pick { sheet, step: Step::Actions(acts) });
                        }
                        let rows = labels.iter().map(|(_, n)| (n.clone(), None)).collect();
                        let sheet = Sheet { title: "Add a label".into(), rows, sel: 0, single: false, adjust: None };
                        Some(Page::Pick { sheet, step: Step::Label(labels.into_iter().map(|(id, _)| id).collect()) })
                    }
                    Some(Act::Status) => {
                        // All of them at one status already: that one is ticked.
                        let paths = self.pick.as_ref().map(Picked::paths).unwrap_or_default();
                        let first = paths.first().map(|p| self.library.status(p));
                        let same = first.filter(|s| paths.iter().all(|p| self.library.status(p) == *s));
                        let rows = Status::ALL.iter().map(|s| (s.label().to_string(), Some(Some(*s) == same))).collect();
                        let sel = same.and_then(|s| Status::ALL.iter().position(|a| *a == s)).unwrap_or(0);
                        let sheet = Sheet { title: "Set status".into(), rows, sel, single: true, adjust: None };
                        Some(Page::Pick { sheet, step: Step::Status })
                    }
                    Some(act @ (Act::FavouriteOn | Act::FavouriteOff)) => {
                        self.pick_favourites(act == Act::FavouriteOn);
                        None
                    }
                    Some(Act::Hide) => {
                        self.pick_hide();
                        None
                    }
                    None => Some(Page::Pick { sheet, step: Step::Actions(acts) }),
                },
                Step::Label(ids) => {
                    let Some(&id) = ids.get(i) else { return Some(Page::Pick { sheet, step: Step::Label(ids) }) };
                    let name = sheet.rows[i].0.clone();
                    self.pick_label(id, &name);
                    None
                }
                Step::Status => {
                    let Some(&status) = Status::ALL.get(i) else { return Some(Page::Pick { sheet, step: Step::Status }) };
                    self.pick_status(status);
                    None
                }
            },
        }
    }

    /// Every marked game into Favourites (`on`) or out of them, one write; picking ends.
    fn pick_favourites(&mut self, on: bool) {
        let Some(picked) = self.pick.take() else { return };
        let changed: Vec<&(String, String, PathBuf)> =
            picked.games.iter().filter(|(system, name, path)| self.favorites.set(system, name, path, on)).collect();
        if changed.is_empty() {
            return;
        }
        if let Err(e) = self.favorites.save_now() {
            eprintln!("favorites: not saved: {e}");
            for (system, name, path) in &changed {
                self.favorites.set(system, name, path, !on);
            }
            self.warn("Could not save: is the SD card full?");
            return;
        }
        let n = changed.len();
        self.curator.touch();
        self.rebuild_after_favorites_change();
        // The last ones out of Favourites empty that shelf: back to Home, as Y does.
        if self.screen == Screen::Favorites && self.items.is_empty() {
            self.screen = Screen::Home;
            self.rebuild();
            self.sel = Item::first_row(&self.items);
            self.prev_sel = self.sel;
        }
        let msg = match (on, n) {
            (true, 1) => "Added 1 game to Favourites.".to_string(),
            (true, n) => format!("Added {n} games to Favourites."),
            (false, 1) => "Removed 1 game from Favourites.".to_string(),
            (false, n) => format!("Removed {n} games from Favourites."),
        };
        self.toast = Some((msg, Instant::now()));
    }

    /// Every marked game at `status`, one write; no keepsake card comes up for each one. Picking ends.
    fn pick_status(&mut self, status: Status) {
        let Some(picked) = self.pick.take() else { return };
        match self.library.set_status_many(&picked.paths(), status) {
            Ok(()) => {
                // Play history: "Completed in 2026" needs the day (`play_log`), as on the card.
                for (system, name, path) in &picked.games {
                    pocket_ui::play_log::status(system, name, path, status);
                }
                self.curator.touch();
                let msg = format!("Status for {}: {}", games_word(picked.games.len()), status.label());
                self.toast = Some((msg, Instant::now()));
            }
            Err(e) => {
                eprintln!("library: status not saved: {e}");
                self.warn("Could not save: is the SD card full?");
            }
        }
    }

    /// The label `id` on every marked game, one write. Picking ends.
    fn pick_label(&mut self, id: u32, name: &str) {
        let Some(picked) = self.pick.take() else { return };
        match self.library.add_sticker_many(&picked.paths(), id) {
            Ok(_) => {
                self.curator.touch();
                let msg = format!("Label on {}: {name}", games_word(picked.games.len()));
                self.toast = Some((msg, Instant::now()));
            }
            Err(e) => {
                eprintln!("library: label not saved: {e}");
                self.warn("Could not save: is the SD card full?");
            }
        }
    }

    /// Every marked game hidden from the shelf, one write and one new list. Picking ends.
    fn pick_hide(&mut self) {
        let Some(picked) = self.pick.take() else { return };
        if let Err(e) = self.library.set_hidden_many(&picked.paths()) {
            eprintln!("library: hidden flags not saved: {e}");
            self.warn(pocket_ui::storage_page::save_failed(pocket_ui::device::android_profile()));
            return;
        }
        println!("library: {} games hidden", picked.games.len());
        self.games_left_the_list(&picked.paths().into_iter().collect());
        self.toast = Some((hidden_toast(picked.games.len(), pocket_ui::device::android_profile()), Instant::now()));
    }

    /// `--snapshot pick:<shelf state>:marked=<rows>[:sheet|:status|:label]`: the shelf of `shelf:<shelf state>`
    /// (`app_console::shelf_snapshot`) while picking, the games of those rows ("0,2,3") marked, and the sheet open.
    pub(crate) fn pick_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("pick:") else { return false };
        let (shelf, tail) = rest.split_once(":marked=").unwrap_or((rest, "0"));
        let (rows, sheet) = tail.split_once(':').unwrap_or((tail, ""));
        self.shelf_snapshot(shelf);
        let rows: Vec<usize> = rows.split(',').filter_map(|r| r.parse().ok()).collect();
        let games = rows.iter().filter_map(|&r| self.items.get(r).copied()).filter_map(|i| self.pick_game(i)).collect();
        self.pick = Some(Picked { games });
        if let Some(&last) = rows.last() {
            self.sel = last.min(self.items.len().saturating_sub(1));
            self.prev_sel = self.sel;
        }
        if !sheet.is_empty() {
            self.open_pick_sheet();
            let to = match sheet {
                "status" => Some(Act::Status),
                "label" => Some(Act::Label),
                _ => None,
            };
            if let (Some(act), Some(Page::Pick { sheet, step: Step::Actions(acts) })) = (to, self.curator.page.as_mut()) {
                sheet.sel = acts.iter().position(|a| *a == act).unwrap_or(0);
                self.curator_input(CONFIRM);
            }
        }
        true
    }
}

/// The tick's radius, in the page's pixels.
const TICK_R: i32 = 18;

/// Where the tick of a game painted in `(x, y, w, h)` goes: on the top of an upright spine or case, at the right end of
/// a list row, at the top right corner of a large front.
fn tick_place((x, y, w, h): (i32, i32, i32, i32), r: i32) -> (i32, i32) {
    if h > w {
        (x + w / 2, y + r + 6)
    } else if h < 6 * r {
        (x + w - r - 20, y + h / 2)
    } else {
        (x + w - r - 10, y + r + 10)
    }
}

/// The tick on a marked game: an amber disc with a dark rim, the Completed tick in ink on it.
fn pick_tick(c: &mut Canvas, (cx, cy): (i32, i32), r: i32) {
    c.disc(cx, cy, r + 3, pal().void);
    c.disc(cx, cy, r, pal().amber);
    pocket_ui::game_card::paint_mark(c, cx, cy + 1, Status::Completed, pal().ink);
}
