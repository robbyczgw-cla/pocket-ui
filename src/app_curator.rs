//! Part of the pocket-ui binary: Curator (docs/CURATOR.md). The engine is `pocket_ui::curator` and the pages' logic
//! `pocket_ui::curator_page`; this is the App's side:
//! - the index, built on a thread of its own after the first frame (and again after a change), never while a game
//!   runs; until it is there the Curator entries show no words (a toast or the page says "Getting ready…" when you press one);
//! - Home's Curator row, pinned smart shelves and stickers, the Curator list and the lists they open;
//! - the Lens, the Echoes and Versions pages, the stickers of a game, naming a shelf or sticker;
//! - the order of the Lens's games and of each smart shelf (SELECT on the Lens, a shelf's options), and Just Play's
//!   card (X on its row), which opens the picked game's card with the reason;
//! - the game card's rows, Settings → Curator, and `--snapshot curator:…`.
//!
//! main.rs only carries small hooks: the new items and screens call into here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use pocket_ui::case_stickers::{self, CaseStickers, Kind as CaseKind};
use pocket_ui::cabinet::ShelfKey;
use pocket_ui::curator::prefs::{shelves_moved, Prefs, SmartShelf};
use pocket_ui::curator::sort::Order;
use pocket_ui::curator::surprise::Rng;
use pocket_ui::curator::today::Today;
use pocket_ui::curator::{self, echoes, Facet, Index, Lens, LibraryGame, Mark, Player, SystemName};
use pocket_ui::curator_page::{Clear, ClearKey, ClearSpot, Col, EchoesPage, LensOut, LensPage, ListOut, Sheet, SheetOut, VersionRow, VersionsPage};
use pocket_ui::game_card::{self, CuratorRow, RowKind};
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::keyboard::{Keyboard, Outcome};
use pocket_ui::library_meta::Status;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::app_library::{find_picked, picked, Picked};
use super::{stripe, system_label, system_short, App, Item, Screen, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Curator";
/// Stripe ids for Curator's rows (coloured like a system without one of its own).
const CURATOR_STRIPE: &str = "curator";
const STICKER_STRIPE: &str = "sticker";
/// Games named inline on the card's Echoes row.
const INLINE: usize = 3;
/// Games not on this device named under Echoes, when switched on.
const ELSEWHERE: usize = 6;
/// A shelf that is no longer where the page over it was opened: nothing was written.
const SHELF_CHANGED: &str = "That shelf changed meanwhile. Nothing was changed.";
/// News from the index thread.
pub(crate) enum Event {
    Deferred,
    /// A new index; `gen` is the library generation its catalog was made from. `today`: what
    /// Home's Curator row offers (the day's pick, the games waiting), also from the thread.
    /// `connections`: Connections' index, made with a new catalog (`app_connections`); `rediscover`: Rediscover's games.
    Built {
        gen: u64,
        index: Arc<Index>,
        catalog_ms: u128,
        index_ms: u128,
        today: Today,
        /// The systems hidden from the shelf `today` was made for (`Index::today_on`).
        today_hidden: Vec<String>,
        connections: Option<Arc<pocket_ui::connections::Index>>,
        rediscover: Vec<super::app_connections::Rediscovered>,
    },
    /// Games not on this device for the Echoes page of `seed` (catalog number).
    Elsewhere { seed: usize, names: Vec<String> },
    /// Play history: a period counted on its thread for History or the review (`app_history`).
    History(super::app_history::Counted),
    /// A case-sticker edit could not reach the SD card (also delivered after its sheet is closed).
    StickerSaveFailed(std::io::Error),
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Deferred => write!(f, "Deferred"),
            Event::Built { gen, index, .. } => write!(f, "Built {{ gen: {gen}, games: {} }}", index.len()),
            Event::Elsewhere { seed, names } => write!(f, "Elsewhere {{ seed: {seed}, names: {} }}", names.len()),
            Event::History(_) => write!(f, "History"),
            Event::StickerSaveFailed(e) => write!(f, "StickerSaveFailed({e})"),
        }
    }
}

/// What a shelf's or sticker's options sheet offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Act {
    Edit,
    Rename,
    /// The order of a smart shelf's games.
    Order,
    Pin,
    Delete,
}

/// What a name typed on the keyboard is for.
pub(crate) enum Purpose {
    /// `over`: the shelf it goes over, by its place and name (`App::shelf_still_at`); None makes a new one.
    SaveShelf { lens: Lens, over: Option<(usize, String)>, order: Order },
    NewSticker(PathBuf),
    RenameShelf(usize, String),
    RenameSticker(u32),
}

pub(crate) struct NameEntry {
    kb: Keyboard,
    title: String,
    purpose: Purpose,
    /// The page to go back to (the Lens), if any.
    back: Option<Box<Page>>,
}

/// A Curator page over the shelf or the card.
pub(crate) enum Page {
    Lens(LensPage),
    Echoes(EchoesPage),
    Versions(VersionsPage),
    /// The stickers of a game, over its card: the case stickers first (`case_stickers::Kind::ALL`, as `case` has them,
    /// Game of the year with `year`), then the player's own (`ids` line up with those rows), "New sticker…" last.
    Stickers { sheet: Sheet, path: PathBuf, ids: Vec<u32>, case: CaseStickers, year: u16 },
    /// A smart shelf's or sticker's options, over the Curator list.
    Options { sheet: Sheet, item: Item, acts: Vec<Act> },
    /// The order of the games: over the Lens (`back`, which takes the choice), or over the Curator list for smart shelf
    /// `shelf` (saved at once).
    Order { sheet: Sheet, back: Option<Box<Page>>, shelf: Option<usize> },
    Name(Box<NameEntry>),
    /// Curator → History (`app_history`).
    History(Box<pocket_ui::history_page::HistoryPage>),
    /// The Year or Month in review (`app_history`).
    Review(Box<pocket_ui::history_page::ReviewPage>),
    /// What to do with the games marked on the shelf, over it (`app_pick`).
    Pick { sheet: Sheet, step: super::app_pick::Step },
}

impl Page {
    /// The Lens this page is, or goes back to.
    fn lens_mut(&mut self) -> Option<&mut LensPage> {
        match self {
            Page::Lens(p) => Some(p),
            Page::Order { back, .. } => back.as_deref_mut()?.lens_mut(),
            Page::Name(n) => n.back.as_deref_mut()?.lens_mut(),
            _ => None,
        }
    }

    /// The smart shelf this page is about, by its place.
    fn on_shelf(&self) -> Option<usize> {
        match self {
            Page::Options { item: Item::SmartShelf(i), .. } | Page::Order { back: None, shelf: Some(i), .. } => Some(*i),
            Page::Lens(p) => p.shelf,
            Page::Order { back: Some(b), .. } => b.on_shelf(),
            Page::Name(n) => match &n.purpose {
                Purpose::SaveShelf { over, .. } => over.as_ref().map(|(i, _)| *i),
                Purpose::RenameShelf(i, _) => Some(*i),
                _ => None,
            },
            _ => None,
        }
    }

    /// The smart shelves changed place while this page was open: it goes on with the same shelf, wherever that is now and
    /// whatever its name is. A Lens on one that is gone goes on without a shelf; any other page about it is the caller's.
    fn follow_shelves(&mut self, moved: &[Option<usize>], shelves: &[SmartShelf]) {
        let at = |i: usize| moved.get(i).copied().flatten();
        if let Some(l) = self.lens_mut() {
            l.shelf = l.shelf.and_then(at);
        }
        match self {
            Page::Options { item: Item::SmartShelf(i), .. } | Page::Order { back: None, shelf: Some(i), .. } => *i = at(*i).unwrap_or(*i),
            Page::Name(n) => {
                if let Purpose::SaveShelf { over: Some((i, was)), .. } | Purpose::RenameShelf(i, was) = &mut n.purpose {
                    if let Some(to) = at(*i) {
                        (*i, *was) = (to, shelves[to].name.clone());
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether the Lens itself is in front (true) or something asked over it (false); `None` without a Lens.
    fn lens_in_front(&mut self) -> Option<bool> {
        self.lens_mut()?;
        Some(matches!(self, Page::Lens(_)))
    }
}

/// What the App keeps for Curator.
#[derive(Default)]
pub(crate) struct CuratorUi {
    pub prefs: Prefs,
    pub index: Option<Arc<Index>>,
    /// Bumped when the library is read again: the catalog is made anew.
    library_gen: u64,
    /// The library generation of the catalog in `index`.
    built_gen: Option<u64>,
    /// The open results list can keep using its existing items while the index is rebuilt after a game.
    released_list: Option<(Screen, Vec<Item>)>,
    building: bool,
    /// The player changed something the index shows: a new index when the thread is free.
    dirty: bool,
    pub page: Option<Page>,
    /// Y on the Lens: a tap clears the highlighted facet, a hold every filter (`curator_page::ClearKey`).
    pub clear_key: ClearKey,
    /// The Lens as last left, for this session, and the order its games were shown in.
    lens: Lens,
    order: Order,
    /// "Just Play": the generator (seeded from the clock at the first pick) and the games its card showed since X was last
    /// pressed on the row, so "Another" brings a new one.
    pub(crate) rng: Option<Rng>,
    surprise_seen: Vec<usize>,
    /// Where B goes from a list opened in the Curator list.
    back: Vec<(Screen, Picked)>,
    /// Games on each smart shelf and sticker, for the rows' counts.
    shelf_counts: Vec<usize>,
    sticker_counts: HashMap<u32, usize>,
    /// The first games of the smart shelves and stickers, in their order: their rows' covers on Home and in Curator's list
    /// (`app_home_panel`).
    pub shelf_tops: HashMap<usize, Vec<usize>>,
    pub sticker_tops: HashMap<u32, Vec<usize>>,
    /// What Home's Curator row offers, from the index thread with `index` (`curator::today`).
    pub today: Today,
    /// The systems hidden from the shelf `today` was made for: while Settings › Games › Systems on the shelf says otherwise,
    /// Home shows no pick and no count until the index made for it arrives (`App::curator_today`).
    pub today_hidden: Vec<String>,
    /// Settings → Curator's selected row.
    pub settings_sel: usize,
    /// Play history's pages and rows (`app_history`).
    pub history: super::app_history::HistoryUi,
    /// Connections' index and open list, and Rediscover's games (`app_connections`).
    pub connections: super::app_connections::ConnectionsUi,
}

impl CuratorUi {
    pub fn load(data_dir: &Path) -> CuratorUi {
        CuratorUi { prefs: Prefs::load(data_dir), ..Default::default() }
    }

    /// The player changed a status, a star, a sticker or a preferred version, or played: the index follows.
    pub fn touch(&mut self) {
        self.dirty = true;
    }

    /// The library was read again: a new catalog.
    pub fn library_changed(&mut self) {
        self.released_list = None;
        self.library_gen += 1;
    }

    pub fn release_for_game(&mut self, screen: Screen, items: &[Item]) -> (Option<Arc<Index>>, Arc<pocket_ui::connections::Index>) {
        self.library_gen += 1;
        if matches!(screen, Screen::Shelf(_) | Screen::Sticker(_) | Screen::LensResults) {
            self.released_list = Some((screen, items.to_vec()));
        }
        (self.index.take(), std::mem::take(&mut self.connections.index))
    }

    pub fn released_items(&self, screen: Screen) -> Option<&[Item]> {
        self.released_list.as_ref().filter(|(saved, _)| *saved == screen).map(|(_, items)| items.as_slice())
    }
}

/// Where layer B comes from: the shipped `assets/curatordb.bin` (the hand-made fixture is for tests only).
fn feel_source() -> Box<dyn curator::FeelSource + Send> {
    Box::new(curator::CuratorDbFeel)
}

/// Settings → Curator's rows: the switch, its name, what it does.
pub(crate) const SETTINGS_ROWS: [(&str, &str); 7] = [
    ("Lens & smart shelves", "On Home: find a game by mood, time or how you like to play, and keep what you picked as a smart shelf that updates itself."),
    ("Just Play on Home", "A row on Home: A starts a game that suits you now, X shows it first, with a line why, and Right on that card brings another."),
    ("Similar games on the game card", "More like this: games you own that play alike, each with a short reason."),
    ("Merge versions in mixed lists", "A game you own on several systems shows once in Favourites, smart shelves and Similar games, and starts the version you prefer."),
    ("Games not on this device in Similar games", "Similar games also lists a few games you don't have, from the offline game list. Names only."),
    // Its line over the game is Settings > Playing > Over the game since 2026-10-25 (`over_game`).
    ("Pixel Path in the pause menu", "How a game's picture and sound reach you, stage by stage, graded in colour, in the pause menu of every game. The line beside the picture is under Settings › System › Advanced › Over the game."),
    ("Play history", "Curator › History: what you played this week, month and year, and a Year in review. Kept on this Pocket only. Off: nothing new is recorded, and what was recorded stays."),
];

/// The Pixel Path row of [`SETTINGS_ROWS`].
const PIXEL_PATH_ROW: usize = 5;

/// The rows of [`SETTINGS_ROWS`] this device shows, as its indexes: Pixel Path lives in pocket-core's pause menu, which Android's
/// player doesn't have (`device::ANDROID_HIDES` "pixel_path"), so no switch there that does nothing.
pub(crate) fn shown_rows() -> Vec<usize> {
    shown_rows_in(pocket_ui::device::hides_here("pixel_path"))
}

fn shown_rows_in(no_pixel_path: bool) -> Vec<usize> {
    (0..SETTINGS_ROWS.len()).filter(|i| !(no_pixel_path && *i == PIXEL_PATH_ROW)).collect()
}

pub(crate) fn switch(p: &mut Prefs, row: usize) -> &mut bool {
    match row {
        0 => &mut p.lens,
        1 => &mut p.just_play,
        2 => &mut p.echoes,
        3 => &mut p.merge_versions,
        4 => &mut p.not_on_device,
        5 => &mut p.pixel_path,
        _ => &mut p.history,
    }
}

/// `App::lens_on_home` for these settings and systems: a Lens with no game to find is no row.
fn lens_to_offer(prefs: &Prefs, systems: &[pocket_ui::library::System]) -> bool {
    prefs.lens_alone() && systems.iter().any(|s| !s.games.is_empty())
}

impl App {
    // ---- the index ----------------------------------------------------------------------------------------

    /// Called as the loop goes idle: starts a build when the library or the player's state changed. Never before
    /// the first frame, never while a game runs or the first-start setup is open.
    pub(crate) fn curator_tick(&mut self) {
        // Play history's writer and migration (`app_history`), which also run while a game does.
        self.history_tick();
        let c = &self.curator;
        if c.building || self.running.is_some() || self.pending_launch.is_some() || !self.start_work.settled() || self.setup.is_some() {
            return;
        }
        let need_catalog = c.built_gen != Some(c.library_gen);
        if need_catalog || c.dirty {
            self.curator_build(need_catalog, false);
        }
    }

    /// Gathers what the thread needs (paths and names, a copy of library.json's games) and builds the catalog (when
    /// `catalog`) and the index on it; `now`: right here, for snapshots.
    pub(crate) fn curator_build(&mut self, catalog: bool, now: bool) {
        let old = self.curator.index.as_ref().map(|ix| ix.catalog.clone()).filter(|_| !catalog);
        let games: Vec<LibraryGame> = if old.is_some() {
            Vec::new()
        } else {
            self.systems
                .iter()
                .enumerate()
                .flat_map(|(s, sys)| {
                    sys.games.iter().enumerate().map(move |(g, game)| LibraryGame { at: (s, g), system: sys.name.clone(), path: game.path.clone(), name: game.name.clone(), choice: None, identified: None })
                })
                .collect()
        };
        let systems: Vec<SystemName> = self.systems.iter().map(|s| SystemName { id: s.name.clone(), name: s.fullname.clone(), short: system_short(&self.systems, &s.name) }).collect();
        let player = Player {
            played: self.systems.iter().flat_map(|s| &s.games).filter(|g| self.play_evidence(&g.path).ever_played()).map(|g| g.path.clone()).collect(),
            meta: self.library.games(),
            stickers: self.library.stickers().to_vec(),
            preferred: self.library.preferred().clone(),
            favorites: self.favorites.list.iter().map(|f| f.path.clone()).collect(),
            recents: self.recents.list.iter().map(|r| (r.path.clone(), (r.last_played, r.play_secs))).collect(),
            now: pocket_ui::recents::now_secs(),
        };
        let gen = self.curator.library_gen;
        self.curator.building = true;
        self.curator.dirty = false;
        let data_dir = self.data_dir.clone();
        // Connections and Rediscover take what the EmulationStation gamelists and the play history add (`app_connections`).
        let (gamelist, log) = (self.gamelist.index.clone(), pocket_ui::play_log::view());
        let connections_stale = std::mem::take(&mut self.curator.connections.stale);
        let tz = pocket_ui::appearance::utc_offset_now(player.now as i64);
        // Home's Curator row counts and picks among the systems on the shelf only (`Index::today_on`).
        let hidden = self.hidden.clone();
        let job = move || {
            let t = Instant::now();
            let make_connections = old.is_none() || connections_stale;
            let catalog = match old {
                Some(c) => c,
                None => {
                    let mut games = games;
                    // The names the games' checksums gave (`rom_id`), from the card: nothing is read through here.
                    let pairs: Vec<(String, PathBuf)> = games.iter().map(|g| (g.system.clone(), g.path.clone())).collect();
                    let mut names = pocket_ui::rom_id::known(&data_dir, &pairs);
                    drop(pairs);
                    if pocket_ui::background_io::cancelled() { return None; }
                    for g in &mut games {
                        g.choice = player.meta.get(&g.path.to_string_lossy().into_owned()).and_then(|m| m.choice.clone());
                        g.identified = names.remove(&g.path);
                    }
                    let mut db = pocket_ui::gamedb::GameDb::embedded();
                    Arc::new(curator::build_catalog(&games, systems, &mut db, feel_source().as_ref()))
                }
            };
            if pocket_ui::background_io::cancelled() { return None; }
            // Connections' index with a new catalog or new gamelists: the same games, their developers, publishers, series, genres.
            let connections = make_connections.then(|| Arc::new(pocket_ui::connections::Index::build(super::app_connections::entries(&catalog, &gamelist, &data_dir))));
            let catalog_ms = t.elapsed().as_millis();
            if pocket_ui::background_io::cancelled() { return None; }
            let t = Instant::now();
            let rediscover = super::app_connections::rediscover_input(&catalog, &player, &gamelist, log.as_deref(), player.now, tz);
            let user = curator::user_state(&catalog, &player);
            let index = Arc::new(Index::build(catalog, user));
            let index_ms = t.elapsed().as_millis();
            // Home's Curator row: one draw and one pass over the works, well under a millisecond (`curator::today`).
            let today = index.today_on(&hidden);
            Some(Event::Built { gen, index, catalog_ms, index_ms, today, today_hidden: hidden, connections, rediscover })
        };
        if now {
            self.curator_event(job().unwrap_or(Event::Deferred));
            return;
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            // Behind everything the shelf does: the little cores' spare time is enough.
            #[cfg(target_os = "linux")]
            // SAFETY: setpriority on this thread's own id only changes its scheduling.
            unsafe {
                let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
                libc::setpriority(libc::PRIO_PROCESS, tid, 10);
            }
            let event = pocket_ui::background_io::job(job).flatten().unwrap_or(Event::Deferred);
            let _ = proxy.send_event(UserEvent::Curator(event));
        });
    }

    /// The rows of an open Lens may stand elsewhere in the new index. Its selection goes with them, also while the order or a
    /// name is asked over it, so the page it comes back to stands where it shows (`curator_mark`). On the Lens itself a finger
    /// already down touched a row of the old lists: that touch ends, and nothing takes one until the new lists are painted.
    fn lens_index_changed(&mut self) {
        let c = &mut self.curator;
        let (Some(page), Some(ix)) = (c.page.as_mut(), c.index.as_ref()) else { return };
        let in_front = page.lens_in_front();
        let Some(p) = page.lens_mut() else { return };
        p.clamp(ix);
        if in_front == Some(true) {
            self.end_lens_touch();
        }
    }

    /// What a finger touched is no longer what is in front: its touch ends, and nothing takes one until the next frame.
    fn end_lens_touch(&mut self) {
        self.touch_rec.reset();
        self.hits.clear();
    }

    pub(crate) fn curator_event(&mut self, e: Event) {
        match e {
            Event::Deferred => {
                self.curator.building = false;
                self.curator.dirty = true;
            }
            Event::Built { gen, index, catalog_ms, index_ms, today, today_hidden, connections, rediscover } => {
                self.curator.building = false;
                println!("curator: {} games, catalog {catalog_ms} ms, index {index_ms} ms (library {gen})", index.len());
                let new_catalog = self.curator.index.as_ref().is_none_or(|old| !Arc::ptr_eq(&old.catalog, &index.catalog));
                if gen != self.curator.library_gen {
                    // The library changed while it was built: the next tick makes another.
                    return;
                }
                if new_catalog && matches!(self.curator.page, Some(Page::Echoes(_) | Page::Versions(_))) {
                    // Their numbers are the old catalog's.
                    self.curator.page = None;
                }
                if new_catalog {
                    // So are the games Just Play's card showed.
                    self.curator.surprise_seen.clear();
                }
                self.curator.built_gen = Some(gen);
                self.curator.released_list = None;
                self.curator.index = Some(index);
                if let Some(c) = connections {
                    self.curator.connections.index = c;
                    self.refresh_card_connections();
                    // The shelves by series from the new index, the open one and its card kept by name (`app_series`).
                    self.series_make();
                }
                self.curator.connections.rediscover = rediscover;
                self.curator.today = today;
                self.curator.today_hidden = today_hidden;
                self.curator_counts();
                self.lens_index_changed();
                // An open card shows its rows from the new index (the Echoes row appears).
                self.curator_card_refresh();
                // And an open Credits & links its games by the console's makers (`app_console`).
                self.credits_refresh();
                let item = self.items.get(self.sel).copied();
                let big = self.big_live();
                self.rebuild();
                // Home's rows may have moved by one (a count, merged Favorites): stay on the same entry. Easy's
                // `rebuild` does that itself: a favourite stands twice, and this would take the first.
                if let Some(at) = item.filter(|_| !big).and_then(|it| self.items.iter().position(|i| *i == it)) {
                    self.sel = at;
                    self.prev_sel = at;
                }
                // The cabinet's Curator shelves follow the counts and pins.
                self.cabinet.dirty = true;
            }
            Event::History(c) => self.history_counted(c),
            Event::StickerSaveFailed(e) => self.curator_saved::<()>(Err(e), ""),
            Event::Elsewhere { seed, names } => {
                if let Some(Page::Echoes(p)) = self.curator.page.as_mut() {
                    if p.seed == seed {
                        p.elsewhere = names;
                    }
                }
            }
        }
    }

    /// The games on each smart shelf and sticker, for their rows.
    pub(crate) fn curator_counts(&mut self) {
        let Some(ix) = self.curator.index.clone() else { return };
        let merge = self.curator.prefs.merge_versions;
        self.curator.shelf_counts = self.curator.prefs.shelves.iter().map(|s| ix.list(&ix.matches(&s.lens), merge).len()).collect();
        self.curator.sticker_counts = self.library.stickers().iter().map(|st| (st.id, ix.list(&ix.matches(&sticker_lens(st.id)), merge).len())).collect();
        // The covers of the rows on Home and in Curator's list: every shelf and sticker shows its first games (the
        // counts above matched them all already).
        let top = |lens: &Lens, order: Order| ix.sorted(&ix.matches(lens), merge, order).into_iter().take(pocket_ui::home_panel::MAX_COVERS).collect::<Vec<_>>();
        self.curator.shelf_tops = self.curator.prefs.shelves.iter().enumerate().map(|(i, s)| (i, top(&s.lens, s.order))).collect();
        self.curator.sticker_tops = self.library.stickers().iter().map(|st| (st.id, top(&sticker_lens(st.id), Order::Name))).collect();
    }

    /// The shelves by series were made again: Curator's ways back to a series follow it (`app_series::series_make`).
    pub(crate) fn curator_series_moved(&mut self, map: &dyn Fn(usize) -> Option<usize>) {
        for (screen, picked) in &mut self.curator.back {
            if let Screen::Series(i) = *screen {
                *screen = map(i).map_or(Screen::Home, Screen::Series);
            }
            if let Picked::Other(Item::Series(i)) = *picked {
                *picked = map(i).map_or(Picked::Other(Item::Search), |n| Picked::Other(Item::Series(n)));
            }
        }
    }

    pub(crate) fn curator_follow_library(&mut self, fresh: &[pocket_ui::library::System]) {
        for (screen, _) in &mut self.curator.back {
            if let Screen::Games(s) = *screen {
                *screen = self.systems.get(s)
                    .and_then(|old| fresh.iter().position(|new| new.name == old.name))
                    .map_or(Screen::Home, Screen::Games);
            }
        }
    }

    /// The App's item for a game of the catalog, while the library still has that file there.
    pub(crate) fn curator_item(&self, game: usize) -> Option<Item> {
        let f = self.curator.index.as_ref()?.catalog.games.get(game)?;
        let (s, g) = f.at;
        (self.systems.get(s)?.games.get(g)?.path == f.path).then_some(Item::Game(s, g))
    }

    /// Favorites (and other lists the player made) with each game once, when Settings → Curator says so.
    pub(crate) fn curator_merge(&self, items: Vec<Item>) -> Vec<Item> {
        let Some(ix) = self.curator.index.as_ref().filter(|_| {
            self.curator.prefs.merge_versions && self.curator.built_gen == Some(self.curator.library_gen)
        }) else { return items };
        let games: Vec<usize> = items.iter().filter_map(|it| self.item_rom(*it)).filter_map(|(_, p)| ix.find(&p)).collect();
        if games.len() != items.len() {
            return items;
        }
        ix.merge_versions(&games).into_iter().filter_map(|g| self.curator_item(g)).collect()
    }

    // ---- the Cabinet look ------------------------------------------------------------------------------------------

    /// Curator's shelves in the cabinet (`app_cabinet`), top to bottom: its own boxes (the Lens, every smart shelf and
    /// sticker, as Home's Curator row lists them), the list open from there if it isn't a shelf of its own (the
    /// Lens's games, an unpinned smart shelf or sticker), then the pinned smart shelves and stickers, as on Home.
    /// Only keys: cheap enough to compare every frame, so the shelves are made again when one comes or goes.
    pub(crate) fn cabinet_curator_keys(&self) -> Vec<ShelfKey> {
        let p = &self.curator.prefs;
        let mut keys = Vec::new();
        // The Curator shelf holds History and the review too, once something was played (`app_history`).
        if self.curator_row_on() || self.history_shown() {
            keys.push(ShelfKey::Curator);
        }
        let mut pinned: Vec<ShelfKey> = Vec::new();
        if p.lens {
            pinned.extend(p.shelves.iter().enumerate().filter(|(_, s)| s.pinned).map(|(i, _)| ShelfKey::SmartShelf(i)));
        }
        if let Some(open) = screen_shelf(self.screen).filter(|k| *k != ShelfKey::Curator && !pinned.contains(k)) {
            keys.push(open);
        }
        keys.extend(pinned);
        keys
    }

    /// Whether a shelf of Curator's stands under the consoles instead of over them: without a Curator row of its own (the
    /// Lens by itself beside Just Play, or off) that shelf only holds History, Mystery Box and Rediscover. Over the
    /// consoles it came between a new player's first game and the rest of their games on a 640x480 panel.
    pub(crate) fn curator_shelf_last(&self, key: ShelfKey) -> bool {
        matches!(key, ShelfKey::Curator | ShelfKey::Rediscover) && !self.curator_row_on()
    }

    /// What stands on one of Curator's cabinet shelves.
    pub(crate) fn cabinet_curator_items(&self, key: ShelfKey) -> Vec<Item> {
        match key {
            ShelfKey::Curator => self.curator_hub_items(),
            ShelfKey::Lens => self.curator_items(Screen::LensResults),
            ShelfKey::SmartShelf(i) => self.curator_items(Screen::Shelf(i)),
            ShelfKey::Sticker(id) => self.curator_items(Screen::Sticker(id)),
            ShelfKey::Connection => self.curator_items(Screen::Connection),
            ShelfKey::Rediscover => self.curator_items(Screen::Rediscover),
            _ => Vec::new(),
        }
    }

    /// A smart shelf's name as its plate, title, case and spine get it: the Lens's own wording for them to translate,
    /// a name the player typed marked to stay as typed (`lens::shelf_shown_name`). The stored name stays as it is.
    pub(crate) fn smart_shelf_name(&self, i: usize) -> Option<String> {
        let s = self.curator.prefs.shelves.get(i)?;
        let suggested = self.curator.index.as_ref().map(|ix| ix.suggest_name(&s.lens));
        Some(pocket_ui::curator::lens::shelf_shown_name(&s.name, &s.lens, suggested.as_deref()))
    }

    /// The name on a Curator shelf's plate, and whether it is a sticker's (the plate is a sticker then).
    pub(crate) fn cabinet_curator_plate(&self, key: ShelfKey) -> Option<(String, bool)> {
        match key {
            ShelfKey::Curator => Some(("Curator".into(), false)),
            ShelfKey::Lens => Some((self.curator_screen_title(Screen::LensResults)?, false)),
            ShelfKey::SmartShelf(i) => Some((self.smart_shelf_name(i)?, false)),
            ShelfKey::Sticker(id) => Some((self.library.stickers().iter().find(|s| s.id == id)?.name.clone(), true)),
            ShelfKey::Connection | ShelfKey::Rediscover => Some((self.connection_title(shelf_screen(key)?)?, false)),
            _ => None,
        }
    }

    /// Whether B on this screen goes back along the way it came (the Lens for its games, the Curator list).
    pub(crate) fn curator_has_back(&self) -> bool {
        // A card's list of games goes back to the card (`app_connections`).
        matches!(self.screen, Screen::LensResults | Screen::Connection) || (screen_shelf(self.screen).is_some() && !self.curator.back.is_empty())
    }

    /// The cursor moved to another shelf in the cabinet: B no longer goes back along the way it came.
    pub(crate) fn curator_left(&mut self) {
        self.curator.back.clear();
    }

    /// In the cabinet a list with no games has no shelf to show: it stays closed, with a word.
    fn cabinet_refuses_empty(&mut self, screen: Screen) -> bool {
        if self.theme != pocket_ui::settings::Theme::Cabinet || screen == Screen::Curator || !self.curator_items(screen).is_empty() {
            return false;
        }
        let msg = if self.curator.index.is_none() { "Getting ready…" } else { "No games here yet" };
        self.toast = Some((msg.into(), Instant::now()));
        true
    }



    // ---- Home, the Curator list and its lists ----------------------------------------------------------------

    /// Whether Home has the Curator row (in the Cabinet its shelf) with the Lens in it: Lens & smart shelves on, but for a
    /// new Pocket's Lens by itself (`Prefs::lens_alone`).
    pub(crate) fn curator_row_on(&self) -> bool {
        self.curator.prefs.lens && !self.curator.prefs.lens_alone()
    }

    /// Whether Home has the Lens as a row of its own (`Item::with_lens`; in the Cabinet a box beside Just Play), once there
    /// is a game to find. Kids Mode and Easy have a Home of their own without it.
    pub(crate) fn lens_on_home(&self) -> bool {
        lens_to_offer(&self.curator.prefs, &self.systems)
    }

    /// Home's Curator rows: the Curator row, then pinned shelves and stickers.
    pub(crate) fn curator_home_rows(&self) -> Vec<Item> {
        let p = &self.curator.prefs;
        let mut rows = Vec::new();
        if self.curator_row_on() {
            rows.push(Item::Curator);
            rows.extend(p.shelves.iter().enumerate().filter(|(_, s)| s.pinned).map(|(i, _)| Item::SmartShelf(i)));
        } else if self.history_on_home() {
            // Without a Curator row History stands on Home itself, once something was played.
            rows.push(Item::History);
        }
        // From 15 December to 15 January the year's cards stand on Home (`app_year`).
        with_year_row(rows, self.year_on_home().then(|| self.review_year()))
    }

    /// The Curator list: the Lens, the smart shelves, History and the Year in review, the stickers.
    fn curator_hub_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if self.curator_row_on() {
            items.push(Item::Lens);
            items.extend((0..self.curator.prefs.shelves.len()).map(Item::SmartShelf));
        }
        // Rediscover while there is something in it: a year ago today, or not played for a year; not with its Cozy
        // extra off.
        if pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::Rediscover) && self.rediscover_counts().0 > 0 {
            items.push(Item::Rediscover);
        }
        // Mystery Box 5-minute discovery mode (strictly unplayed games; hidden in Kids Mode and empty libraries).
        if self.mystery_box_available() {
            items.push(Item::MysteryBox);
        }
        if self.history_shown() {
            items.push(Item::History);
            items.extend(self.year_row());
        }
        items
    }

    /// The items of a Curator screen.
    pub(crate) fn curator_items(&self, screen: Screen) -> Vec<Item> {
        if screen == Screen::Curator {
            return self.curator_hub_items();
        }
        if matches!(screen, Screen::Connection | Screen::Rediscover) {
            return self.connection_items(screen);
        }
        let Some(ix) = self.curator.index.as_ref() else { return Vec::new() };
        let lens = match screen {
            Screen::Shelf(i) => self.curator.prefs.shelves.get(i).map(|s| (s.lens.clone(), s.order)),
            Screen::Sticker(id) => Some((sticker_lens(id), Order::Name)),
            Screen::LensResults => Some((self.curator.lens.clone(), self.curator.order)),
            _ => None,
        };
        let Some((lens, order)) = lens else { return Vec::new() };
        ix.sorted(&ix.matches(&lens), self.curator.prefs.merge_versions, order).into_iter().filter_map(|g| self.curator_item(g)).collect()
    }

    pub(crate) fn curator_screen_title(&self, screen: Screen) -> Option<String> {
        let (title, order) = match screen {
            Screen::Curator => ("Curator".to_string(), Order::Name),
            Screen::Shelf(i) => {
                let s = self.curator.prefs.shelves.get(i)?;
                (self.smart_shelf_name(i)?, s.order)
            }
            Screen::Sticker(id) => (self.library.stickers().iter().find(|s| s.id == id)?.name.clone(), Order::Name),
            Screen::Connection | Screen::Rediscover => return self.connection_title(screen),
            Screen::LensResults => match self.curator.index.as_ref() {
                Some(ix) if !self.curator.lens.is_empty() => (format!("Lens: {}", ix.suggest_name(&self.curator.lens)), self.curator.order),
                _ => ("Lens: all games".to_string(), self.curator.order),
            },
            _ => return None,
        };
        // A list in another order than by name says so after its name: "Short RPGs · last played first".
        Some(match order.suffix() {
            Some(how) => format!("{title} · {how}"),
            None => title,
        })
    }

    /// What a Curator screen with nothing on it says.
    pub(crate) fn curator_empty_text(&self) -> Option<(&'static str, &'static str)> {
        if !matches!(self.screen, Screen::Curator | Screen::Shelf(_) | Screen::Sticker(_) | Screen::LensResults | Screen::Connection | Screen::Rediscover) {
            return None;
        }
        // The games went (deleted, the card taken out) while the list was open.
        if matches!(self.screen, Screen::Connection | Screen::Rediscover) {
            return Some(("No games here", "These games aren't on this Pocket any more."));
        }
        Some(match self.curator.index {
            None => ("Getting ready…", "Curator is reading your library. This takes a moment once."),
            Some(_) if matches!(self.screen, Screen::Sticker(_)) => ("No games with this label", "Put it on a game from its card: X, then Stickers."),
            Some(_) => ("No games here", "Nothing in your library matches these filters right now."),
        })
    }

    /// (title, stripe id, text at the spine's end, meta line) of a Curator item.
    pub(crate) fn curator_describe(&self, item: Item) -> (String, String, String, String) {
        let ready = self.curator.index.is_some();
        let games = |n: usize| if n == 1 { "1 game".to_string() } else { format!("{n} games") };
        match item {
            Item::Curator => {
                let (shelves, stickers) = (self.curator.prefs.shelves.len(), { 0 });
                let today = self.curator_today();
                // Nothing before the index, nor while it is made again for other hidden systems (`curator_today`).
                let side = if !ready || today.is_none() {
                    String::new()
                } else if let Some((pick, _)) = today.as_ref().and_then(|t| t.pick.as_ref()) {
                    // The day's pick at the spine's end: Curator says what it has for you before it is opened.
                    format!("Today: {}", pick.title)
                } else {
                    let mut parts = Vec::new();
                    if shelves > 0 {
                        parts.push(if shelves == 1 { "1 shelf".to_string() } else { format!("{shelves} shelves") });
                    }
                    if stickers > 0 {
                        parts.push(if stickers == 1 { "1 label".to_string() } else { format!("{stickers} labels") });
                    }
                    if parts.is_empty() { "Lens".to_string() } else { parts.join(" · ") }
                };
                // The pick and why (`home_panel::curator`); nothing before the index.
                let meta = match today {
                    Some(t) if t.pick.is_some() => pocket_ui::home_panel::curator(Some(t)).line,
                    Some(_) if self.history_shown() => "Lens, smart shelves, labels and your play history".into(),
                    Some(_) => "Lens, smart shelves and labels".into(),
                    None => String::new(),
                };
                ("Curator".into(), CURATOR_STRIPE.into(), side, meta)
            }
            Item::Lens => {
                let side = self.curator.index.as_ref().map_or(String::new(), |ix| {
                    if self.curator.lens.is_empty() {
                        // Nothing picked: what it looks through, not a blank (Split's panel showed an empty slate).
                        let all = ix.count(&ix.matches(&self.curator.lens), self.curator.prefs.merge_versions);
                        pocket_ui::curator::lens::overview(all, ix.shown_facets().len())
                    } else {
                        games(ix.list(&ix.matches(&self.curator.lens), self.curator.prefs.merge_versions).len())
                    }
                });
                // By itself on Home it says what it is for; on Curator's list its name is enough.
                let title = if self.lens_on_home() { pocket_ui::shelf::LENS_ON_HOME } else { "Lens" };
                (title.into(), CURATOR_STRIPE.into(), side, pocket_ui::shelf::LENS_LINE.into())
            }
            Item::SmartShelf(i) => {
                let Some(s) = self.curator.prefs.shelves.get(i) else { return Default::default() };
                let side = if ready { games(self.curator.shelf_counts.get(i).copied().unwrap_or(0)) } else { String::new() };
                let meta = if s.pinned { "Smart shelf, on Home. It updates itself" } else { "Smart shelf. It updates itself" };
                // Its order, when it isn't by name: "… · most played first".
                let meta = match s.order.suffix() {
                    Some(how) => format!("{meta} · {how}"),
                    None => meta.to_string(),
                };
                (self.smart_shelf_name(i).unwrap_or_default(), CURATOR_STRIPE.into(), side, meta)
            }
            Item::Sticker(id) => {
                let Some(s) = self.library.stickers().iter().find(|s| s.id == id) else { return Default::default() };
                let side = if ready { games(self.curator.sticker_counts.get(&id).copied().unwrap_or(0)) } else { String::new() };
                let meta = if s.pinned { "Label, on Home" } else { "Label" };
                (s.name.clone(), STICKER_STRIPE.into(), side, meta.into())
            }
            Item::History | Item::Review(_) => self.history_describe(item),
            Item::Rediscover => {
                let (all, today) = self.rediscover_counts();
                let side = if all == 1 { "1 game".to_string() } else { format!("{all} games") };
                // Short: Split's panel and the Cards look show it on one line.
                let meta = match today {
                    0 => "Not played for a year".to_string(),
                    n => format!("{n} played a year ago today"),
                };
                ("Rediscover".into(), CURATOR_STRIPE.into(), side, meta)
            }
            Item::MysteryBox => {
                let side = match self.mystery_box_unplayed_count() {
                    Some(0) => "All played".to_string(),
                    Some(1) => "1 unplayed".to_string(),
                    Some(n) => format!("{n} unplayed"),
                    None => "5 min".to_string(),
                };
                ("Mystery Box".into(), CURATOR_STRIPE.into(), side, "Try an unplayed game for 5 minutes".into())
            }
            _ => Default::default(),
        }
    }

    /// A on a Curator item.
    pub(crate) fn curator_activate(&mut self, item: Item) {
        let screen = match item {
            Item::Curator => Screen::Curator,
            Item::Lens => return self.open_lens(self.curator.lens.clone(), None),
            Item::History | Item::Review(_) => return self.history_activate(item),
            Item::SmartShelf(i) => Screen::Shelf(i),
            Item::Sticker(id) => Screen::Sticker(id),
            Item::Rediscover => Screen::Rediscover,
            Item::MysteryBox => return self.mystery_box_open_fresh(),
            _ => return,
        };
        if self.cabinet_refuses_empty(screen) {
            return;
        }
        self.cabinet.dirty = true;
        if self.screen == Screen::Home {
            self.home_item = Some(item);
            self.curator.back.clear();
        } else {
            self.curator.back.push((self.screen, picked(item, &self.systems)));
        }
        self.screen = screen;
        self.sel = 0;
        self.rebuild();
    }

    /// B on a Curator screen: back to the list it was opened from (the Lens for its results). False: not ours,
    /// the shelf goes Home as always.
    pub(crate) fn curator_back(&mut self) -> bool {
        if self.screen == Screen::LensResults {
            let lens = self.curator.lens.clone();
            self.back_to_curator_parent();
            self.open_lens(lens, None);
            return true;
        }
        if !matches!(self.screen, Screen::Shelf(_) | Screen::Sticker(_) | Screen::Curator | Screen::Rediscover) {
            return false;
        }
        self.back_to_curator_parent()
    }

    fn back_to_curator_parent(&mut self) -> bool {
        let Some((screen, item)) = self.curator.back.pop() else { return false };
        self.screen = screen;
        self.rebuild();
        self.sel = find_picked(&item, &self.items, &self.systems).unwrap_or(0);
        self.prev_sel = self.sel;
        true
    }

    /// Y on a shelf or sticker: pin it to Home or take it off. False when the selection is something else.
    pub(crate) fn curator_y(&mut self) -> bool {
        match self.items.get(self.sel).copied() {
            Some(Item::SmartShelf(i)) => {
                let Some(s) = self.curator.prefs.shelves.get(i) else { return true };
                let pinned = !s.pinned;
                self.edit_shelves(|p| p.shelves[i].pinned = pinned, if pinned { "On Home" } else { "Off Home" });
                true
            }
            Some(Item::Sticker(id)) => {
                let pinned = !self.library.stickers().iter().any(|s| s.id == id && s.pinned);
                let saved = self.library.set_sticker_pinned(id, pinned);
                self.curator_saved(saved, if pinned { "On Home" } else { "Off Home" });
                self.rebuild();
                true
            }
            Some(Item::JustPlay) => {
                self.mystery_box_open_fresh();
                true
            }
            _ => false,
        }
    }

    /// Whether a shelf or sticker is pinned (the Y hint).
    pub(crate) fn curator_pinned(&self, item: Item) -> bool {
        match item {
            Item::SmartShelf(i) => self.curator.prefs.shelves.get(i).is_some_and(|s| s.pinned),
            Item::Sticker(id) => self.library.stickers().iter().any(|s| s.id == id && s.pinned),
            _ => false,
        }
    }

    /// X on Just Play: its card; on a shelf or sticker: its options. False when the selection is something else.
    pub(crate) fn curator_x(&mut self) -> bool {
        // X on Just Play: the card of the game A would start (docs/CURATOR.md "Just Play").
        if self.items.get(self.sel) == Some(&Item::JustPlay) {
            self.curator_just_play_card(true);
            return true;
        }
        let Some(item) = self.items.get(self.sel).copied().filter(|i| matches!(i, Item::SmartShelf(_) | Item::Sticker(_))) else { return false };
        let pinned = self.curator_pinned(item);
        let mut acts = Vec::new();
        if matches!(item, Item::SmartShelf(_)) {
            acts.extend([Act::Edit, Act::Order]);
        }
        acts.extend([Act::Rename, Act::Pin, Act::Delete]);
        let order = match item {
            Item::SmartShelf(i) => self.curator.prefs.shelves.get(i).map_or(Order::Name, |s| s.order),
            _ => Order::Name,
        };
        let rows = acts
            .iter()
            .map(|a| {
                let label = match a {
                    Act::Edit => "Change the filters".to_string(),
                    Act::Order => format!("Order: {}", order.label()),
                    Act::Rename => "Rename".to_string(),
                    Act::Pin if pinned => "Take off Home".to_string(),
                    Act::Pin => "Show on Home".to_string(),
                    Act::Delete => "Delete".to_string(),
                };
                (label, None)
            })
            .collect();
        let title = self.curator_describe(item).0;
        self.curator.page = Some(Page::Options { sheet: Sheet { title, rows, sel: 0, single: false, adjust: None }, item, acts });
        true
    }

    /// Deletes a sticker everywhere: off every game, out of the smart shelves that filtered on it and the Lens (also
    /// for the web companion, `app_web.rs`). The shelves first: one the card refused would go on filtering on a sticker that
    /// is gone. An error: the sticker is still there.
    pub(crate) fn curator_delete_sticker(&mut self, id: u32) -> std::io::Result<()> {
        let was = self.curator.prefs.shelves.clone();
        let mut shelves = was.clone();
        for s in &mut shelves {
            s.lens.forget(Facet::Stickers, &id.to_string());
        }
        let filtered = shelves != was;
        if filtered {
            self.curator.prefs.edit(&self.data_dir, |p| p.shelves = shelves)?;
        }
        let deleted = self.library.delete_sticker(id);
        match &deleted {
            Ok(()) => self.curator.lens.forget(Facet::Stickers, &id.to_string()),
            Err(_) if filtered => {
                if let Err(e) = self.curator.prefs.edit(&self.data_dir, |p| p.shelves = was) {
                    eprintln!("curator: the shelves stay without the label: {e}");
                }
            }
            Err(_) => {}
        }
        self.curator.touch();
        self.rebuild();
        deleted
    }

    /// The smart shelves, `before` until now, changed from the web companion (`app_web.rs`) or another Pocket
    /// (`app_library_sync`): saved, counted and shown. When the card refuses them they are as before (the file has them so),
    /// and the caller hears so.
    pub(crate) fn curator_prefs_changed(&mut self, before: Vec<SmartShelf>) -> Result<(), String> {
        let lens_row = self.curator.prefs.lens_row;
        self.curator.prefs.curator_stays();
        if let Err(e) = self.curator.prefs.save_shelves(&self.data_dir) {
            eprintln!("curator: can't save the smart shelves: {e}");
            (self.curator.prefs.shelves, self.curator.prefs.lens_row) = (before, lens_row);
            return Err("The Pocket could not save it.".into());
        }
        self.curator_follow_shelves(&before);
        Ok(())
    }

    /// The smart shelves are no longer `before`: everything that holds one by its place goes on with the same shelf (the
    /// selection, the open list and the ways back, the page over them), and Home is made again.
    pub(crate) fn curator_follow_shelves(&mut self, before: &[SmartShelf]) {
        let shelves = self.curator.prefs.shelves.clone();
        let moved = shelves_moved(before, &shelves);
        let at = |i: usize| moved.get(i).copied().flatten();
        self.cabinet.dirty = true;
        // Home may get the Curator row for the Lens, above the selection.
        let keep = super::app_library::KeepSelection::note(&self.items, self.sel, &self.systems).follow_shelves(&moved);
        self.curator.back.retain(|(screen, _)| !matches!(screen, Screen::Shelf(i) if at(*i).is_none()));
        for (screen, picked) in &mut self.curator.back {
            if let Screen::Shelf(i) = *screen {
                *screen = at(i).map_or(Screen::Curator, Screen::Shelf);
            }
            if let Picked::Other(Item::SmartShelf(i)) = *picked {
                *picked = Picked::Other(at(i).map_or(Item::Lens, Item::SmartShelf));
            }
        }
        self.connections_shelves_moved(&moved);
        if let Some(Item::SmartShelf(i)) = self.home_item {
            self.home_item = Some(at(i).map_or(Item::Curator, Item::SmartShelf));
        }
        if let Some((screen, _)) = &mut self.curator.released_list {
            if let Screen::Shelf(i) = *screen {
                *screen = at(i).map_or(Screen::Curator, Screen::Shelf);
            }
        }
        // The page over the shelf. Its shelf may be gone: a Lens keeps what was picked, for a new one (also from under the name
        // that was being typed); its options, order and rename close.
        if let Some(mut page) = self.curator.page.take() {
            let gone = page.on_shelf().filter(|i| at(*i).is_none()).and_then(|i| before.get(i));
            page.follow_shelves(&moved, &shelves);
            self.curator.page = match (gone, page) {
                (None, page) => Some(page),
                (_, Page::Name(n)) => n.back.map(|b| *b),
                (_, mut page) => page.lens_mut().is_some().then_some(page),
            };
            if let Some(gone) = gone {
                // A finger already down touched the page that was there.
                self.end_lens_touch();
                if self.curator.page.is_some() {
                    self.warn(format!("“{}” was deleted. X saves these filters as a new shelf", gone.name));
                } else {
                    self.toast = Some((format!("Deleted “{}”", gone.name), Instant::now()));
                }
            }
        }
        self.curator_counts();
        // The open list itself is gone: back the way it was opened, as B goes.
        let open = match self.screen {
            Screen::Shelf(i) => Some((i, at(i))),
            _ => None,
        };
        match open {
            Some((i, None)) => {
                if let Some(gone) = before.get(i) {
                    self.toast = Some((format!("Deleted “{}”", gone.name), Instant::now()));
                }
                if !self.back_to_curator_parent() {
                    self.screen = Screen::Home;
                    self.rebuild();
                    self.sel = self.home_item.and_then(|item| self.items.iter().position(|i| *i == item)).unwrap_or_else(|| Item::first_row(&self.items));
                    self.prev_sel = self.sel;
                }
            }
            _ => {
                if let Some((_, Some(i))) = open {
                    self.screen = Screen::Shelf(i);
                }
                self.rebuild();
                keep.restore(&self.items, &self.systems, &mut self.sel, &mut self.prev_sel);
            }
        }
    }

    /// Whether the shelf a page was opened on is still the one at its place: nothing is ever written over another one.
    fn shelf_still_at(&self, at: usize, was: &str) -> bool {
        self.curator.prefs.shelves.get(at).is_some_and(|s| s.name == was)
    }

    /// `change` on the smart shelves, saved and shown, with `msg` on screen. None: the card refused it and the player hears so; the
    /// shelves, and every place among them, are as before.
    fn edit_shelves<T>(&mut self, change: impl FnOnce(&mut Prefs) -> T, msg: &str) -> Option<T> {
        let saved = self.curator.prefs.edit(&self.data_dir, change);
        let done = match saved {
            Ok(out) => {
                self.curator_saved(Ok(()), msg);
                Some(out)
            }
            Err(e) => {
                self.curator_saved::<()>(Err(e), msg);
                None
            }
        };
        self.cabinet.dirty = true;
        self.curator_counts();
        self.rebuild();
        done
    }

    fn curator_saved<T>(&mut self, saved: std::io::Result<T>, what: &str) {
        match saved {
            Ok(_) => self.toast = Some((what.to_string(), Instant::now())),
            Err(e) => {
                eprintln!("curator: not saved: {e}");
                self.warn("Could not save: is the SD card full?");
            }
        }
    }

    /// No SD flush on a sticker key press or repeat; only failures need a reply on the UI thread.
    fn save_case_stickers(&mut self, path: &Path, case: CaseStickers) -> std::io::Result<()> {
        let proxy = self.proxy.clone();
        self.library.set_case_stickers_soon(path, case, move |saved| {
            if let Err(e) = saved {
                let _ = proxy.send_event(UserEvent::Curator(Event::StickerSaveFailed(e)));
            }
        })
    }

    // ---- pages ----------------------------------------------------------------------------------------------

    pub(crate) fn open_lens(&mut self, lens: Lens, shelf: Option<usize>) {
        if self.toast.as_ref().is_some_and(|(line, _)| pocket_ui::first_game::home_note(line)) {
            self.toast = None;
        }
        let mut page = LensPage::new(lens, shelf);
        page.order = self.curator.order;
        if let Some(ix) = self.curator.index.as_ref() {
            page.clamp(ix);
        }
        self.curator.page = Some(Page::Lens(page));
    }

    /// A button of the pad while a Curator page is open. On the Lens Y waits for its release or its hold (`ClearKey`);
    /// everything else is a press at once (`curator_input`), and its release does nothing.
    pub(crate) fn curator_button(&mut self, b: Button, pressed: bool, source: usize) {
        // Where the page stands matters to a Y going down and to the release of one that waits; any other button ends a
        // waiting Y wherever it is.
        let y = b == Button::West && (pressed || self.curator.clear_key.wake().is_some());
        let spot = if y { self.clear_spot() } else { None };
        if pressed {
            if !self.curator.clear_key.pressed(b, source, spot, Instant::now()) {
                self.curator_input(b);
            }
        } else if let Some(what) = self.curator.clear_key.released(b, source, spot, Instant::now()) {
            // Its sound follows in `user_event`, as every button's does.
            self.lens_clear(what);
        }
    }

    /// What a Y on the open Lens is about; None without one, with nothing picked, before the index is there, and while a
    /// game starts or runs or the screen is dark.
    fn clear_spot(&self) -> Option<ClearSpot> {
        if self.running.is_some() || self.pending_launch.is_some() || self.sleep.state() != pocket_ui::sleep::State::Awake {
            return None;
        }
        let Some(Page::Lens(p)) = &self.curator.page else { return None };
        p.clear_spot(self.curator.index.as_ref()?)
    }

    /// Y still held on the Lens for `curator_page::CLEAR_HOLD`: every filter goes while Y is down. Only on the page Y went
    /// down on, with nothing over it.
    pub(crate) fn lens_clear_tick(&mut self) {
        if self.curator.clear_key.wake().is_none() {
            return;
        }
        let spot = self.clear_spot().filter(|_| self.on_press_page(Button::West));
        if let Some(what) = self.curator.clear_key.due(spot, Instant::now()) {
            // The hold's sound, as for its release (no input event comes with it).
            let before = self.feedback_view();
            self.lens_clear(what);
            self.sound_after(pocket_ui::ui_sound::Input::Release(Button::West), before);
        }
    }

    fn lens_clear(&mut self, what: Clear) {
        match what {
            Clear::Facet => self.curator_input(Button::West),
            Clear::All => {
                let (Some(Page::Lens(p)), Some(ix)) = (self.curator.page.as_mut(), self.curator.index.as_ref()) else { return };
                p.clear_all(ix);
                self.toast = Some(("All filters cleared".to_string(), Instant::now()));
                // Curator's pages paint their toast themselves (`paint_curator`): not a second one over the hints.
                self.toast_over_page = false;
            }
        }
        self.request_redraw();
    }

    /// Input while a Curator page is open.
    pub(crate) fn curator_input(&mut self, b: Button) {
        // Any button ends a sticker's landing or lift: it sits (or is gone) at once.
        self.end_sticker_press();
        let Some(mut page) = self.curator.page.take() else { return };
        let lens_before = page.lens_in_front();
        let column_before = page.lens_mut().map(|p| p.column());
        self.curator.page = match page {
            Page::Lens(mut p) => {
                let Some(ix) = self.curator.index.clone() else {
                    // Getting ready: only B does something.
                    return self.curator.page = if b == CANCEL { None } else { Some(Page::Lens(p)) };
                };
                match p.press(b, &ix) {
                    LensOut::None => Some(Page::Lens(p)),
                    LensOut::Back => {
                        self.curator.lens = p.lens;
                        // A shelf's order stays the shelf's; the Lens of this session keeps its own.
                        if p.shelf.is_none() {
                            self.curator.order = p.order;
                        }
                        None
                    }
                    LensOut::Order => {
                        let labels: Vec<&str> = Order::ALL.iter().map(|o| o.label()).collect();
                        let at = Order::ALL.iter().position(|o| *o == p.order).unwrap_or(0);
                        Some(Page::Order { sheet: Sheet::choice("Order", &labels, at), back: Some(Box::new(Page::Lens(p))), shelf: None })
                    }
                    LensOut::Show => {
                        self.curator.lens = p.lens.clone();
                        self.curator.order = p.order;
                        if self.cabinet_refuses_empty(Screen::LensResults) {
                            return self.curator.page = Some(Page::Lens(p));
                        }
                        self.cabinet.dirty = true;
                        self.curator.back.push((self.screen, picked(self.items.get(self.sel).copied().unwrap_or(Item::Lens), &self.systems)));
                        self.screen = Screen::LensResults;
                        self.sel = 0;
                        self.rebuild();
                        None
                    }
                    LensOut::Save => {
                        let over = p.shelf.and_then(|i| Some((i, self.curator.prefs.shelves.get(i)?.name.clone())));
                        let name = over.as_ref().map_or_else(|| ix.suggest_name(&p.lens), |(_, name)| name.clone());
                        let purpose = Purpose::SaveShelf { lens: p.lens.clone(), over, order: p.order };
                        let title = if p.shelf.is_some() { "Save the shelf" } else { "Name the shelf" };
                        Some(name_page(title, &name, purpose, Some(Page::Lens(p))))
                    }
                }
            }
            Page::Echoes(mut p) => match p.press(b) {
                ListOut::None | ListOut::Prefer(_) => Some(Page::Echoes(p)),
                ListOut::Back => None,
                ListOut::Play(i) => {
                    self.curator_play(p.echoes[i].game);
                    None
                }
                ListOut::Details(i) => {
                    self.curator_card(p.echoes[i].game);
                    None
                }
            },
            Page::Versions(mut p) => match p.press(b) {
                ListOut::None | ListOut::Details(_) => Some(Page::Versions(p)),
                ListOut::Back => None,
                ListOut::Play(i) => {
                    self.curator_play(p.rows[i].game);
                    None
                }
                ListOut::Prefer(i) => {
                    self.curator_prefer(p.rows[i].game);
                    p.prefer(i);
                    Some(Page::Versions(p))
                }
            },
            Page::Stickers { mut sheet, path, ids, mut case, mut year } => match sheet.press(b) {
                SheetOut::None => Some(Page::Stickers { sheet, path, ids, case, year }),
                SheetOut::Back => {
                    self.curator_card_refresh();
                    // In the game box, with the sheet gone, what was put on lands on the case and what was taken off lifts
                    // away (`sticker_press`).
                    self.start_sticker_press(&path, self.cabinet.stickers_opened, case);
                    None
                }
                // A case sticker: on or off at once, the case on the shelf follows (`case_stickers`).
                SheetOut::Pick(i) if i < CaseKind::ALL.len() => {
                    let k = CaseKind::ALL[i];
                    case.set(k, !case.has(k), year);
                    let msg = if case.has(k) { format!("Sticker on: {}", case.name(k)) } else { format!("Sticker off: {}", case.name(k)) };
                    let saved = self.save_case_stickers(&path, case);
                    if saved.is_err() {
                        case = self.library.case(&path);
                    }
                    sheet.rows[i].1 = Some(case.has(k));
                    self.curator_saved(saved, &msg);
                    Some(Page::Stickers { sheet, path, ids, case, year })
                }
                // Left/Right on Game of the year: another year (kept at once when the sticker is on).
                SheetOut::Adjust(i, d) => {
                    year = (i32::from(year) + d).clamp(i32::from(case_stickers::YEAR_FIRST), i32::from(case_stickers::YEAR_LAST)) as u16;
                    if case.goty.is_some() {
                        case.goty = Some(year);
                        let saved = self.save_case_stickers(&path, case);
                        if let Err(e) = saved {
                            case = self.library.case(&path);
                            year = case.goty.unwrap_or(year);
                            self.curator_saved::<()>(Err(e), "");
                        }
                    }
                    sheet.rows[i].0 = format!("Game of the year {year}");
                    Some(Page::Stickers { sheet, path, ids, case, year })
                }
                SheetOut::Pick(i) if i - CaseKind::ALL.len() < ids.len() => {
                    let at = i - CaseKind::ALL.len();
                    let saved = self.library.toggle_sticker(&path, ids[at]);
                    if let Ok(on) = saved {
                        sheet.rows[i].1 = Some(on);
                    }
                    self.curator_saved(saved.map(|_| ()), &format!("Label: {}", sheet.rows[i].0));
                    self.curator.touch();
                    Some(Page::Stickers { sheet, path, ids, case, year })
                }
                SheetOut::Pick(_) => {
                    let back = Page::Stickers { sheet, path: path.clone(), ids, case, year };
                    let name = self.suggest_sticker_name(&path);
                    Some(name_page("New label", &name, Purpose::NewSticker(path), Some(back)))
                }
            },
            Page::Pick { sheet, step } => self.pick_sheet_press(sheet, step, b),
            Page::Options { mut sheet, item, acts } => match sheet.press(b) {
                SheetOut::None | SheetOut::Adjust(..) => Some(Page::Options { sheet, item, acts }),
                SheetOut::Back => None,
                SheetOut::Pick(i) => self.curator_option(item, acts[i]),
            },
            Page::Order { mut sheet, back, shelf } => match sheet.press(b) {
                SheetOut::None | SheetOut::Adjust(..) => Some(Page::Order { sheet, back, shelf }),
                SheetOut::Back => back.map(|b| *b),
                SheetOut::Pick(i) => {
                    let order = Order::ALL.get(i).copied().unwrap_or_default();
                    match (back.map(|b| *b), shelf) {
                        // Over the Lens: START shows the games in it, X saves it with the shelf.
                        (Some(Page::Lens(mut l)), _) => {
                            l.order = order;
                            Some(Page::Lens(l))
                        }
                        (_, Some(i)) => {
                            let change = |p: &mut Prefs| {
                                if let Some(s) = p.shelves.get_mut(i) {
                                    s.order = order;
                                }
                            };
                            self.edit_shelves(change, &format!("Order: {}", order.label()));
                            None
                        }
                        (other, None) => other,
                    }
                }
            },
            Page::History(p) => self.history_input(p, b),
            Page::Review(p) => self.review_input(p, b),
            Page::Name(mut n) => {
                let outcome = n.kb.press(b);
                let max = match n.purpose {
                    Purpose::SaveShelf { .. } | Purpose::RenameShelf(..) => curator::prefs::SHELF_NAME_MAX,
                    _ => pocket_ui::library_meta::STICKER_MAX,
                };
                if n.kb.text.chars().count() > max {
                    n.kb.text = n.kb.text.chars().take(max).collect();
                }
                match outcome {
                    Outcome::Editing => Some(Page::Name(n)),
                    Outcome::Cancelled => n.back.map(|b| *b),
                    Outcome::Done(text) => self.curator_named(*n, text.trim().to_string()),
                }
            }
        };
        // The orders or the keyboard came over the Lens, or it is back from them: a finger already down touched the other one.
        let lens_after = self.curator.page.as_mut().and_then(Page::lens_in_front);
        // Between the columns X changes from Save shelf to Exclude: a finger that went down on one never lets go on the other.
        let column_after = self.curator.page.as_mut().and_then(Page::lens_mut).map(|p| p.column());
        if lens_before.zip(lens_after).is_some_and(|(before, after)| before != after) || column_before.zip(column_after).is_some_and(|(before, after)| before != after) {
            self.end_lens_touch();
        }
    }

    /// A name was typed: save what it was for, and go back.
    fn curator_named(&mut self, n: NameEntry, name: String) -> Option<Page> {
        match n.purpose {
            Purpose::SaveShelf { lens, over, order } => {
                let name = if name.is_empty() { "Shelf".to_string() } else { name };
                if over.as_ref().is_some_and(|(i, was)| !self.shelf_still_at(*i, was)) {
                    self.warn(SHELF_CHANGED);
                    return n.back.map(|b| *b);
                }
                let over = over.map(|(i, _)| i);
                // Every shelf's name is its own (a browser names a shelf by its place and name).
                let shown = self.curator.prefs.unique_shelf_name(&name, over);
                let on_lens = self.screen == Screen::Home && self.items.get(self.sel) == Some(&Item::Lens);
                let msg = format!("Saved “{shown}”. It is on Home");
                let change = |p: &mut Prefs| {
                    let i = match over {
                        Some(i) => {
                            p.shelves[i].lens = lens;
                            p.shelves[i].name = shown;
                            i
                        }
                        None => p.add_shelf(&shown, lens),
                    };
                    p.shelves[i].order = order;
                    i
                };
                // Refused: no such shelf, and the Lens keeps what was picked, to be saved again.
                let Some(i) = self.edit_shelves(change, &msg) else { return n.back.map(|b| *b) };
                // The first smart shelf puts the Curator row in the place of the Lens: B from the Lens lands there.
                if on_lens {
                    self.sel = find_picked(&Picked::Other(Item::Lens), &self.items, &self.systems).unwrap_or(0);
                    self.prev_sel = self.sel;
                }
                n.back.map(|b| *b).map(|p| match p {
                    // The Lens goes on as that shelf's.
                    Page::Lens(mut l) => {
                        l.shelf = Some(i);
                        Page::Lens(l)
                    }
                    other => other,
                })
            }
            Purpose::NewSticker(path) => {
                let mut added = self.library.add_sticker(&name);
                let mut back = n.back.map(|b| *b);
                if let Ok(id) = added {
                    let mut on = self.library.get(&path).stickers.contains(&id);
                    if !on {
                        match self.library.toggle_sticker(&path, id) {
                            Ok(now) => on = now,
                            Err(e) => added = Err(e),
                        }
                    }
                    // The sheet shows the new sticker, ticked, above "New sticker…".
                    if let Some(Page::Stickers { sheet, ids, .. }) = back.as_mut() {
                        if !ids.contains(&id) {
                            let at = CaseKind::ALL.len() + ids.len();
                            ids.push(id);
                            let label = self.library.stickers().iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
                            sheet.rows.insert(at, (label, Some(on)));
                            sheet.sel = at;
                        }
                    }
                }
                self.curator_saved(added, "Label made");
                self.curator.touch();
                back
            }
            Purpose::RenameShelf(i, was) => {
                if !self.shelf_still_at(i, &was) {
                    self.warn(SHELF_CHANGED);
                    return None;
                }
                let change = |p: &mut Prefs| {
                    if !name.is_empty() {
                        // Every shelf's name is its own (a browser names a shelf by its place and name).
                        p.shelves[i].name = p.unique_shelf_name(&name, Some(i));
                    }
                };
                self.edit_shelves(change, "Renamed");
                None
            }
            Purpose::RenameSticker(id) => {
                let saved = self.library.rename_sticker(id, &name);
                self.curator_saved(saved, "Renamed");
                self.curator.touch();
                self.rebuild();
                None
            }
        }
    }

    /// An entry of a shelf's or sticker's options.
    fn curator_option(&mut self, item: Item, act: Act) -> Option<Page> {
        match (item, act) {
            (Item::SmartShelf(i), Act::Edit) => {
                let shelf = self.curator.prefs.shelves.get(i)?;
                let mut page = LensPage::new(shelf.lens.clone(), Some(i));
                page.order = shelf.order;
                if let Some(ix) = self.curator.index.as_ref() {
                    page.clamp(ix);
                }
                Some(Page::Lens(page))
            }
            (Item::SmartShelf(i), Act::Order) => {
                let order = self.curator.prefs.shelves.get(i)?.order;
                let labels: Vec<&str> = Order::ALL.iter().map(|o| o.label()).collect();
                let at = Order::ALL.iter().position(|o| *o == order).unwrap_or(0);
                Some(Page::Order { sheet: Sheet::choice("Order", &labels, at), back: None, shelf: Some(i) })
            }
            (Item::SmartShelf(i), Act::Rename) => {
                let name = self.curator.prefs.shelves.get(i)?.name.clone();
                Some(name_page("Rename the shelf", &name, Purpose::RenameShelf(i, name.clone()), None))
            }
            (Item::Sticker(id), Act::Rename) => {
                let name = self.library.stickers().iter().find(|s| s.id == id)?.name.clone();
                Some(name_page("Rename the label", &name, Purpose::RenameSticker(id), None))
            }
            (_, Act::Pin) => {
                self.curator_y();
                None
            }
            (Item::SmartShelf(i), Act::Delete) => {
                let msg = format!("Deleted “{}”", self.curator.prefs.shelves.get(i)?.name);
                self.edit_shelves(|p| p.shelves.remove(i), &msg);
                None
            }
            (Item::Sticker(id), Act::Delete) => {
                let saved = self.curator_delete_sticker(id);
                self.curator_saved(saved, "Label deleted");
                None
            }
            _ => None,
        }
    }

    /// A for Play on an Echo or a version: the card and pages close, the game starts.
    fn curator_play(&mut self, game: usize) {
        let Some(Item::Game(s, g)) = self.curator_item(game) else { return };
        self.card = None;
        let (sys, game) = (&self.systems[s], &self.systems[s].games[g]);
        self.launch(sys.name.clone(), game.name.clone(), game.path.clone());
    }

    /// Whether Home offers "Just Play": with its own switch (Settings → Games → Curator, on unless the player had the Lens off
    /// before the switch existed, `Prefs::load`), once the shelf has a game, and never in Kids Mode (its own start) or on Easy
    /// (A already plays there).
    pub(crate) fn just_play_on(&self) -> bool {
        self.curator.prefs.just_play && !self.kids_live() && !self.big_on() && self.systems.iter().any(|s| !s.games.is_empty())
    }

    /// The game Just Play picks (A starts it, X shows its card first): `Index::just_play`, without the games in `skip`.
    /// Hidden games and hidden systems are not offered; a game whose file is gone or empty is passed over (a few tries,
    /// never a loop). None, with the notice or toast already said, when there is nothing to start.
    fn just_play_pick(&mut self, skip: &[usize]) -> Option<usize> {
        let Some(ix) = self.curator.index.clone() else {
            self.toast = Some(("Getting ready…".into(), Instant::now()));
            return None;
        };
        let mut rng = self.curator.rng.take().unwrap_or_else(|| Rng::new(clock_seed()));
        let at = |g: usize| ix.catalog.games.get(g).and_then(|f| Some((f, self.curator_item(g)?)));
        let allowed = |g: usize| at(g).is_some_and(|(f, _)| !self.library.is_hidden(&f.path) && pocket_ui::shelf::recent_shown(&f.system, &self.hidden));
        let heavy = |g: usize| ix.catalog.games.get(g).is_some_and(|f| pocket_ui::system_notes::note(&f.system).is_some());
        // The file, and the route the start would take (the player's own emulator choice is not changed): its emulator and
        // core must be on this device. A system with no emulator list has nothing to check.
        let host = std::path::Path::new(super::host_bin()).exists();
        let mut startable = |g: usize| {
            at(g).is_some_and(|(f, _)| {
                let file_ok = pocket_ui::library_cache::missing_game(&f.name, &f.path).is_none() && pocket_ui::library_cache::empty_game(&f.name, &f.path).is_none();
                file_ok
                    && self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &f.system)).is_some_and(|sys| {
                        if sys.emulators.is_empty() {
                            return true;
                        }
                        let (emulator, core) = self.route(sys, Some(&f.path), host);
                        pocket_ui::emu_choice::installed(&pocket_ui::emu_choice::Runner::new(&emulator, &core), &f.system, |p| p.exists())
                    })
            })
        };
        let offer = curator::justplay::Offer { allowed: &allowed, heavy: &heavy };
        let picked = ix.just_play(&mut rng, &offer, skip, &mut startable);
        self.curator.rng = Some(rng);
        match picked {
            Ok((game, why)) => {
                println!("curator: just play {game}: {why:?}");
                Some(game)
            }
            Err(curator::justplay::Miss::NoGames | curator::justplay::Miss::NoUnplayed) => {
                self.warn("No games here yet. Add a game first");
                None
            }
            Err(curator::justplay::Miss::NothingStarts) => {
                println!("curator: just play found no game that starts");
                self.notice = Some(super::Notice::new("None of the games tried would start. Their files may be gone from the card."));
                None
            }
        }
    }

    /// "Just Play" (A on its row of Home): the pick starts through the one launch path, nothing in between. A start that
    /// then fails ends as any start does (`game_exited`: a notice, Home as before).
    pub(crate) fn curator_just_play(&mut self) {
        if self.kids_live() {
            return;
        }
        let Some(game) = self.just_play_pick(&[]) else { return };
        let Some(Item::Game(s, g)) = self.curator_item(game) else { return };
        let (system, name, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
        // The title for a moment, without holding the start back (it is only painted when the shelf is).
        self.toast = Some((format!("Starting {name}"), Instant::now()));
        self.launch(system, name, path);
    }

    /// "Just Play", X on its row and Right on the card it opened: the game it would start, on its card with the reason, so
    /// the player sees it before it starts. Right brings another, none shown since X was pressed on the row.
    pub(crate) fn curator_just_play_card(&mut self, first: bool) {
        if self.kids_live() {
            return;
        }
        if first {
            self.curator.surprise_seen.clear();
        }
        let seen = self.curator.surprise_seen.clone();
        let Some(game) = self.just_play_pick(&seen) else { return };
        let Some(item @ Item::Game(s, g)) = self.curator_item(game) else { return };
        let Some(ix) = self.curator.index.clone() else { return };
        self.curator.surprise_seen.push(game);
        let reason = ix.surprise_reason(game);
        let (system, name, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
        self.show_card(item, system, name, path);
        if let Some(open) = self.card.as_mut() {
            open.card.data.surprise = Some(reason);
        }
    }

    /// X on an Echo: that game's card in place of the one open.
    fn curator_card(&mut self, game: usize) {
        let Some(item @ Item::Game(s, g)) = self.curator_item(game) else { return };
        let (system, name, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
        self.show_card(item, system, name, path);
    }

    /// Y on the Versions page.
    fn curator_prefer(&mut self, game: usize) {
        let Some(ix) = self.curator.index.clone() else { return };
        let f = ix.game(game);
        let Some(work) = f.work.clone() else { return };
        let saved = self.library.set_preferred(&work, &f.path);
        self.curator_saved(saved, &format!("Preferred: {}", system_short(&self.systems, &f.system)));
        self.curator.touch();
    }

    /// The card's rows again (after stickers changed, or a new index after a rating). All of them (`card_rows`): the
    /// Curator rows alone took Screenshots and the delete row off the card.
    pub(crate) fn curator_card_refresh(&mut self) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else { return };
        let rows = self.card_rows(&system, &path);
        let artwork = self.card_cover_rows(&system, &path);
        if let Some(open) = self.card.as_mut() {
            if open.card.focus.is_some_and(|f| f >= rows.len()) {
                open.card.focus = None;
            }
            open.card.data.rows = rows;
            open.card.data.artwork = artwork;
            open.card.refresh_sheet();
        }
    }

    /// A sticker name to start from: the ones a player would make first, the first not taken yet.
    fn suggest_sticker_name(&self, _path: &Path) -> String {
        let taken: HashSet<String> = self.library.stickers().iter().map(|s| s.name.to_lowercase()).collect();
        ["Couch co-op", "Before bed", "On the train", "Play next", "With the kids"]
            .into_iter()
            .find(|n| !taken.contains(&n.to_lowercase()))
            .unwrap_or("Label")
            .to_string()
    }

    // ---- the game card ----------------------------------------------------------------------------------------

    /// The card's Curator rows for a game: Echoes (switched on, and something to show), Versions (two or more owned),
    /// Stickers (switched on).
    pub(crate) fn curator_card_rows(&self, path: &Path) -> Vec<CuratorRow> {
        let mut rows = Vec::new();
        let p = &self.curator.prefs;
        let ix = self.curator.index.as_ref();
        let game = ix.and_then(|ix| ix.find(path));
        if p.echoes {
            match (ix, game) {
                // Before the index there is nothing to say: the row appears with its data, no placeholder words.
                (None, _) => {}
                (Some(ix), Some(g)) => {
                    let e = ix.echoes(g, INLINE);
                    if !e.is_empty() {
                        let names: Vec<String> = e.iter().map(|x| ix.game(x.game).name.clone()).collect();
                        rows.push(CuratorRow { kind: RowKind::Echoes, title: "Similar games".into(), line: names.join(" · ") });
                    }
                }
                _ => {}
            }
        }
        if let (Some(ix), Some(g)) = (ix, game) {
            let remakes = ix.remakes(g);
            let related = |r: &[usize]| r.iter().map(|&x| format!("{} on {}", ix.game(x).name, system_short(&self.systems, &ix.game(x).system))).collect::<Vec<_>>().join(", ");
            if ix.has_versions(g) {
                let v = ix.versions(g);
                let pref = ix.preferred(g);
                let systems: Vec<String> = v.iter().map(|&x| system_short(&self.systems, &ix.game(x as usize).system)).collect();
                let mut line = format!("{} on this Pocket: {}. Plays {}", v.len(), systems.join(", "), system_short(&self.systems, &ix.game(pref).system));
                if !remakes.is_empty() {
                    line.push_str(&format!(". Related: {}", related(&remakes)));
                }
                rows.push(CuratorRow { kind: RowKind::Versions, title: "Versions".into(), line });
            } else if !remakes.is_empty() {
                // One version, but a remake (or the original of this remake) is on the Pocket too.
                rows.push(CuratorRow { kind: RowKind::Versions, title: "Versions".into(), line: format!("Related: remake, {}", related(&remakes)) });
            }
        }
        // Always there: the case stickers (Completed, 100 %, …) are on this row too, Curator's own ones with them.
        let meta = self.library.get(path);
        let on = meta.case.names();
        // A line of parts, so each sticker's name is translated on its own.
        let line = if on.is_empty() { "None yet. Press A to add one".to_string() } else { on.join(" · ") };
        rows.push(CuratorRow { kind: RowKind::Stickers, title: "Stickers".into(), line });
        rows
    }

    /// A on one of the card's Curator rows.
    pub(crate) fn curator_card_row(&mut self, kind: RowKind) {
        let Some(path) = self.card.as_ref().map(|o| o.path.clone()) else { return };
        match kind {
            RowKind::Echoes => self.open_echoes(&path),
            RowKind::Versions => self.open_versions(&path),
            RowKind::Stickers => self.open_sticker_sheet(&path),
            // The save's versions (`app_sync_conflicts`).
            RowKind::SaveVersions => self.open_conflicts_for_card(),
            RowKind::GameOptions | RowKind::Artwork | RowKind::MatchGame => unreachable!("handled on the card"),
            // Browsable RetroAchievements list (`trophy_browser`, `app_achievements`).
            RowKind::Achievements => self.open_trophies_for_card(),
            // Download a RomM game without starting it (`app_romm`).
            RowKind::RommDownload => self.romm_card_download(),
            // Sync a single RomM game's saves and Continue state (`app_romm`).
            RowKind::RommSyncSaves => self.romm_card_sync_saves(),
            // Automatic older in-game battery saves (`app_save_history`).
            RowKind::OlderSaves => self.open_save_history_for_card(),
            // Not Curator's: the card answers these itself (Out::PlanDelete, Out::Hide, `app_storage`).
            RowKind::Delete | RowKind::Hide => {}
            // Shelf space: off the shelf into the crate (`app_crate`).
            RowKind::Crate => self.card_into_crate(),
            // How to set up the Dolphin app (`app_runs_on_android`).
            RowKind::AppSetup(key) => {
                if let Some(app) = pocket_ui::rescue::SetupApp::from_key(key) {
                    self.open_setup_card(app, None);
                }
            }
            RowKind::RefreshArtwork => self.card_look_up_again(),
            // The game's own cover, Android's handheld view (`app_cover_pick`).
            RowKind::ChooseCover => self.card_choose_cover(),
            RowKind::ResetCover => self.card_reset_cover(),
            // The game's screenshots (`app_gallery`).
            RowKind::Screenshots => self.open_gallery_for_card(),
            // The game's real manual (`app_manual`).
            RowKind::Manual => self.game_open_manual_for_card(),
        }
    }

    /// After the card is painted: its Curator rows are what touch can reach on it. Only while the card is shown as itself:
    /// under its sheets (status, note, chooser, Delete, More) the rows are covered, a tap there is the sheet's
    /// (`curator_card_tap` asks the same), and the navigation explorer read them as rows of the sheet (05.12.2026).
    pub(crate) fn curator_card_hits(&mut self, screen_w: i32) {
        let Some(open) = self.card.as_ref().filter(|o| matches!(o.card.mode, game_card::Mode::View)) else { return };
        for (i, area) in open.card.row_areas().into_iter().enumerate() {
            if let Some((y, h)) = area {
                let x = if open.card.data.rows[i].kind.in_column() { game_card::column_x(screen_w) } else { MARGIN };
                self.hits.row(Area::new(x, y, screen_w - MARGIN - x, h), i);
            }
        }
    }

    /// A tap on a visible card row, Some(true) when it was the
    /// selected one (open it, as A does), Some(false) when the selection is on it now; None elsewhere.
    pub(crate) fn curator_card_tap(&mut self, x: f32, y: f32, w: i32) -> Option<bool> {
        let open = self.card.as_mut().filter(|o| matches!(o.card.mode, game_card::Mode::View))?;
        if open.card.on_grid() { return open.card.tap_section(x, y); }
        if open.card.info.is_some() { return None; }
        let i = open.card.row_areas().into_iter().position(|a| a.is_some_and(|(top, h)| y >= top as f32 && y < (top + h) as f32))?;
        if open.card.data.rows.get(i)?.kind.in_column() && x < game_card::column_x(w) as f32 {
            return None;
        }
        if open.card.focus == Some(i) {
            return Some(true);
        }
        open.card.focus_row(i);
        Some(false)
    }

    fn open_echoes(&mut self, path: &Path) {
        let Some(ix) = self.curator.index.clone() else { return };
        let Some(seed) = ix.find(path) else { return };
        let t = Instant::now();
        let echoes = ix.echoes(seed, echoes::FULL_LIST);
        println!("curator: Echoes of {} in {:?}", path.display(), t.elapsed());
        // "Why these?": only when taste changed this list's order, naming the games behind it (12 games, microseconds).
        let why = ix.why(seed, &echoes);
        self.curator.page = Some(Page::Echoes(EchoesPage { seed, seed_name: ix.game(seed).name.clone(), echoes, sel: 0, elsewhere: Vec::new(), why }));
        if self.curator.prefs.not_on_device {
            self.find_elsewhere(&ix, seed);
        }
    }

    /// "Not on this device": games in gamedb on the library's systems, by the seed's series or developer, that the
    /// library doesn't have; names only, on a thread (a system's list has to be unpacked).
    fn find_elsewhere(&self, ix: &Arc<Index>, seed: usize) {
        let f = ix.game(seed).clone();
        let owned: HashSet<String> = ix.catalog.games.iter().filter_map(|g| g.qid.clone()).collect();
        let systems: Vec<String> = self.systems.iter().map(|s| s.name.clone()).collect();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let mut db = pocket_ui::gamedb::GameDb::embedded();
            let mut found: Vec<(u8, u32, String)> = Vec::new();
            let mut seen = HashSet::new();
            for sys in std::iter::once(f.system.clone()).chain(systems) {
                let Some(list) = db.system(&sys) else { continue };
                for g in &list.games {
                    if owned.contains(&g.qid) || !seen.insert(g.qid.clone()) {
                        continue;
                    }
                    let series = f.series.iter().any(|s| g.series.contains(s));
                    let dev = f.developers.iter().any(|d| g.developers.contains(d));
                    if series || dev {
                        found.push((series as u8 + dev as u8, g.sitelinks, g.label.clone()));
                    }
                }
            }
            found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
            let names = found.into_iter().take(ELSEWHERE).map(|x| x.2).collect();
            let _ = proxy.send_event(UserEvent::Curator(Event::Elsewhere { seed, names }));
        });
    }

    fn open_versions(&mut self, path: &Path) {
        let Some(ix) = self.curator.index.clone() else { return };
        let Some(game) = ix.find(path) else { return };
        let pref = ix.preferred(game);
        // The versions, then games that are a remake of it (or that it remakes): "Related: remake".
        let related = ix.remakes(game);
        let members: Vec<(usize, bool)> = ix.versions(game).iter().map(|&v| (v as usize, false)).chain(related.iter().map(|&r| (r, true))).collect();
        let rows = members
            .into_iter()
            .map(|(v, related)| {
                let f = ix.game(v);
                let mut release = f.rom.describe();
                if let Some(rev) = &f.rom.revision {
                    release = if release.is_empty() { rev.clone() } else { format!("{release} · {rev}") };
                }
                let u = &ix.user.games[v];
                let mut saves = Vec::new();
                let n = save_states(&f.system, &f.path);
                saves.push(match n {
                    0 => "No save states".to_string(),
                    1 => "1 save state".to_string(),
                    n => format!("{n} save states"),
                });
                match u.last_played {
                    Some(t) => saves.push(format!("last played {}", pocket_ui::recents::ago(t))),
                    None if !u.ever_played() => saves.push("not played yet".into()),
                    None => {}
                }
                if u.secs > 0 {
                    saves.push(format!("{} played", pocket_ui::recents::duration(u.secs)));
                }
                VersionRow {
                    game: v,
                    system: f.system.clone(),
                    system_name: system_label(&self.systems, &f.system),
                    title: f.name.clone(),
                    release: if release.is_empty() { "Release not named in the file".into() } else { release },
                    runs: self.runs_on(&f.system, &f.path),
                    saves: saves.join(" · "),
                    preferred: v == pref && !related,
                    related,
                }
            })
            .collect();
        let rows: Vec<VersionRow> = rows;
        let sel = rows.iter().position(|r| r.game == game).unwrap_or(0);
        self.curator.page = Some(Page::Versions(VersionsPage { title: ix.game(game).name.clone(), rows, sel }));
    }

    /// "Snes9x on pocket-core · performance Auto": how a file starts, as `launch` would start it.
    fn runs_on(&self, system: &str, path: &Path) -> String {
        let Some(sys) = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system)) else { return String::new() };
        let host = Path::new(super::host_bin()).exists() || std::env::var_os("POCKETUI_SNAPSHOT_POCKET_CORE").is_some();
        let (emulator, core) = self.route(sys, Some(path), host);
        let mut runs = pocket_ui::consoles::runner_text(&emulator, &core).unwrap_or_default();
        if emulator == "pocket-core" {
            if let Some(setting) = pocket_ui::options::setting("performance") {
                let s = pocket_ui::options::GameSettings::load(&self.data_dir, system, path);
                let label = setting.choices[s.index(setting)].label;
                runs.push_str(&format!(" · performance {}", label.to_lowercase()));
            }
        }
        runs
    }

    /// The card's Stickers sheet: the five case stickers, then (with Curator's stickers on) the player's own and
    /// "New sticker…".
    fn open_sticker_sheet(&mut self, path: &Path) {
        let meta = self.library.get(path);
        let case = meta.case;
        let now = pocket_ui::recents::now_secs() as i64;
        let this_year = pocket_ui::play_history::civil(now / 86_400).0.clamp(0, i32::from(u16::MAX)) as u16;
        let release = self.card.as_ref().and_then(|o| o.card.data.year);
        let year = case.goty.unwrap_or_else(|| case_stickers::default_year(release, this_year));
        let shown = CaseStickers { goty: Some(year), ..case };
        let rows: Vec<(String, Option<bool>)> = CaseKind::ALL.iter().map(|k| (shown.name(*k), Some(case.has(*k)))).collect();
        let ids = Vec::new();
        let goty = CaseKind::ALL.iter().position(|k| *k == CaseKind::Goty);
        let sheet = Sheet { title: "Stickers".into(), rows, sel: 0, single: false, adjust: goty };
        self.cabinet.stickers_opened = case;
        self.curator.page = Some(Page::Stickers { sheet, path: path.to_path_buf(), ids, case, year });
    }

    // ---- painting -----------------------------------------------------------------------------------------------

    /// The keyboard of the page that names a shelf or a sticker, while it is open.
    pub(crate) fn curator_keyboard(&mut self) -> Option<&mut Keyboard> {
        match self.curator.page.as_mut()? {
            Page::Name(n) => Some(&mut n.kb),
            _ => None,
        }
    }

    pub(crate) fn paint_curator(&mut self, c: &mut Canvas) {
        let Some(page) = self.curator.page.take() else { return };
        // The toast stands over the hint bar for its moment, as on Home: over the top line it covered the page's name and
        // the clock. The card under the sticker list has its own place for it.
        let toast = !matches!(page, Page::Stickers { .. }) && self.toast.as_ref().is_some_and(|(m, at)| super::toast_age(*at) < super::toast_len(m));
        self.toast_over_hints = toast;
        match &page {
            Page::Lens(p) => self.paint_lens(c, p, true),
            Page::Echoes(p) => self.paint_echoes(c, p),
            Page::Versions(p) => self.paint_versions(c, p),
            Page::History(p) => self.paint_history_page(c, p),
            Page::Review(p) => self.paint_review_page(c, p),
            Page::Stickers { sheet, .. } => {
                if self.card.is_some() {
                    self.paint_card(c);
                }
                self.hits.clear();
                self.paint_sheet(c, sheet);
            }
            Page::Options { sheet, .. } => {
                self.paint_home(c, false);
                self.hits.clear();
                self.paint_sheet(c, sheet);
            }
            Page::Pick { sheet, .. } => {
                self.paint_home(c, false);
                self.hits.clear();
                self.paint_sheet(c, sheet);
            }
            Page::Order { sheet, back, .. } => {
                match back.as_deref() {
                    // Without its hints: the sheet's are the ones on screen (two sets a frame would crossfade forever).
                    Some(Page::Lens(l)) => self.paint_lens(c, l, false),
                    _ => self.paint_home(c, false),
                }
                self.hits.clear();
                self.paint_sheet(c, sheet);
            }
            Page::Name(n) => {
                c.clear(pal().void);
                let title = self.text.fit(Face::Title, 50, &n.title, c.w - 2 * MARGIN);
                self.text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, &title);
                pocket_ui::setup::paint_keyboard_with(c, &mut self.text, &n.kb, "Save");
                pocket_ui::keyboard::register_touch(&mut self.hits, &n.kb, (c.w, c.h), false);
                self.paint_hint_row(c, &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Save")]);
            }
        }
        self.curator.page = Some(page);
        self.toast_over_hints = false;
        // A sheet's Home under it painted it already.
        if toast && !self.toast_painted {
            self.paint_status_toast(c, false);
        }
    }

    /// The top line of a Curator page: where it is, left; the status corner, right.
    fn page_top(&mut self, c: &mut Canvas, place: &str) {
        self.paint_top_line(c, Some(place), pal().dust);
    }

    /// A spine or, selected, the paper label: the row's background and stripe; returns (text, secondary) colours.
    fn row_back(&self, c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), stripe_colour: u32, selected: bool) -> (u32, u32) {
        pocket_ui::kit::shelf_row(c, x, y, w, h, selected);
        c.rect(x, y, STRIPE, h, if selected { stripe_colour } else { mix(stripe_colour, pal().spine, 150) });
        if selected {
            (pal().ink, pal().label_dust)
        } else {
            (pal().chalk, pal().dust)
        }
    }

    /// The Lens; `hints`: with its hint row (not under a sheet, which has its own).
    fn paint_lens(&mut self, c: &mut Canvas, p: &LensPage, hints: bool) {
        c.clear(pal().void);
        let place = match p.shelf.and_then(|i| self.curator.prefs.shelves.get(i)) {
            Some(s) => format!("Curator · {}", s.name),
            None => "Curator".to_string(),
        };
        self.page_top(c, &place);
        self.text.draw(c, Face::Title, 67, MARGIN, 160, pal().chalk, "Lens");
        let Some(ix) = self.curator.index.clone() else {
            self.text.draw(c, Face::Title, 50, MARGIN, 330, pal().dust, "Getting ready…");
            self.text.draw(c, Face::Body, 28, MARGIN, 380, pal().dust, "Curator is reading your library. This takes a moment once.");
            if hints {
                self.paint_hint_row(c, &[("B", "Back")]);
            }
            return;
        };
        let merge = self.curator.prefs.merge_versions;
        // The rows in the order the presses use; a finger's row is one of them.
        let view = p.view(&ix);
        let n = ix.count(&view.masks.games, merge);
        let count = if n == 1 { "1 game".to_string() } else { format!("{n} games") };
        self.text.draw_right(c, Face::Title, 50, c.w - MARGIN, 160, pal().chalk, &count);
        let sub = if p.lens.is_empty() { "Nothing picked yet: every game".to_string() } else { ix.suggest_name(&p.lens) };
        // Another order than by name is said after what is picked; SELECT changes it.
        let sub = match p.order.suffix() {
            Some(how) => format!("{sub} · {how}"),
            None => sub,
        };
        let sub = self.text.fit(Face::Body, 28, &sub, c.w - 2 * MARGIN);
        self.text.draw(c, Face::Body, 28, MARGIN, 208, pal().dust, &sub);

        let facets = &view.facets;
        let (top, bottom, row, gap) = (246, pocket_ui::kit::content_bottom(c.h), pocket_ui::type_scale::row(64, 37), 8);
        let pitch = row + gap;
        let visible = ((bottom - top) / pitch).max(1) as usize;
        let (lx, lw) = (MARGIN, pocket_ui::type_scale::wide(360, 37));
        let rx = lx + lw + 28;
        let rw = c.w - MARGIN - rx;
        let col = p.column();
        // The facets.
        let first = super::window_start(view.facet, visible, facets.len());
        // Both columns scroll smoothly under their edges (`app_motion`); a selection changes at once.
        let band_end = top + visible as i32 * pitch - gap;
        let first_f = self.motion.scroll_at(1, 0, first, Instant::now());
        let mut band = c.rows(top, band_end);
        for (k, off) in super::app_motion::rows_in_view(first_f, visible, facets.len()) {
            let ((f, live), c) = (&facets[k], &mut band);
            let y = (off * pitch as f32).round() as i32;
            let selected = k == view.facet;
            let (picks, excluded) = view.marks.count(*f);
            let paper = selected && col == Col::Facets;
            let stripe_colour = if picks + excluded > 0 { pal().chalk } else { pal().dust };
            let (fg, dim) = self.row_back(c, (lx, y, lw, row), stripe_colour, paper);
            if selected && !paper {
                // The facet whose values are open: a brighter spine.
                c.rect(lx + STRIPE, y, lw - STRIPE, row, mix(pal().spine, pal().label, 40));
                c.rect(lx, y, STRIPE, row, pal().chalk);
            }
            // How many are picked, then the mark with how many are excluded; a long filter name gives way to them.
            let mut right = lx + lw - 24;
            let number = y + row / 2 + pocket_ui::type_scale::base(10, 28);
            if excluded > 0 {
                let said = excluded.to_string();
                self.text.draw_right(c, Face::Body, 28, right, number, dim, &said);
                right -= self.text.width(Face::Body, 28, &said) + 8 + EXCLUDE_R;
                paint_exclude_mark(c, right, y + row / 2, dim);
                right -= EXCLUDE_R + 16;
            }
            if picks > 0 {
                let said = picks.to_string();
                self.text.draw_right(c, Face::Body, 28, right, number, dim, &said);
                right -= self.text.width(Face::Body, 28, &said) + 16;
            }
            let label = self.text.fit(Face::Title, 37, f.label(), right - (lx + STRIPE + 24));
            self.text.draw(c, Face::Title, 37, lx + STRIPE + 24, y + row / 2 + pocket_ui::type_scale::base(13, 37), if *live { fg } else { dim }, &label);
            if col == Col::Facets {
                self.hits.row(Area::new(lx, top + y, lw, row), k);
            } else {
                self.hits.button(Area::new(lx, top + y, lw, row), Button::Left);
            }
        }
        scroll_bar(c, lx - 20, top, visible as i32 * pitch - gap, first, visible, facets.len());
        // The values of the selected facet, with what each would leave.
        if let Some(f) = view.selected_facet() {
            let fv = ix.facet(f);
            let counts = ix.counts_among(f, &view.others, merge);
            let first = super::window_start(view.value, visible, view.values.len());
            let first_f = self.motion.scroll_at(2, f.index() as u64, first, Instant::now());
            let mut band = c.rows(top, band_end);
            for (k, off) in super::app_motion::rows_in_view(first_f, visible, view.values.len()) {
                let at = view.values[k];
                let (v, c) = (&fv.values[at], &mut band);
                let y = (off * pitch as f32).round() as i32;
                let paper = k == view.value && col == Col::Values;
                let stripe_colour = if f == Facet::System { stripe(&v.key) } else { pal().dust };
                let (fg, dim) = self.row_back(c, (rx, y, rw, row), stripe_colour, paper);
                let set = view.marks.mark(f, at);
                // An excluded value says how many games come back without the exclusion.
                let n = match set {
                    Mark::Excluded => ix.comes_back(&view.masks, f, at, merge),
                    _ => counts.get(at).copied().unwrap_or(0),
                };
                let mark_at = (rx + STRIPE + 30, y + row / 2);
                match set {
                    Mark::Excluded => paint_exclude_mark(c, mark_at.0, mark_at.1, fg),
                    Mark::Included => game_card::paint_mark(c, mark_at.0, mark_at.1, Status::Completed, fg),
                    Mark::Off => game_card::paint_mark(c, mark_at.0, mark_at.1, Status::NotStarted, dim),
                }
                let count = if set == Mark::Excluded && n > 0 { format!("\u{2212}{n}") } else { n.to_string() };
                let cw = self.text.width(Face::Body, 28, &count);
                let label = self.text.fit(Face::Title, 37, &v.label, rw - STRIPE - 64 - cw - 48);
                let colour = if n == 0 && set == Mark::Off { dim } else { fg };
                self.text.draw(c, Face::Title, 37, rx + STRIPE + 60, y + row / 2 + pocket_ui::type_scale::base(13, 37), colour, &label);
                self.text.draw_right(c, Face::Body, 28, rx + rw - 24, y + row / 2 + pocket_ui::type_scale::base(10, 28), dim, &count);
                if col == Col::Values {
                    self.hits.row(Area::new(rx, top + y, rw, row), k);
                } else {
                    self.hits.button(Area::new(rx, top + y, rw, row), Button::Right);
                }
            }
            scroll_bar(c, c.w - MARGIN + 16, top, visible as i32 * pitch - gap, first, visible, view.values.len());
            // What the values mean, where that needs saying (Length is a rough guide …), under them when there's room.
            if let Some(note) = f.note().filter(|_| fv.values.len() < visible) {
                let mut ny = top + fv.values.len() as i32 * pitch + 32;
                // As many of its three lines as stand over the hints, the last one shown ending with "…" (with the flat
                // hint bar the list has room for the note more often, and its third line ran into the bar, 18.11.2026).
                let step = pocket_ui::type_scale::line(28, 12);
                let room = ((bottom - ny) / step + 1).clamp(0, 3) as usize;
                for line in self.text.wrap_prose_at_most(Face::Body, 28, note, rw - 24, room.max(1)).iter().take(room) {
                    self.text.draw(c, Face::Body, 28, rx + 12, ny, pal().dust, line);
                    ny += step;
                }
            }
            match col {
                Col::Facets => self.hits.list(view.facet, facets.len(), 0.0, pitch as f32),
                Col::Values => self.hits.list(view.value, view.values.len(), 0.0, pitch as f32),
            }
        }
        if hints {
            // Save shelf and Clear are the page's own keys: beside A, B and START they stay on the bar of a small panel in
            // Large text too, on smaller letters if they must.
            let _room = pocket_ui::kit::room_for(pocket_ui::curator_page::BAR);
            let _lead = (col == Col::Values).then(|| pocket_ui::kit::lead_ranks(pocket_ui::curator_page::VALUES_LEAD));
            self.paint_hint_row(c, &p.hints_at(view.selected_facet()));
        }
    }

    fn paint_echoes(&mut self, c: &mut Canvas, p: &EchoesPage) {
        c.clear(pal().void);
        self.page_top(c, "Similar games");
        let title = self.text.fit(Face::Title, 67, &format!("More like {}", p.seed_name), c.w - 2 * MARGIN);
        let sub = match (p.echoes.len(), &p.why) {
            (0, _) => "Nothing in your library is alike enough yet.".to_string(),
            (_, Some(why)) => format!("Why these? {why}"),
            (1, None) => "1 game you own".into(),
            (n, None) => format!("{n} games you own, the closest first"),
        };
        let sub = self.text.fit(Face::Body, 28, &sub, c.w - 2 * MARGIN);
        // The title stands higher by as much as its letters would meet the line's (Large on the 720x720 square, hanzi and
        // kana); the list under them keeps its place.
        let lift = self.text.lower_under((Face::Title, 67, &title), (Face::Body, 28, &sub), 48);
        self.text.draw(c, Face::Title, 67, MARGIN, 160 - lift, pal().chalk, &title);
        self.text.draw(c, Face::Body, 28, MARGIN, 208, pal().dust, &sub);
        // A name and a line under it: taller by both lines' growth with Settings → Text size.
        let (g1, g2) = (pocket_ui::type_scale::grow(37), pocket_ui::type_scale::grow(28));
        let (top, row, gap) = (246, 124 + (g1 + g2) * 6 / 5, 10);
        let pitch = row + gap;
        let bottom = pocket_ui::kit::content_bottom(c.h);
        let elsewhere_h = if p.elsewhere.is_empty() { 0 } else { 120 };
        let visible = (((bottom - top) / pitch) as usize).max(1);
        let first = super::window_start(p.sel, visible, p.echoes.len());
        let w = c.w - 2 * MARGIN;
        let Some(ix) = self.curator.index.clone() else { return };
        let mut y = top;
        // The list scrolls smoothly under its edges (`app_motion`).
        let first_f = self.motion.scroll_at(3, p.seed as u64, first, Instant::now());
        let mut band = c.rows(top, top + visible as i32 * pitch - gap);
        for (k, off) in super::app_motion::rows_in_view(first_f, visible, p.echoes.len()) {
            let (e, c) = (&p.echoes[k], &mut band);
            y = top + (off * pitch as f32).round() as i32;
            let y = y - top;
            let f = ix.game(e.game);
            let selected = k == p.sel;
            let (fg, dim) = self.row_back(c, (MARGIN, y, w, row), stripe(&f.system), selected);
            let mut tx = MARGIN + STRIPE + 24;
            let cover = self.curator_item(e.game).and_then(|item| self.cover(item, 104, row - 16));
            match cover {
                Some(cover) => {
                    let (cw, ch) = (cover.w as i32, cover.h as i32);
                    c.blit_scaled(&cover, tx + (104 - cw) / 2, y + (row - ch) / 2, cw, ch);
                }
                // No box art: a quiet box in the system's colour keeps the titles in line.
                None => {
                    let bg = if selected { pal().label } else { pal().spine };
                    pocket_ui::retro::pill(c, tx + 12, y + 14, 80, row - 28, 6, mix(stripe(&f.system), bg, 170));
                }
            }
            tx += 104 + 24;
            let tw = MARGIN + w - 24 - tx;
            let name = self.text.fit(Face::Title, 37, &f.name, tw);
            self.text.draw(c, Face::Title, 37, tx, y + 54 + g1, fg, &name);
            let meta = self.text.fit(Face::Body, 28, &format!("{} · {}", system_short(&self.systems, &f.system), e.reason), tw);
            self.text.draw(c, Face::Body, 28, tx, y + 98 + g1 + g2, dim, &meta);
            self.hits.row(Area::new(MARGIN, top + y, w, row), k);
            self.motion.row(MARGIN, top + y, w, row + gap);
        }
        scroll_bar(c, c.w - MARGIN + 16, top, visible as i32 * pitch - gap, first, visible, p.echoes.len());
        self.hits.list(p.sel, p.echoes.len(), 0.0, pitch as f32);
        // "Not on this device": names only, under the list once its end is in view.
        let end_shown = first + visible >= p.echoes.len();
        if !p.elsewhere.is_empty() && end_shown {
            let y0 = if p.echoes.is_empty() { top } else { y + pitch + 20 };
            if y0 + elsewhere_h <= bottom + 20 {
                self.text.draw(c, Face::Body, 21, MARGIN, y0 + 10, pal().dust, "Not on this device");
                let names = p.elsewhere.join(" · ");
                for (i, line) in self.text.wrap_prose(Face::Body, 28, &names, w).iter().take(2).enumerate() {
                    self.text.draw(c, Face::Body, 28, MARGIN, y0 + 50 + i as i32 * 38, pal().dust, line);
                }
            }
        }
        self.paint_hint_row(c, &p.hints());
    }

    fn paint_versions(&mut self, c: &mut Canvas, p: &VersionsPage) {
        c.clear(pal().void);
        self.page_top(c, "Versions");
        let title = self.text.fit(Face::Title, 67, &p.title, c.w - 2 * MARGIN);
        let versions = p.rows.iter().filter(|r| !r.related).count();
        let sub = match versions {
            1 => "One version on this Pocket, and a remake.".to_string(),
            n => format!("{n} versions on this Pocket. The preferred one starts from mixed lists."),
        };
        let sub = self.text.fit(Face::Body, 28, &sub, c.w - 2 * MARGIN);
        // The title stands higher by as much as its letters would meet the line's (Large on the 720x720 square, hanzi and
        // kana); the list under them keeps its place.
        let lift = self.text.lower_under((Face::Title, 67, &title), (Face::Body, 28, &sub), 48);
        self.text.draw(c, Face::Title, 67, MARGIN, 160 - lift, pal().chalk, &title);
        self.text.draw(c, Face::Body, 28, MARGIN, 208, pal().dust, &sub);
        // A heading and three lines under it.
        let (g1, g2) = (pocket_ui::type_scale::grow(37), pocket_ui::type_scale::grow(28));
        let (top, row, gap) = (246, 196 + (g1 + 3 * g2) * 6 / 5, 12);
        let pitch = row + gap;
        let visible = (((pocket_ui::kit::content_bottom(c.h) - top) / pitch) as usize).max(1);
        let first = super::window_start(p.sel, visible, p.rows.len());
        let w = c.w - 2 * MARGIN;
        // The list scrolls smoothly under its edges (`app_motion`).
        let first_f = self.motion.scroll_at(4, 0, first, Instant::now());
        let mut band = c.rows(top, top + visible as i32 * pitch - gap);
        for (k, off) in super::app_motion::rows_in_view(first_f, visible, p.rows.len()) {
            let (r, c) = (&p.rows[k], &mut band);
            let y = (off * pitch as f32).round() as i32;
            let selected = k == p.sel;
            let (fg, dim) = self.row_back(c, (MARGIN, y, w, row), stripe(&r.system), selected);
            let tx = MARGIN + STRIPE + 28;
            let tw = w - STRIPE - 56;
            let mut side_w = 0;
            if r.related {
                side_w = self.text.width(Face::Body, 28, "Related: remake") + 32;
                self.text.draw_right(c, Face::Body, 28, MARGIN + w - 28, y + 52 + g1, dim, "Related: remake");
            }
            if r.preferred {
                side_w = self.text.width(Face::Body, 28, "Preferred") + 32;
                self.text.draw_right(c, Face::Body, 28, MARGIN + w - 28, y + 52 + g1, fg, "Preferred");
                game_card::paint_mark(c, MARGIN + w - 28 - side_w + 8, y + 42 + g1, Status::Completed, fg);
                side_w += 24;
            }
            let head = if r.related { format!("{} · {}", r.title, r.system_name) } else { r.system_name.clone() };
            let head = self.text.fit(Face::Title, 37, &head, tw - side_w);
            self.text.draw(c, Face::Title, 37, tx, y + 54 + g1, fg, &head);
            let release = if r.title != p.title && !r.related { format!("{} · {}", r.title, r.release) } else { r.release.clone() };
            let lines = [(release, fg), (r.runs.clone(), dim), (r.saves.clone(), dim)];
            for (i, (line, colour)) in lines.into_iter().filter(|(l, _)| !l.is_empty()).enumerate() {
                let line = self.text.fit(Face::Body, 28, &line, tw);
                self.text.draw(c, Face::Body, 28, tx, y + 98 + g1 + g2 + i as i32 * pocket_ui::type_scale::line(28, 12), colour, &line);
            }
            self.hits.row(Area::new(MARGIN, top + y, w, row), k);
            self.motion.row(MARGIN, top + y, w, row + gap);
        }
        scroll_bar(c, c.w - MARGIN + 16, top, visible as i32 * pitch - gap, first, visible, p.rows.len());
        self.hits.list(p.sel, p.rows.len(), 0.0, pitch as f32);
        self.paint_hint_row(c, &p.hints());
    }

    /// A short list on a sheet over the dimmed page, like the card's status picker.
    fn paint_sheet(&mut self, c: &mut Canvas, sheet: &Sheet) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        // For the snapshot checks of Settings → Text size: the page under the sheet is dimmed, not read.
        pocket_ui::text::boxes::covered();
        let (w, row, gap) = (pocket_ui::type_scale::wide(640, 37), pocket_ui::type_scale::row(76, 37), 8);
        let x = (c.w - w) / 2;
        // The whole sheet (title, rows and bottom padding) stays above the hints. In Large, eight rows no longer
        // fit on a native 768-line output; the window must shrink with the available height as well as grow in type.
        let room = (pocket_ui::kit::content_bottom(c.h) - 32 - 168).max(row);
        let shown = sheet.rows.len().min(8).min(((room + gap) / (row + gap)).max(1) as usize);
        let first = super::window_start(sheet.sel, shown, sheet.rows.len());
        let total = shown as i32 * (row + gap) - gap;
        let top = (pocket_ui::kit::content_bottom(c.h) - total - 168) / 2 + 120;
        let (sx, sy, sw, sh) = (x - 48, top - 120, w + 96, total + 168);
        c.rect(sx, sy, sw, sh, pal().void);
        if pal().t > 0 {
            c.frame(sx, sy, sw, sh, 1, pal().pick(VOID, 0xd6d0c4));
            game_card::lift_shadow(c, sx, sy + sh, sw, pal().t);
        }
        let title = self.text.fit(Face::Title, 50, &sheet.title, w);
        self.text.draw(c, Face::Title, 50, x, top - 36, pal().chalk, &title);
        let stripe_colour = stripe(if sheet.single { CURATOR_STRIPE } else { STICKER_STRIPE });
        for (k, (label, tick)) in sheet.rows.iter().enumerate().skip(first).take(shown) {
            let y = top + (k - first) as i32 * (row + gap);
            let selected = k == sheet.sel;
            let (fg, dim) = match tick {
                Some(_) => self.row_back(c, (x, y, w, row), stripe_colour, selected),
                None => {
                    if selected {
                        c.rect(x, y, w, row, pal().label);
                    }
                    if selected {
                        (pal().ink, pal().label_dust)
                    } else {
                        (pal().dust, pal().dust)
                    }
                }
            };
            match tick {
                Some(on) => {
                    game_card::paint_mark(c, x + STRIPE + 36, y + row / 2, if *on { Status::Completed } else { Status::NotStarted }, if *on { fg } else { dim });
                    let label = self.text.fit(Face::Title, 37, label, w - STRIPE - 100);
                    self.text.draw(c, Face::Title, 37, x + STRIPE + 72, y + row / 2 + pocket_ui::type_scale::base(13, 37), fg, &label);
                }
                None => {
                    self.text.draw(c, Face::Body, 28, x + STRIPE + 72, y + row / 2 + pocket_ui::type_scale::base(10, 28), fg, label);
                }
            }
            self.hits.row(Area::new(x, y, w, row), k);
        }
        // Longer than its window (the case stickers, then the player's own): a scroll bar at the sheet's right edge.
        if sheet.rows.len() > shown {
            let n = sheet.rows.len() as i32;
            let (bar_h, bar_y) = (total * shown as i32 / n, total * first as i32 / n);
            c.rect(sx + sw - 24, top, 4, total, pal().pill);
            c.rect(sx + sw - 24, top + bar_y, 4, bar_h.max(12), pal().chip);
        }
        self.hits.list(sheet.sel, sheet.rows.len(), 0.0, (row + gap) as f32);
        c.rect(0, pocket_ui::kit::content_bottom(c.h), c.w, c.h - pocket_ui::kit::content_bottom(c.h), pal().void);
        self.paint_hint_row(c, &sheet.hints());
    }

    // ---- Settings → Curator ---------------------------------------------------------------------------------------

    pub(crate) fn open_curator_settings(&mut self) -> Option<SettingsPage> {
        self.curator.settings_sel = 0;
        Some(SettingsPage::Curator)
    }

    /// "On >" in the Settings list.
    pub(crate) fn curator_list_value(&self) -> String {
        let p = &self.curator.prefs;
        let on = [p.lens, p.echoes, p.merge_versions, p.history].iter().filter(|x| **x).count();
        if on == 0 {
            "Off >".to_string()
        } else {
            "On >".to_string()
        }
    }

    pub(crate) fn curator_settings_input(&mut self, b: Button) -> Option<SettingsPage> {
        // `settings_sel` counts the rows shown (`shown_rows`).
        let shown = shown_rows();
        let n = shown.len();
        let sel = &mut self.curator.settings_sel;
        match b {
            Button::Up => *sel = (*sel + n - 1) % n,
            Button::Down => *sel = (*sel + 1) % n,
            b if b == CANCEL => return Some(SettingsPage::List(super::settings_row(SETTINGS_NAME))),
            b if b == CONFIRM || b == Button::Left || b == Button::Right => {
                let row = shown[(*sel).min(n - 1)];
                // Rows above the selection come and go with these switches: Home under Settings stays on its game.
                let keep = super::app_library::KeepSelection::note(&self.items, self.sel, &self.systems);
                let saved = self.curator.prefs.edit(&self.data_dir, |p| {
                    let s = switch(p, row);
                    *s = !*s;
                });
                if let Err(e) = saved {
                    eprintln!("curator: not saved: {e}");
                    pocket_ui::ui_sound::refuse();
                    return Some(SettingsPage::Curator);
                }
                // The pause menu reads the flag, not the file (`app_pixel_path.rs`).
                self.pixel_path = self.curator.prefs.pixel_path;
                // Over the game keeps its Pixel Path level only with it (`over_game::Level::offered`).
                if self.over_game.offered(self.pixel_path) != self.over_game {
                    self.over_game = self.over_game.offered(self.pixel_path);
                    self.save_settings();
                }
                self.curator_counts();
                self.rebuild();
                keep.restore(&self.items, &self.systems, &mut self.sel, &mut self.prev_sel);
            }
            _ => {}
        }
        Some(SettingsPage::Curator)
    }

    pub(crate) fn paint_curator_settings(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        // On a short screen (768 lines) the rows share what is left above the explanation (as many lines as it has: a third ran
        // into the hints on the Brick) and the hints.
        let step = pocket_ui::type_scale::line(NU_SMALL, 12);
        let shown = shown_rows();
        let sel = self.curator.settings_sel.min(shown.len() - 1);
        let width = c.w - 2 * (pad + NU_BTN_PAD);
        let help = self.text.wrap_prose(Face::Body, NU_SMALL, SETTINGS_ROWS[shown[sel]].1, width);
        let row = row.min((pocket_ui::kit::hint_bar_top(c.h) - 16 - top - 44 - help.len().max(2) as i32 * step) / shown.len() as i32).max(row * 3 / 4);
        for (i, (name, _)) in shown.iter().map(|r| SETTINGS_ROWS[*r]).enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            // The name stops short of the value (a wide face, a long German name): "…" rather than over "On".
            let room = right - NU_BTN_PAD - self.text.width(Face::Body, font, "Off").max(self.text.width(Face::Body, font, "On")) - 24 - (pad + NU_BTN_PAD);
            let name = self.text.fit(Face::Body, font, name, room);
            if i == sel {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, &name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, &name);
            }
            let on = *switch(&mut self.curator.prefs.clone(), shown[i]);
            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, if i == sel { pal().ink } else { pal().text }, if on { "On" } else { "Off" });
        }
        self.hits.list(sel, shown.len(), 0.0, row as f32);
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut y = top + shown.len() as i32 * row + 44;
        // Never under the hints: what doesn't fit ends with "…" (at the smallest rows).
        let last = pocket_ui::kit::hint_bar_top(c.h) - 8 - pocket_ui::type_scale::px(NU_SMALL) as i32 / 4;
        let room = if y > last { 0 } else { ((last - y) / step + 1) as usize };
        for line in self.text.wrap_prose_at_most(Face::Body, NU_SMALL, SETTINGS_ROWS[shown[sel]].1, width, room.max(1)).into_iter().take(room) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().text, &line);
            y += step;
        }
        y += 18;
        let note = "Everything Curator knows comes with pocket-ui and stays on the Pocket: it works without a network.";
        // Above the hints (with larger text it may be shortened with "…").
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        self.text.paragraph(c, Face::Body, 24, (left, y), width, pocket_ui::type_scale::line(24, 8), bottom, pal().quiet, note);
        self.nu_hints(c, &[("B", "Back"), ("A", "Change")]);
    }

    // ---- haptics, sounds, snapshots ---------------------------------------------------------------------------------

    /// Where Curator's pages stand, for the UI sounds and haptics.
    pub(crate) fn curator_mark(&self) -> (u8, usize, usize, usize, usize) {
        match &self.curator.page {
            None => (0, self.curator.settings_sel, 0, 0, 0),
            Some(Page::Lens(p)) => {
                let (f, v, col, picks, excluded) = p.mark();
                (1, f, v, col as usize + 2 * excluded, picks)
            }
            Some(Page::Echoes(p)) => (2, p.sel, p.elsewhere.len(), 0, 0),
            Some(Page::Versions(p)) => (3, p.sel, p.rows.iter().position(|r| r.preferred).unwrap_or(0), 0, 0),
            Some(Page::Stickers { sheet, year, .. }) => (4, sheet.sel, sheet.rows.iter().filter(|r| r.1 == Some(true)).count(), sheet.rows.len(), usize::from(*year)),
            Some(Page::Options { sheet, .. }) => (5, sheet.sel, 0, 0, 0),
            Some(Page::Order { sheet, .. }) => (9, sheet.sel, 0, 0, 0),
            Some(Page::Name(n)) => (6, n.kb.row * 16 + n.kb.col, n.kb.text.len(), n.kb.shift as usize, n.kb.symbols as usize),
            Some(Page::History(p)) => (7, p.sel, p.period.span as usize, p.period.first as usize, p.ready() as usize),
            Some(Page::Review(p)) => (8, p.card, p.period.first as usize, p.ready() as usize, 0),
            Some(Page::Pick { sheet, step }) => (10, sheet.sel, sheet.rows.len(), matches!(step, super::app_pick::Step::Actions(_)) as usize, 0),
        }
    }

    /// `--snapshot curator:<what>`: Curator's screens with the library of `POCKETUI_ES_SYSTEMS` and the player's files in
    /// `POCKETUI_DATA`; the index is built right away. `<what>`:
    /// `home[:<look>]` (Home on the Curator row), `hub[:<look>:<row>]` (on a smart shelf, or in that look on that row; 0 is the Lens), `shelf:<i>`, `options[:<keys>]`, `lens[:<keys>]` (keys r l u d a b x y s, as for
    /// `setup:`, and L R for L1 R1), `save[:<keys>]` (naming the shelf those picks make), `card:<system>:<name>[:<downs>]`, `echoes:<system>:<name>`,
    /// `versions:<system>:<name>`, `stickers:<system>:<name>`, `settings[:<row>]`, `options`, `ready[:lens]` (before the
    /// index is there), `justplay-card[:<seed>[:<n>]]` (Just Play's card); play history's `history…` and `review…`
    /// (`App::history_snapshot`). In the keys, `S` is SELECT (the Lens's order), `s` START and `Y` a held Y on the Lens.
    pub(crate) fn curator_snapshot(&mut self, rest: &str) {
        std::env::set_var("POCKETUI_SNAPSHOT_POCKET_CORE", "1");
        self.curator_build(true, true);
        let parts: Vec<&str> = rest.split(':').collect();
        let what = parts.first().copied().unwrap_or("home");
        let game = |app: &App| -> Option<(usize, usize)> {
            let (sys, name) = (parts.get(1)?, parts.get(2)?);
            let s = app.systems.iter().position(|x| pocket_ui::region_pairs::same_shelf(&x.name, sys))?;
            let g = app.systems[s].games.iter().position(|g| g.name.to_lowercase().contains(&name.to_lowercase()))?;
            Some((s, g))
        };
        let keys = |app: &mut App, keys: &str| {
            for k in keys.chars() {
                // Y held on the Lens: every filter cleared, with its toast.
                if k == 'Y' {
                    app.lens_clear(Clear::All);
                    continue;
                }
                let b = match k {
                    'r' => Button::Right,
                    'l' => Button::Left,
                    'u' => Button::Up,
                    'd' => Button::Down,
                    'a' => CONFIRM,
                    'b' => CANCEL,
                    'x' => Button::North,
                    'y' => Button::West,
                    's' => Button::Start,
                    'S' => Button::Select,
                    'R' => Button::R1,
                    'L' => Button::L1,
                    _ => continue,
                };
                if app.curator.page.is_some() {
                    app.curator_input(b);
                } else {
                    app.press_tap(b);
                }
            }
        };
        self.screen = Screen::Home;
        self.rebuild();
        // Covers (Home's panels, `app_home_panel`) are decoded on the spot, not on the loader's thread.
        self.pictures.sync = true;
        match what {
            // "home[:<look>[:<row>]]": Home in a look on the Curator row, or on `favorites`, `justplay`, the first pinned `shelf` or
            // `sticker`, `nofavs` (Favorites whose games are all gone: the row as it would be with none), or `lens` (Home as a
            // new Pocket has it, on the Lens by itself; `newcontinue`: the same Home as it opens).
            "home" => {
                if let Some(look) = parts.get(1) {
                    self.theme = look_named(look);
                    self.rebuild();
                }
                let row = parts.get(2).copied().unwrap_or("curator");
                if matches!(row, "lens" | "newcontinue") {
                    self.curator.prefs = Prefs::default();
                    self.rebuild();
                    self.sel = Item::first_row(&self.items);
                    self.prev_sel = self.sel;
                }
                if row == "nofavs" {
                    self.favorites.list.clear();
                    self.rebuild();
                    let at = self.items.iter().rposition(|i| matches!(i, Item::Recent(_))).map_or(Item::first_row(&self.items), |i| i + 1);
                    self.items.insert(at, Item::Favorites);
                }
                let want = |i: &Item| match row {
                    "favorites" | "nofavs" => *i == Item::Favorites,
                    "shelf" => matches!(i, Item::SmartShelf(_)),
                    "sticker" => matches!(i, Item::Sticker(_)),
                    "justplay" => *i == Item::JustPlay,
                    "lens" => *i == Item::Lens,
                    "newcontinue" => false,
                    _ => *i == Item::Curator,
                };
                if let Some(i) = self.items.iter().position(want) {
                    self.sel = i;
                    self.prev_sel = i;
                }
                self.moved_at = Instant::now() - std::time::Duration::from_secs(2);
            }
            "hub" | "options" | "shelf" => {
                self.curator_activate(Item::Curator);
                // "hub:<look>:<row>": the list in that look with that row selected (0 is the Lens).
                if let (Some(look), true) = (parts.get(1), what == "hub") {
                    self.theme = look_named(look);
                    self.sel = parts.get(2).and_then(|n| n.parse().ok()).unwrap_or(0).min(self.items.len().saturating_sub(1));
                    self.prev_sel = self.sel;
                } else if what == "shelf" {
                    let i: usize = parts.get(1).and_then(|n| n.parse().ok()).unwrap_or(0);
                    self.curator_activate(Item::SmartShelf(i));
                } else if let Some(i) = self.items.iter().position(|i| matches!(i, Item::SmartShelf(_))) {
                    self.sel = i;
                    self.prev_sel = i;
                    if what == "options" {
                        self.curator_x();
                        // `options:<keys>`: on in the sheet ("options:da" opens the shelf's order).
                        keys(self, parts.get(1).copied().unwrap_or(""));
                    }
                }
            }
            "lens" | "save" => {
                self.open_lens(Lens::default(), None);
                keys(self, parts.get(1).copied().unwrap_or(""));
                if what == "save" {
                    // X saves from the filters; on a value it excludes.
                    self.curator_input(Button::Left);
                    self.curator_input(Button::North);
                }
            }
            "ready" => {
                // As before the index is there: no placeholder words.
                self.curator.index = None;
                self.rebuild();
                if parts.get(1) == Some(&"lens") {
                    self.open_lens(Lens::default(), None);
                } else if let Some(i) = self.items.iter().position(|i| *i == Item::Curator) {
                    self.sel = i;
                    self.prev_sel = i;
                }
            }
            "settings" => {
                self.settings_page = self.open_curator_settings();
                // `curator:settings:N` names a row of SETTINGS_ROWS; the page counts the rows it shows (`shown_rows`).
                let row: usize = parts.get(1).and_then(|n| n.parse().ok()).unwrap_or(0);
                let shown = shown_rows();
                self.curator.settings_sel = shown.iter().position(|r| *r >= row).unwrap_or(shown.len() - 1);
            }
            "card" | "echoes" | "versions" | "stickers" | "walk" => {
                let Some((s, g)) = game(self) else {
                    eprintln!("curator:{rest}: no such game");
                    return;
                };
                let (system, name, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
                self.show_card(Item::Game(s, g), system, name, path.clone());
                match what {
                    "echoes" => {
                        self.open_echoes(&path);
                        if let Some(Page::Echoes(p)) = self.curator.page.as_mut() {
                            if self.curator.prefs.not_on_device {
                                p.elsewhere = vec!["Burnout Paradise".into(), "Black".into(), "Need for Speed: Most Wanted".into()];
                            }
                        }
                    }
                    "versions" => self.open_versions(&path),
                    // The keys after the game's name press on the sheet: `stickers:snes:chrono:a` puts Completed on.
                    "stickers" => {
                        self.open_sticker_sheet(&path);
                        keys(self, parts.get(3).copied().unwrap_or(""));
                    }
                    _ => {}
                }
            }
            // The Cabinet look: the cabinet after `<keys>` (r l u d, a b; `cabinet_snapshot`), or the Lens's games
            // as a shelf of their own after the Lens keys (`cabinetlens:<keys>`).
            "cabinet" => self.cabinet_snapshot(parts.get(1).copied().unwrap_or("")),
            "cabinetlens" => {
                self.theme = pocket_ui::settings::Theme::Cabinet;
                self.open_lens(Lens::default(), None);
                keys(self, parts.get(1).copied().unwrap_or(""));
                self.curator_input(Button::Start);
                self.cabinet_snapshot("");
            }
            // Just Play's card (X on its row) with a fixed seed (`justplay-card[:<seed>[:<n>]]`, `n` more picks with Right), so
            // the snapshot shows the same game every time; `justplay-card:empty` before the index is there.
            "justplay-card" => {
                if parts.get(1) == Some(&"empty") {
                    self.curator.index = None;
                } else {
                    self.curator.rng = Some(Rng::new(parts.get(1).and_then(|n| n.parse().ok()).unwrap_or(1)));
                }
                self.curator_just_play_card(true);
                for _ in 0..parts.get(2).and_then(|n| n.parse().ok()).unwrap_or(0) {
                    self.card_input(Button::Right);
                }
            }
            "history" | "history-empty" | "history-cutoff" | "history-mixed" | "history-hub" | "history-home" | "review" => self.history_snapshot(what, &parts),
            // Actual library replacement while a connection is open, then B (tests/connections.rs).
            "connection-rescan" => self.connection_rescan_snapshot(parts.get(1).copied().unwrap_or("ps2"), parts.get(2).copied().unwrap_or("revenge")),
            // "rediscover[:<look>]": Curator's Rediscover in a look, opened from the Curator list (`app_connections`).
            "rediscover" => {
                if let Some(look) = parts.get(1) {
                    self.theme = look_named(look);
                }
                self.curator_activate(Item::Curator);
                if let Some(i) = self.items.iter().position(|i| *i == Item::Rediscover) {
                    self.sel = i;
                    self.prev_sel = i;
                    self.curator_activate(Item::Rediscover);
                }
                if self.theme == pocket_ui::settings::Theme::Cabinet {
                    self.cabinet_snapshot("");
                }
            }
            _ => eprintln!("curator:{rest}: unknown"),
        }
    }

    /// A key of a snapshot's walk (`info:<look>:walk:…`), where the pad's press would go (`UserEvent::Pad`): an open
    /// Curator page, else the card, else Home. `r l u d a b x y s` as `curator_snapshot`'s keys, `S` SELECT.
    pub(crate) fn walk_key(&mut self, k: char) {
        let b = match k {
            'r' => Button::Right,
            'l' => Button::Left,
            'u' => Button::Up,
            'd' => Button::Down,
            'a' => CONFIRM,
            'b' => CANCEL,
            'x' => Button::North,
            'y' => Button::West,
            's' => Button::Start,
            'S' => Button::Select,
            _ => return,
        };
        if self.curator.page.is_some() {
            self.curator_input(b);
        } else if self.emu_choice_on_shelf() {
            // Runs on over a card or a console page (`app_emu_choice`).
            self.emu_choice_input(b);
        } else if self.card.is_some() {
            self.card_input(b);
        } else if self.console.is_some() {
            // A console page, also one opened from a card's More › Console (`app_console`).
            self.console_input(b);
        } else {
            self.press_tap(b);
        }
    }

    /// After the first paint of a snapshot (which measures the card): `<downs>` presses of Down on the card, or keys
    /// (`y` Y, `d` Down, `u` Up, `r` Right, `l` Left, `a` A, `b` B: `card:ps2:revenge:yddddrr` is the status picker on the
    /// rating, two stars, `info:split:ps2:revenge:da` the list of the developer's games;
    /// `f` makes the open card's rows again as a new Curator index does, `c` as the sync conflicts' scan does).
    pub(crate) fn curator_snapshot_after(&mut self, rest: &str) {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.first() == Some(&"card") {
            let arg = parts.get(3).copied().unwrap_or("");
            if arg == "artwork" {
                if let Some(open) = self.card.as_mut() {
                    if let Some(i) = open.card.data.rows.iter().position(|row| row.kind == RowKind::Artwork) {
                        open.card.focus_row(i);
                        open.card.press(Button::East);
                    }
                }
                return;
            }
            let keys: Vec<char> = match arg.parse::<usize>() {
                Ok(downs) => vec!['d'; downs],
                // Only a word of these keys ("battery=game" is the Battery line's, `battery_snapshot`).
                Err(_) if !arg.chars().all(|k| k == 'X' || "xydrlfcuab".contains(k)) => Vec::new(),
                Err(_) => arg.chars().collect(),
            };
            for k in keys {
                let b = match k {
                    'x' => Button::North,
                    'y' => Button::West,
                    'd' => Button::Down,
                    'r' => Button::Right,
                    'l' => Button::Left,
                    'u' => Button::Up,
                    // A and B as the app takes them: A on a fact opens its list of games (Connections), B on that
                    // list comes back to the card.
                    // X as the app takes it: in the status picker of a completed game, its keepsake (`app_completed_card`).
                    'a' | 'b' | 'X' => {
                        let b = match k { 'a' => CONFIRM, 'b' => CANCEL, _ => Button::North };
                        if self.card.is_some() {
                            self.card_input(b);
                        } else {
                            self.press(b);
                        }
                        continue;
                    }
                    'f' => {
                        self.curator_card_refresh();
                        continue;
                    }
                    _ => {
                        self.conflicts_refresh();
                        continue;
                    }
                };
                if let Some(open) = self.card.as_mut() {
                    open.card.press(b);
                }
            }
        }
    }
}

/// The cabinet shelf of a Curator screen.
pub(crate) fn screen_shelf(screen: Screen) -> Option<ShelfKey> {
    Some(match screen {
        Screen::Curator => ShelfKey::Curator,
        Screen::LensResults => ShelfKey::Lens,
        Screen::Shelf(i) => ShelfKey::SmartShelf(i),
        Screen::Sticker(id) => ShelfKey::Sticker(id),
        Screen::Connection => ShelfKey::Connection,
        Screen::Rediscover => ShelfKey::Rediscover,
        _ => return None,
    })
}

/// The screen of one of Curator's cabinet shelves.
pub(crate) fn shelf_screen(key: ShelfKey) -> Option<Screen> {
    Some(match key {
        ShelfKey::Curator => Screen::Curator,
        ShelfKey::Lens => Screen::LensResults,
        ShelfKey::SmartShelf(i) => Screen::Shelf(i),
        ShelfKey::Sticker(id) => Screen::Sticker(id),
        ShelfKey::Connection => Screen::Connection,
        ShelfKey::Rediscover => Screen::Rediscover,
        _ => return None,
    })
}

/// A seed for "Just Play" from the clock: another sequence each time pocket-ui starts.
fn clock_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)
}

/// The Lens of a sticker's list.
fn sticker_lens(id: u32) -> Lens {
    let mut l = Lens::default();
    l.toggle(Facet::Stickers, &id.to_string());
    l
}

fn name_page(title: &str, name: &str, purpose: Purpose, back: Option<Page>) -> Page {
    Page::Name(Box::new(NameEntry { kb: Keyboard { text: name.to_string(), ..Default::default() }, title: title.to_string(), purpose, back: back.map(Box::new) }))
}

/// Save states of a file: pocket-core's slots and auto state, RetroArch's state.
fn save_states(system: &str, path: &Path) -> usize {
    let system = pocket_ui::region_pairs::own_system(system, path);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let base = pocket_ui::slots::base_at(system, path);
    let bases = if system == "nds" {
        vec![base.clone(), pocket_ui::ds::state_base(&base, "dsperate")]
    } else if system == "psx" {
        vec![base.clone(), pocket_ui::frozen_phone::swanstation_state_base(&base, pocket_ui::frozen_phone::SWANSTATION_CORE)]
    } else {
        pocket_ui::armgba::bases(system, &base)
    };
    let slots: usize = bases.iter().map(|base| pocket_ui::slots::filled(base).iter().filter(|f| **f).count()).sum();
    let auto = bases.iter().filter(|base| pocket_ui::state_file::exists(&pocket_ui::slots::auto_path(base))).count();
    let retroarch = pocket_ui::slots::states_dir().join(system).join(format!("{stem}.state")).exists() as usize;
    slots + auto + retroarch
}

/// Half the width of [`paint_exclude_mark`].
const EXCLUDE_R: i32 = 12;

/// An excluded value: a filled disc with a bar across it, edged in the row's colour. Beside the tick of a pick and the open ring
/// of a free value it reads by its shape alone.
fn paint_exclude_mark(c: &mut Canvas, cx: i32, cy: i32, edge: u32) {
    c.disc(cx, cy, EXCLUDE_R, edge);
    c.disc(cx, cy, EXCLUDE_R - 2, pal().alert);
    c.rect(cx - 6, cy - 2, 13, 5, pal().on_alert);
}

/// A thin bar at `x` from `top`, `h` tall, when a list has more rows than it shows.
fn scroll_bar(c: &mut Canvas, x: i32, top: i32, h: i32, first: usize, visible: usize, len: usize) {
    if len <= visible || len == 0 {
        return;
    }
    let bar_h = (h * visible as i32 / len as i32).max(40);
    let bar_y = top + (h - bar_h) * first as i32 / (len - visible).max(1) as i32;
    c.rect(x, top, 4, h, pal().spine);
    c.rect(x, bar_y, 4, bar_h, pal().dust);
}

/// A look by its snapshot name ("split"); the Shelf for anything else.
pub(crate) fn look_named(name: &str) -> pocket_ui::settings::Theme {
    use pocket_ui::settings::Theme;
    match name {
        "split" => Theme::Split,
        "cabinet" => Theme::Cabinet,
        _ => Theme::Shelf,
    }
}

/// Home's Curator rows with the year's row (`Some(year)` in its window): first among them, but after the Curator row,
/// which `Item::with_curator` lifts to the top of the list looks only while it leads the rows.
pub(crate) fn with_year_row(mut rows: Vec<Item>, year: Option<i32>) -> Vec<Item> {
    if let Some(year) = year {
        let at = usize::from(rows.first() == Some(&Item::Curator));
        rows.insert(at, Item::Review(year));
    }
    rows
}

#[cfg(test)]
mod year_row_tests {
    use super::{with_year_row, Item};

    /// With the Lens on, the year's row must not push the Curator row off the top of Home: it stands first among the
    /// other Curator rows. Without the Lens it leads them (before History); outside its window nothing changes.
    #[test]
    fn the_year_row_keeps_curator_on_top() {
        let home = vec![Item::Recent(0), Item::System(0)];
        let lens = with_year_row(vec![Item::Curator, Item::SmartShelf(0)], Some(2026));
        assert_eq!(lens, [Item::Curator, Item::Review(2026), Item::SmartShelf(0)]);
        let items = Item::with_curator(home.clone(), lens, true);
        assert_eq!(items, [Item::Curator, Item::Recent(0), Item::Review(2026), Item::SmartShelf(0), Item::System(0)], "Curator on top, the year after Continue");
        assert_eq!(with_year_row(vec![Item::History], Some(2026)), [Item::Review(2026), Item::History]);
        assert_eq!(with_year_row(vec![Item::Curator], None), [Item::Curator]);
        let cabinet = Item::with_curator(home, with_year_row(vec![Item::Curator], Some(2026)), false);
        assert_eq!(cabinet, [Item::Recent(0), Item::Curator, Item::Review(2026), Item::System(0)], "the cabinet keeps them as shelves after Continue");
    }
}

#[cfg(test)]
mod shown_rows_tests {
    use super::{shown_rows_in, SETTINGS_ROWS, PIXEL_PATH_ROW};

    /// 0.8.3: Android's player has no Pixel Path (`device::ANDROID_HIDES` "pixel_path"), so Settings → Curator shows no switch
    /// for it there; every other row stays, in its order. Elsewhere all rows.
    #[test]
    fn curator_settings_leave_out_pixel_path_where_the_pause_menu_has_none() {
        assert_eq!(SETTINGS_ROWS[PIXEL_PATH_ROW].0, "Pixel Path in the pause menu");
        assert_eq!(shown_rows_in(false), (0..SETTINGS_ROWS.len()).collect::<Vec<_>>());
        let android = shown_rows_in(true);
        assert!(!android.contains(&PIXEL_PATH_ROW));
        assert_eq!(android.len(), SETTINGS_ROWS.len() - 1);
        assert!(android.windows(2).all(|w| w[0] < w[1]), "the rows keep their order");
        assert!(pocket_ui::device::hides_in("pixel_path", true, false, true), "Android hides Pixel Path");
    }
}

#[cfg(test)]
mod lens_home_tests {
    use super::*;
    use pocket_ui::library::{Game, System};

    fn console(games: usize) -> System {
        System {
            name: "gb".into(),
            fullname: "Game Boy".into(),
            emulator: None,
            core: None,
            emulators: vec![],
            games: (0..games).map(|g| Game { name: format!("Game {g}"), path: format!("/roms/gb/{g}.gb").into() }).collect(),
            parts: Vec::new(),
        }
    }

    /// Home's own list, with no other page over it: the Lens stands there from the first game on, and not before, whatever
    /// else (an app, a console without games) is on Home.
    #[test]
    fn the_lens_is_in_homes_list_from_the_first_game_on() {
        let prefs = Prefs::default();
        assert!(prefs.lens_row && prefs.lens_alone(), "a new Pocket has the Lens by itself");
        let home = |systems: &[System]| Item::with_lens(Item::with_apps(Item::home(std::iter::empty(), false, 0..systems.len()), true), lens_to_offer(&prefs, systems));
        assert_eq!(home(&[]), [Item::Streaming], "no console");
        assert_eq!(home(&[console(0)]), [Item::Streaming, Item::System(0)], "a console without a game");
        assert_eq!(home(&[console(0), console(1)]), [Item::Lens, Item::Streaming, Item::System(0), Item::System(1)], "one game");
    }
}
