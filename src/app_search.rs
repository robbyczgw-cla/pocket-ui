//! Part of the pocket-ui binary: finding games fast. The game search (`pocket_ui::search_page`, the Search row at the
//! top of Home) and the letter jump of the lists (`pocket_ui::letters`, L2 and R2), with what they need from the App:
//! the index made on a thread after the first frame, covers read on a thread of their own, painting and touch.
//!
//! Nothing here runs on a keypress beyond the filter (`search::Index::search`, well under a millisecond for 5,000
//! games on a desktop) and painting what is on screen.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::image::{self, Image};
use pocket_ui::keyboard::{Key, Special};
use pocket_ui::letters::{self, Edge, Flash, Triggers};
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::palette::*;
use pocket_ui::search::{Hit, Index, Recent};
use pocket_ui::search_page::{Action, Focus, SearchPage};
use pocket_ui::settings::Theme;
use pocket_ui::text::Face;
use pocket_ui::touch::{Area, Gesture};
use winit::event_loop::ActiveEventLoop;

use super::app_switcher::star_room;
use super::{stripe, system_short, window_start, App, Item, Screen, UserEvent, CANCEL, CONFIRM};

/// The query field under the heading.
const FIELD_Y: i32 = 100;
const FIELD_H: i32 = 84;
/// Under "No game matches …": a game that isn't on the SD card is the likelier reason before a typo, which the search
/// mostly forgives (the first-day run, 2026-10-26, searched "mario kart" on a card without it and was told to spell).
const NO_MATCH: &str = "It may not be in your games folder. Or check the spelling, or type less of the name.";
/// R2's hint in Search while it finds only the shelf's games, and while it finds every RomM game too; the heading then.
const ALL_ROMM_HINT: &str = "All RomM";
const DOWNLOADED_HINT: &str = "Downloaded";
const ALL_ROMM_TITLE: &str = "Search all RomM games";
/// Where the list starts, and where the keyboard starts while it is shown: its last row ends over the hint bar
/// (`kit::content_bottom`), so the keyboard stays clear of it on every screen (610 on 1080 lines, 490 on the Mini V1's 960).
const LIST_TOP: i32 = 208;

fn kb_top(w: i32, h: i32) -> i32 {
    pocket_ui::kit::content_bottom(h) - (5 * key_h(w, h) + 4 * pocket_ui::kit::chrome(KEY_GAP, h))
}
/// The keyboard keeps its share of the screen on the Brick, leaving room for results above it; on the RG Rotate's
/// square the keys are taller (`type_scale::keyboard_key`), four results still fit over them.
fn key_h(w: i32, h: i32) -> i32 {
    if h < 740 && pocket_ui::kit::short_screen(h) { 58 } else { pocket_ui::type_scale::keyboard_key(pocket_ui::kit::chrome(62, h), w, h) }
}
const KEY_GAP: i32 = 8;
/// Rows of results while typing (four fit over the keyboard) and in the results (the keyboard stepped aside).
const TYPING_ROW: (i32, i32) = (88, 72);
const RESULTS_ROW: (i32, i32) = (100, 84);
const ROW_GAP: i32 = 8;
/// Rows of the recent searches: 60 px around Title 37, taller with Settings → Text size (`type_scale`).
fn recent_row() -> i32 {
    pocket_ui::type_scale::row(60, 37)
}
/// The letter of a jump: a square this big in the middle of the screen.
const FLASH: i32 = 260;
/// Covers kept while the search is open; more and the oldest go (they are read again when needed).
const THUMBS_MAX: usize = 240;

enum Slot {
    Pending,
    Ready(Rc<Image>),
    Missing,
}

/// Reads covers on its own thread, newest request first; shrunk to the size asked for.
#[derive(Clone)]
struct Reader {
    queue: JobQueue,
    generation: Arc<std::sync::atomic::AtomicU64>,
    done: Arc<Mutex<Vec<Read>>>,
}

/// A cover by ROM and size; a job (the cover's possible files); what was read.
type ThumbKey = (PathBuf, i32);
type Job = (ThumbKey, Vec<PathBuf>);
type JobQueue = Arc<(Mutex<VecDeque<(u64, Job)>>, Condvar)>;
type Read = (ThumbKey, Option<Image>);

impl Reader {
    fn start() -> Option<Reader> {
        let r = Reader { queue: Default::default(), done: Default::default(), generation: Default::default() };
        let worker = r.clone();
        std::thread::Builder::new()
            .name("search-covers".into())
            .spawn(move || {
                let _unpause = pocket_ui::background_io::on_unpause({
                    let queue = worker.queue.clone();
                    move || {
                        let (lock, cv) = &*queue;
                        let _g = lock.lock();
                        cv.notify_all();
                    }
                });
                loop {
                    let (generation, (key, candidates)) = {
                        let (lock, cv) = &*worker.queue;
                        let mut q = lock.lock().unwrap();
                        loop {
                            if pocket_ui::background_io::paused() {
                                q = cv.wait(q).unwrap();
                                continue;
                            }
                            if let Some(job) = q.pop_front() {
                                break job;
                            }
                            q = cv.wait(q).unwrap();
                        }
                    };
                    let Some(img) = pocket_ui::background_io::job(|| read_thumb(&candidates, key.1)) else {
                        if generation == worker.generation.load(std::sync::atomic::Ordering::Acquire) {
                            worker.queue.0.lock().unwrap().push_back((generation, (key, candidates)));
                        }
                        continue;
                    };
                    let mut done = worker.done.lock().unwrap();
                    if generation == worker.generation.load(std::sync::atomic::Ordering::Acquire) {
                        done.push((key, img));
                    }
                }
            })
            .ok()?;
        Some(r)
    }

    fn ask(&self, job: Job) {
        let (lock, cv) = &*self.queue;
        let generation = self.generation.load(std::sync::atomic::Ordering::Acquire);
        lock.lock().unwrap().push_front((generation, job));
        cv.notify_one();
    }

    fn forget(&self) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::Release);
        self.queue.0.lock().unwrap().clear();
        self.done.lock().unwrap().clear();
    }

    fn take(&self) -> Vec<Read> {
        std::mem::take(&mut *self.done.lock().unwrap())
    }
}

/// The first of `candidates` that is there, fitted into `size` x `size`.
fn read_thumb(candidates: &[PathBuf], size: i32) -> Option<Image> {
    let path = candidates.iter().find(|p| pocket_ui::background_io::exists(p))?;
    let img = image::load_image(path)?;
    let (w, h) = img.fit(size, size);
    Some(img.resized(w, h))
}

/// The search, the letter jump, and what they keep between frames.
#[derive(Default)]
pub(crate) struct FindUi {
    /// The open search.
    pub page: Option<SearchPage>,
    index: Option<Arc<Index>>,
    building: Option<mpsc::Receiver<Index>>,
    /// The index has been asked for (after the first frame, or when the library changed).
    asked: bool,
    /// Read on the first opening; tiny.
    recent: Option<Recent>,
    triggers: Triggers,
    flash: Option<Flash>,
    reader: Option<Reader>,
    thumbs: HashMap<ThumbKey, Slot>,
    /// Where the last frame put the keys and the rows, for taps.
    keys: Vec<(Area, usize, usize)>,
    rows: Vec<(Area, usize)>,
    /// Snapshots read covers at once rather than on the thread.
    pub(crate) inline: bool,
    /// The RomM games the shelf leaves out (Show games: Downloaded) as the index has them: its systems from `shelf_len`
    /// on are these (`romm_shelf::off_shelf`).
    pub(crate) off_shelf: Arc<Vec<pocket_ui::library::System>>,
    shelf_len: usize,
}

impl FindUi {
    pub fn is_open(&self) -> bool {
        self.page.is_some()
    }
}

impl App {
    // ---- the index ------------------------------------------------------------------------------------------

    /// Called as the loop turns: once the first frame is out, the index is made on a thread; what it and the cover
    /// reader bring is taken in.
    pub(crate) fn find_tick(&mut self) {
        if self.start_work.settled() && !self.find.asked {
            self.find_build_index();
        }
        let mut changed = false;
        if let Some(rx) = &self.find.building {
            match rx.try_recv() {
                Ok(index) => {
                    let index = Arc::new(index);
                    self.find.index = Some(index.clone());
                    self.find.building = None;
                    // Only for a search that is open: it asks RomM's state, which this must not wait for.
                    if self.find.page.is_some() {
                        let (shown, from) = self.search_systems();
                        if let Some(page) = self.find.page.as_mut() {
                            page.set_index(index);
                            page.set_systems(shown, from);
                            changed = true;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.find.building = None,
            }
        }
        if let Some(reader) = self.find.reader.as_ref().filter(|_| self.find.page.is_some()) {
            for (key, img) in reader.take() {
                self.find.thumbs.insert(key, img.map_or(Slot::Missing, |i| Slot::Ready(Rc::new(i))));
                changed = true;
            }
        }
        if changed && self.find.is_open() {
            self.request_redraw();
        }
    }

    /// Makes the index of every game on a thread; the search uses it once it is there. The RomM games the shelf leaves
    /// out come after the shelf's systems, searched only when the player asks (`SearchPage::with_off_shelf`).
    fn find_build_index(&mut self) {
        self.find.asked = true;
        self.find.off_shelf = pocket_ui::romm_shelf::off_shelf();
        self.find.shelf_len = self.systems.len();
        let names: Vec<(usize, usize, String)> = self
            .systems
            .iter()
            .chain(self.find.off_shelf.iter())
            .enumerate()
            .flat_map(|(s, sys)| sys.games.iter().enumerate().map(move |(g, game)| (s, g, game.name.clone())))
            .collect();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("search-index".into()).spawn(move || {
            let started = Instant::now();
            let index = Index::build(names.iter().map(|(s, g, n)| (*s, *g, n.as_str())));
            println!("search: index of {} games made in {:?}", index.len(), started.elapsed());
            let _ = tx.send(index);
        });
        match spawned {
            Ok(_) => self.find.building = Some(rx),
            Err(e) => eprintln!("search: no thread for the index: {e}"),
        }
    }

    /// The library was read again: the index is made anew (an open search fills in when it is there).
    pub(crate) fn find_library_changed(&mut self) {
        self.played_refresh();
        self.find.index = None;
        self.find.building = None;
        self.find_build_index();
        // New names may bring new Japanese letters (`app_library`).
        self.library_prewarm_names();
    }

    /// A read of the library ended: when it left other RomM games off the shelf than the index has (a pairing, Show games,
    /// a download), the index is made again.
    pub(crate) fn find_off_shelf_check(&mut self) {
        if self.find.asked && !Arc::ptr_eq(&self.find.off_shelf, &pocket_ui::romm_shelf::off_shelf()) {
            self.find.index = None;
            self.find.building = None;
            self.find_build_index();
        }
    }

    /// A game Search found off the shelf (a RomM game not downloaded while Show games is Downloaded).
    pub(crate) fn off_shelf_game(&self, s: usize, g: usize) -> Option<(&pocket_ui::library::System, &pocket_ui::library::Game)> {
        let sys = self.find.off_shelf.get(s)?;
        Some((sys, sys.games.get(g)?))
    }

    /// The system a start of `system`'s game `path` goes by when the shelf has none: the one of the RomM games off it.
    pub(crate) fn off_shelf_system(&self, system: &str, path: &Path) -> Option<pocket_ui::library::System> {
        let s = self.find.off_shelf.iter().find(|s| s.name == system && s.games.iter().any(|g| g.path == path))?;
        // Its facts for the start; its games are Search's.
        Some(pocket_ui::library::System {
            name: s.name.clone(),
            fullname: s.fullname.clone(),
            emulator: s.emulator.clone(),
            core: s.core.clone(),
            emulators: s.emulators.clone(),
            games: Vec::new(),
            parts: Vec::new(),
        })
    }

    /// Something moves: the letter of a jump, or an open search waits for its index or covers.
    pub(crate) fn find_animating(&self) -> bool {
        let now = Instant::now();
        self.find.flash.is_some_and(|f| f.needs_frames(now))
            || (self.find.is_open() && (self.find.building.is_some() || self.find.thumbs.values().any(|s| matches!(s, Slot::Pending))))
    }

    /// A fingerprint of the search and the jump, for the UI sounds and the haptic tick.
    pub(crate) fn find_mark(&self) -> Option<(Focus, usize, usize, usize, usize, usize)> {
        self.find.page.as_ref().map(SearchPage::mark)
    }

    // ---- the letter jump ------------------------------------------------------------------------------------

    /// L2/R2 arrive as travel on the Mini V2: on the shelf and its pages they become presses (and a pull reported
    /// both ways counts once). None: the event is used up.
    pub(crate) fn trigger_event(&mut self, ev: UserEvent) -> Option<UserEvent> {
        let UserEvent::Pad(pe) = &ev else { return Some(ev) };
        // In a game they are the game's (and pocket-core's shortcuts).
        if self.running.is_some() {
            self.find.triggers.reset();
            return Some(ev);
        }
        let source = match pe {
            PadEvent::Axis { source, .. } | PadEvent::Button { source, .. } => *source,
            _ => return Some(ev),
        };
        match self.find.triggers.feed(pe) {
            Edge::Other => Some(ev),
            Edge::Drop => None,
            Edge::Button(button, pressed) => Some(UserEvent::Pad(PadEvent::Button { source, button, pressed })),
        }
    }

    /// The group a row sorts under for the jump: its first letter, `letters::TOP` for Home's rows above the systems
    /// and for favourites at the front of a console shelf when Favourites first is on.
    pub(crate) fn letter_group_with(&self, item: Item, favs: Option<&std::collections::HashSet<&Path>>) -> char {
        if let Some(set) = favs {
            if let Item::Game(s, g) = item {
                if set.contains(self.systems[s].games[g].path.as_path()) {
                    return letters::TOP;
                }
            }
        }
        match item {
            Item::Game(s, g) => letters::initial(&self.systems[s].games[g].name),
            Item::System(s) => letters::initial(&self.systems[s].fullname),
            _ => letters::TOP,
        }
    }

    fn letter_group(&self, item: Item) -> char {
        if self.favourites_first && matches!(self.screen, Screen::Games(_)) && self.is_favorite(item) {
            return letters::TOP;
        }
        self.letter_group_with(item, None)
    }

    /// L2 (`forward` false) or R2: to the previous or next first letter, with the letter shown large.
    pub(crate) fn letter_jump(&mut self, forward: bool) {
        if self.theme == Theme::Cabinet && self.screen != Screen::Crate {
            // The cabinet's L1/R1 already jump by letter along a shelf (`cabinet::step`).
            let before = self.items.get(self.sel).copied();
            self.cabinet_step(if forward { Button::R1 } else { Button::L1 });
            let now = self.items.get(self.sel).copied();
            if now != before {
                self.find.flash = now.and_then(|i| Flash::new(self.letter_group(i), Instant::now()));
            }
            return;
        }
        // Home's Search row is not part of the alphabet.
        let first = Item::first_row(&self.items);
        let favs = (self.favourites_first && matches!(self.screen, Screen::Games(_))).then(|| self.favorites.path_set());
        let groups: Vec<char> = self.items[first..].iter().map(|i| self.letter_group_with(*i, favs.as_ref())).collect();
        if let Some(to) = letters::jump(&groups, self.sel.saturating_sub(first), forward) {
            self.select(first + to);
            self.find.flash = Flash::new(groups[to], Instant::now());
        }
    }

    /// The letter of the last jump, large in the middle, fading out.
    pub(crate) fn paint_letter_flash(&mut self, c: &mut Canvas) {
        let Some(flash) = self.find.flash else { return };
        let Some(alpha) = flash.alpha(Instant::now()) else {
            self.find.flash = None;
            return;
        };
        // 960's share of its size under 960 lines (`kit::chrome`): at 260 it was a third of the Brick's 768 and stood over
        // the case's "Not played yet" (audit 0.6 #17).
        let size = pocket_ui::kit::chrome(FLASH, c.h);
        // In the Shelf look over the spines, where the jump lands, not over the name above them (`app_cabinet`).
        let (x, y) = ((c.w - size) / 2, self.shelf_flash_top(c.w, c.h, size).unwrap_or((c.h - size) / 2 - 20));
        // The inverse of the page, like the selected row of the Minimal look: it reads over spines and labels alike.
        // Painted whole and then mixed over the page as one layer, so box and letter fade together into what is
        // behind them (mixing the letter's colour towards the box's left a bright letter on a faded box).
        let (back, ink) = (pal().text, pal().void);
        let letter = flash.letter.to_string();
        let font = pocket_ui::kit::chrome(200, c.h) as u32;
        let w = self.text.width(Face::Title, font, &letter);
        let mark = pocket_ui::text::boxes::mark();
        let text = &mut self.text;
        pocket_ui::motion::layer(c, x, y, size, size, alpha, |c| {
            blend_round_rect(c, x, y, size, size, 44, back, 240);
            text.draw(c, Face::Title, font, x + (size - w) / 2, y + size / 2 + pocket_ui::kit::chrome(70, c.h), ink, &letter);
        });
        // For the snapshot checks of Settings → Text size: the box covers the page's strings on purpose (as the CJK
        // check says of `letters:`), so what was under it is not read there; the letter painted into it is.
        pocket_ui::text::boxes::covered_since(mark, c, (x, y, size, size));
        // What tests/brick_look_proportions.rs measures: the box and the spines' top under it (Shelf), in canvas pixels.
        if crate::SNAPSHOT_RUN.load(std::sync::atomic::Ordering::Relaxed) {
            println!("letter-flash y={y} size={size} spines={} canvas={}x{}", self.shelf_spines_top(c.w, c.h).unwrap_or(-1), c.w, c.h);
        }
    }

    // ---- the search -----------------------------------------------------------------------------------------

    /// A on the Search row (or Up on the cabinet's top shelf): the search, with the keyboard and the recent searches.
    pub(crate) fn open_search(&mut self) {
        // A direction still held on the shelf would go on moving it underneath.
        self.held = None;
        if !self.find.asked {
            self.find_build_index();
        }
        self.find_tick();
        if self.find.reader.is_none() && !self.find.inline {
            self.find.reader = Reader::start();
        }
        let recent = self.find.recent.get_or_insert_with(|| Recent::load(&self.data_dir)).clone();
        let (shown, from) = self.search_systems();
        let mut page = SearchPage::new(recent, self.find.index.clone(), shown);
        if let Some(from) = from {
            page = page.with_off_shelf(from);
        }
        self.find.page = Some(page);
    }

    /// The index's systems the search shows (not the ones hidden from the shelf), and where the RomM games off the shelf
    /// begin among them while a RomM server is paired.
    fn search_systems(&self) -> (Vec<bool>, Option<usize>) {
        let mut shown: Vec<bool> = self.systems.iter().map(|s| !self.hidden.contains(&s.name)).collect();
        // The RomM games off the shelf, of the systems the shelf shows (the index has them after the shelf's own).
        let hidden = |id: &str| self.hidden.iter().any(|h| pocket_ui::region_pairs::same_shelf(h, id));
        shown.resize(self.find.shelf_len, false);
        shown.extend(self.find.off_shelf.iter().map(|s| !hidden(&s.name)));
        // `get`: a search opened right after the start waits the moment the read of `<data>/romm/` may still take.
        let paired = !self.find.off_shelf.is_empty() && self.romm.get().account.is_some();
        (shown, paired.then_some(self.find.shelf_len))
    }

    pub(crate) fn close_search(&mut self) {
        self.keep_last_query();
        self.find.page = None;
        self.search_covers_changed();
    }

    /// What is typed now comes back typed when the search opens next (`Recent::last`); saved only when it changed (a
    /// few hundred bytes), on closing and before a game starts.
    fn keep_last_query(&mut self) {
        let Some(page) = self.find.page.as_mut() else { return };
        let last = page.kb.text.trim().to_string();
        if page.recent.last == last {
            return;
        }
        page.recent.last = last;
        page.recent.save(&self.data_dir);
        self.find.recent = Some(page.recent.clone());
    }

    pub(crate) fn search_covers_changed(&mut self) {
        self.find.thumbs.clear();
        self.find.keys.clear();
        self.find.rows.clear();
        if let Some(reader) = &self.find.reader {
            reader.forget();
        }
    }

    /// A button while the search is open.
    pub(crate) fn search_input(&mut self, b: Button) {
        let Some(page) = self.find.page.as_mut() else { return };
        let selection = (page.focus, page.sel);
        let before = page.kb.text.clone();
        let action = page.press(b, CONFIRM, CANCEL);
        if b == Button::Select && action == Action::Close {
            // The way back, as B: any other key that changes the page sounds like a choice (`ui_sound::sound_for`).
            self.play_sound(pocket_ui::ui_sound::Sound::Back);
            pocket_ui::ui_sound::played();
        }
        let Some(page) = self.find.page.as_ref() else { return };
        if selection != (page.focus, page.sel) || page.kb.text != before {
            self.marquee.restart();
        }
        if page.kb.text != before {
            println!("search: {:?} → {} games in {:.2} ms", page.kb.text, page.hits.len(), page.took.as_secs_f64() * 1000.0);
        }
        self.search_action(action);
    }

    pub(crate) fn search_action(&mut self, action: Action) {
        // A search to remember: kept for the next opening and saved (a few hundred bytes).
        if let Some(page) = self.find.page.as_mut().filter(|p| p.recent_changed) {
            page.recent_changed = false;
            page.recent.save(&self.data_dir);
            self.find.recent = Some(page.recent.clone());
        }
        match action {
            Action::Nothing => {}
            Action::Refuse => pocket_ui::ui_sound::refuse(),
            Action::Close => self.close_search(),
            Action::Play(hit) => {
                self.keep_last_query();
                let Some((system, name, path)) = self.hit_game(hit) else { return };
                self.launch(system, name, path);
            }
            Action::Star(hit) => {
                let Some((system, name, path)) = self.hit_game(hit) else { return };
                let Some(starred) = self.star_or_say(&system, &name, &path) else { return };
                self.toast = Some((if starred { "Added to Favourites" } else { "Removed from Favourites" }.to_string(), Instant::now()));
                // Home's Favorites row comes or goes with it, and console shelves may reorder.
                self.rebuild_after_favorites_change();
            }
            Action::Details(hit) => {
                let Some((system, name, path)) = self.hit_game(hit) else { return };
                let item = match hit.system.checked_sub(self.find.shelf_len) {
                    Some(s) => Item::OffShelf(s, hit.game),
                    None => Item::Game(hit.system, hit.game),
                };
                // The card opens over the search; B on it comes back here.
                self.show_card(item, system, name, path);
            }
        }
    }

    /// (system id, name, ROM) of a result: a game of the shelf, or a RomM game off it.
    fn hit_game(&self, hit: Hit) -> Option<(String, String, PathBuf)> {
        let (sys, game) = match hit.system.checked_sub(self.find.shelf_len) {
            Some(s) => self.off_shelf_game(s, hit.game)?,
            None => {
                let sys = self.systems.get(hit.system)?;
                (sys, sys.games.get(hit.game)?)
            }
        };
        Some((sys.name.clone(), game.name.clone(), game.path.clone()))
    }

    /// A game starts while the search is open (A on a result, or Play on its card): the search closes, and the shelf
    /// under the launch fade is the game's system with the game selected, which is where B leads after the game.
    pub(crate) fn search_launching(&mut self, path: &Path) {
        if !self.find.is_open() {
            return;
        }
        // The search opened over the crate: a game from the crate leads back there.
        let from_crate = self.screen == Screen::Crate;
        self.close_search();
        let found = self.systems.iter().enumerate().find_map(|(s, sys)| sys.games.iter().position(|g| g.path == path).map(|g| (s, g)));
        let Some((s, g)) = found else { return };
        if !self.shelf_space.on_shelf(path) {
            // A game in the crate has no console shelf: B after it leads to the crate it was found from, the game
            // selected there, or else Home.
            if from_crate && self.shelf_space_on() {
                self.home_item = Some(Item::Crate);
                self.screen = Screen::Crate;
                self.rebuild();
                if let Some(at) = self.items.iter().position(|i| *i == Item::Game(s, g)) {
                    self.sel = at;
                    self.prev_sel = at;
                    self.moved_at = Instant::now() - Duration::from_secs(1);
                }
                return;
            }
            self.home_item = None;
            self.screen = Screen::Home;
            self.rebuild();
            return;
        }
        // By series, a game on a series' shelf is not on its console's: B leads back to that series.
        let series = if self.on_console_shelf(path) { None } else { self.series.shelves.iter().position(|sh| sh.games.iter().any(|(at, p, _)| *at == (s, g) && p == path)) };
        match series {
            Some(i) => {
                self.home_item = Some(Item::Series(i));
                self.screen = Screen::Series(i);
            }
            None => {
                self.home_item = Some(Item::System(s));
                self.screen = Screen::Games(s);
            }
        }
        self.rebuild();
        if let Some(at) = self.items.iter().position(|i| *i == Item::Game(s, g)) {
            self.sel = at;
            self.prev_sel = at;
            // Fully pulled out, as a selection at rest.
            self.moved_at = Instant::now() - Duration::from_secs(1);
        }
    }

    /// The cover of a game for a result row, read on the thread; None while it is coming or when there is none.
    pub(crate) fn search_thumb(&mut self, system: &str, rom: &Path, size: i32) -> Option<Rc<Image>> {
        let key = (rom.to_path_buf(), size);
        if let Some(slot) = self.find.thumbs.get(&key) {
            return match slot {
                Slot::Ready(img) => Some(img.clone()),
                _ => None,
            };
        }
        if self.find.thumbs.len() >= THUMBS_MAX {
            self.find.thumbs.retain(|_, s| matches!(s, Slot::Pending));
        }
        let mut candidates = vec![pocket_ui::covers::active_cover_path(&self.data_dir, system, rom)];
        if system == "ports" {
            let launcher = rom.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            candidates.extend(pocket_ui::ports::launcher_images(&launcher));
        }
        // After pocket-ui's own: the picture in the player's EmulationStation gamelist (`app_gamelist`).
        candidates.extend(self.gamelist_cover(system, rom));
        match (&self.find.reader, self.find.inline) {
            (Some(reader), false) => {
                reader.ask((key.clone(), candidates));
                self.find.thumbs.insert(key, Slot::Pending);
                None
            }
            _ => {
                let img = read_thumb(&candidates, size).map(Rc::new);
                self.find.thumbs.insert(key, img.clone().map_or(Slot::Missing, Slot::Ready));
                img
            }
        }
    }

    pub(crate) fn paint_search(&mut self, c: &mut Canvas) {
        let Some(page) = self.find.page.take() else { return };
        self.paint_search_page(c, &page);
        self.find.page = Some(page);
    }

    fn paint_search_page(&mut self, c: &mut Canvas, page: &SearchPage) {
        c.clear(pal().void);
        self.find.keys.clear();
        self.find.rows.clear();
        let right = c.w - MARGIN;
        let width = c.w - 2 * MARGIN;
        self.paint_top_line(c, Some(if page.can_widen() && page.all_romm { ALL_ROMM_TITLE } else { "Search" }), pal().dust);
        let typing = page.focus == Focus::Keys;
        let scale = |px| pocket_ui::kit::chrome(px, c.h);
        let (field_y, field_h, list_top) = (scale(FIELD_Y), scale(FIELD_H), scale(LIST_TOP));
        let (count_base, query_base) = (field_y + scale(54), field_y + scale(62));
        let (caret_inset, caret_h) = (scale(16), scale(52));

        // The query: paper while it is being typed, a spine while the results have the buttons.
        let (field, ink, dim) = if typing { (pal().label, pal().ink, pal().label_dust) } else { (pal().spine, pal().chalk, pal().dust) };
        c.rect(MARGIN, field_y, width, field_h, field);
        let count = search_count(page);
        let count_w = if count.is_empty() { 0 } else { self.text.width(Face::Body, 28, &count) + 28 };
        if !count.is_empty() {
            self.text.draw_right(c, Face::Body, 28, right - 28, count_base, dim, &count);
        }
        let room = width - 56 - count_w;
        let text_x = MARGIN + 28;
        let w = if page.kb.text.is_empty() {
            // The caret stands at the start; the hint begins after it, not under it.
            let after_caret = if typing { 16 } else { 0 };
            let (px, hint) = self.text.fit_sizes(Face::Title, &[50, 37], "Any game, by its name", room - after_caret);
            self.text.draw(c, Face::Title, px, text_x + after_caret, query_base, dim, &hint);
            0
        } else {
            // A long query shows its end, where the typing is. What was typed is the player's own: painted as it is,
            // never through the translation table ("unknown" stayed "unknown", not "unbekannt").
            let was = self.text.translating();
            self.text.set_translate(false);
            let shown = tail_fit(&mut self.text, &page.kb.text, room);
            // The last time's query, marked as a whole the way selected text is (a tint of the ink under the letters, no
            // caret after it): the first letter typed replaces it, B clears it.
            let marked = typing && page.kept;
            if marked {
                let mw = self.text.width(Face::Title, 50, &shown);
                c.rect(text_x - 8, field_y + caret_inset, mw + 16, caret_h, mix(field, ink, 56));
            }
            let w = self.text.draw(c, Face::Title, 50, text_x, query_base, ink, &shown);
            self.text.set_translate(was);
            w
        };
        if typing && !page.kept {
            c.rect(text_x + w + 4, field_y + caret_inset, 4, caret_h, ink);
        }

        // The keys are on the lower touch screen (`app_lower_keys`): the list keeps the whole screen above.
        let keys_here = typing && !self.lower_keys_below();
        let bottom = if keys_here { kb_top(c.w, c.h) - 16 } else { pocket_ui::kit::content_bottom(c.h) };
        if page.showing_recent() {
            self.paint_recent(c, page, bottom);
        } else if page.hits.is_empty() && !page.waiting() {
            // A magnifying glass by an empty box (`ui_art`), right of the words: the keyboard may take the room below.
            let k = pocket_ui::ui_art::empty_scale(c.h);
            let (aw, ah) = pocket_ui::ui_art::size(pocket_ui::ui_art::Art::Search, k);
            let width = if list_top + 16 + ah <= bottom && aw * 3 < width && !(keys_here && pocket_ui::kit::short_screen(c.h)) {
                pocket_ui::ui_art::paint(c, pocket_ui::ui_art::Art::Search, c.w - MARGIN - aw, list_top + 16, k);
                width - aw - 40
            } else {
                width
            };
            let q = self.text.fit(Face::Title, 37, &format!("No game matches “{}”", page.kb.text.trim()), width);
            // Over the keyboard of a short screen (768 lines) the heading stands higher and the reason is set smaller, so
            // that its two lines stay above the keys.
            let over_keys = keys_here && pocket_ui::kit::short_screen(c.h);
            self.text.draw(c, Face::Title, 37, MARGIN, list_top + if over_keys { 44 } else { 60 }, pal().chalk, &q);
            let mut y = list_top + if over_keys { 82 } else { 106 } + pocket_ui::type_scale::grow(28);
            let font = if over_keys { 24 } else { 28 };
            let step = pocket_ui::type_scale::line(font, 10);
            // Over the keys, only the lines that end above them (1280x720 and 1024x768 in Large text: the reason ran
            // under the first key row); the last one that fits ends with "…".
            let fit = if over_keys { (if kb_top(c.w, c.h) - 16 < y { 0 } else { (kb_top(c.w, c.h) - 16 - y) / step + 1 }).clamp(0, 2) as usize } else { 2 };
            for line in self.text.wrap_prose_at_most(Face::Body, font, NO_MATCH, width, fit).into_iter().take(fit) {
                self.text.draw(c, Face::Body, font, MARGIN, y, pal().dust, &line);
                y += step;
            }
        } else {
            self.paint_hits(c, page, bottom);
        }
        if keys_here {
            self.paint_search_keys(c, page);
        }

        let mut hints: Vec<(&str, &str)> = match (page.focus, page.selected_hit()) {
            (Focus::Keys, _) => {
                let mut keys = vec![("A", "Type"), ("B", if page.kb.text.is_empty() { "Close" } else if page.kept { "Clear" } else { "Delete" })];
                // START opens the list only when it holds something (`SearchPage::open_results` refuses an empty one).
                if !page.is_empty() {
                    keys.push(("START", "Results"));
                }
                keys
            }
            // A RomM game off the shelf has no star (Favourites lists the shelf's games).
            (Focus::Results, Some(hit)) if page.off_shelf(hit) => vec![("A", "Play"), ("X", "Details"), ("B", "Keyboard")],
            (Focus::Results, Some(hit)) => {
                let starred = self.hit_game(hit).is_some_and(|(_, _, path)| self.favorites.contains(&path));
                vec![("A", "Play"), ("Y", if starred { "Unstar" } else { "Star" }), ("X", "Details"), ("B", "Keyboard")]
            }
            (Focus::Results, None) => vec![("A", "Search"), ("B", "Keyboard")],
        };
        // The other scope, then the way out: after the page's own keys, so a short bar leaves these out first, and SELECT
        // before R2 (B leads out too, and the shelf's bar has named SELECT already).
        if page.can_widen() {
            hints.push(("R2", if page.all_romm { DOWNLOADED_HINT } else { ALL_ROMM_HINT }));
        }
        hints.push(("SELECT", "Close"));
        self.paint_hint_row(c, &hints);
        self.paint_toast(c);
    }

    /// Nothing typed yet: the recent searches, or a word on what can be typed.
    fn paint_recent(&mut self, c: &mut Canvas, page: &SearchPage, bottom: i32) {
        let width = c.w - 2 * MARGIN;
        let top = pocket_ui::kit::chrome(LIST_TOP, c.h);
        if page.recent.list.is_empty() {
            // Over the keys of the Smart Pro's 720 lines (under 768) the two lines move up as the results' do; the second
            // only where it ends above the keys.
            let up = c.h < 768 && top + 106 + pocket_ui::type_scale::grow(28) + 10 > bottom;
            let (px, hint) = self.text.fit_sizes(Face::Title, &[37, 28], "Type part of a game's name.", width);
            self.text.draw(c, Face::Title, px, MARGIN, top + if up { 44 } else { 60 }, pal().chalk, &hint);
            let games: usize = self.systems.iter().filter(|s| !self.hidden.contains(&s.name)).map(|s| s.games.len()).sum();
            let line = if page.can_widen() && page.all_romm {
                let more: usize = self.find.off_shelf.iter().map(|s| s.games.len()).sum();
                let n = games + more;
                format!("Every game here and on RomM is searched, {n} in all. Small typos are fine.")
            } else {
                format!("Every game on the shelf is searched, {games} in all. Small typos are fine.")
            };
            let y = top + if up { 82 } else { 106 } + pocket_ui::type_scale::grow(28);
            if top != LIST_TOP {
                let step = pocket_ui::type_scale::line(28, pocket_ui::kit::chrome(10, c.h));
                let fit = ((bottom - y) / step + 1).clamp(0, 2) as usize;
                for (i, line) in self.text.wrap_prose_at_most(Face::Body, 28, &line, width, fit).iter().enumerate() {
                    self.text.draw(c, Face::Body, 28, MARGIN, y + i as i32 * step, pal().dust, line);
                }
            } else if c.h >= 768 || y + 10 <= bottom {
                let line = self.text.fit(Face::Body, 28, &line, width);
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, &line);
            }
            return;
        }
        self.text.draw(c, Face::Body, 28, MARGIN, top + 30, pal().dust, "Recent searches");
        let top = top + 52 + pocket_ui::type_scale::grow(28);
        let pitch = recent_row() + ROW_GAP;
        let selected = (page.focus == Focus::Results).then_some(page.sel);
        for (i, q) in page.recent.list.iter().enumerate() {
            let y = top + i as i32 * pitch;
            if y + recent_row() > bottom {
                break;
            }
            let on = selected == Some(i);
            pocket_ui::kit::shelf_row(c, MARGIN, y, width, recent_row(), on);
            let q = self.text.fit(Face::Title, 37, q, width - 56);
            self.text.draw(c, Face::Title, 37, MARGIN + 28, y + recent_row() / 2 + pocket_ui::type_scale::base(13, 37), if on { pal().ink } else { pal().chalk }, &q);
            self.find.rows.push((Area::new(MARGIN, y, width, recent_row()), i));
        }
        self.hits.list(page.sel, page.recent.list.len(), 0.0, pitch as f32);
    }

    /// The games found, a window of them around the selection.
    fn paint_hits(&mut self, c: &mut Canvas, page: &SearchPage, bottom: i32) {
        let typing = page.focus == Focus::Keys;
        // The rows of the results while the keys are on the lower screen (`app_lower_keys`): the list has the whole screen.
        let compact = typing && !self.lower_keys_below();
        let scale = |px| pocket_ui::kit::chrome(px, c.h);
        let top = scale(LIST_TOP);
        let (row_h, thumb) = if compact { (scale(TYPING_ROW.0), scale(TYPING_ROW.1)) } else { RESULTS_ROW };
        let gap = if compact { scale(ROW_GAP) } else { ROW_GAP };
        let pitch = row_h + gap;
        let visible = ((bottom - top + gap) / pitch).max(1) as usize;
        let first = window_start(page.sel, visible, page.hits.len());
        // The results scroll smoothly under their edges (`app_motion`); new results start at rest.
        let key = (page.hits.len() as u64) << 1 | compact as u64;
        let first_f = self.motion.scroll_at(5, key, first, Instant::now());
        let w = c.w - 2 * MARGIN;
        let mut band = c.rows(top, top + visible as i32 * pitch - gap);
        for (i, off) in super::app_motion::rows_in_view(first_f, visible, page.hits.len()) {
            let y = (off * pitch as f32).round() as i32;
            let selected = !typing && i == page.sel;
            self.paint_hit(&mut band, page.hits[i], y, row_h, thumb, selected);
            self.find.rows.push((Area::new(MARGIN, top + y, w, row_h), i));
            self.motion.row(MARGIN, top + y, w, pitch);
        }
        self.hits.list(page.sel, page.hits.len(), 0.0, pitch as f32);
        // More below or above: a thin bar on the right, as on the game card.
        if page.hits.len() > visible {
            let track = (visible as i32 * pitch - gap).max(1);
            let h = (track * visible as i32 / page.hits.len() as i32).max(24);
            let y = top + (track - h) * first as i32 / (page.hits.len() - visible).max(1) as i32;
            pocket_ui::retro::pill(c, c.w - MARGIN + 18, y, 4, h, 2, pal().chip);
        }
    }

    /// One result: the system's stripe, the cover, the name (with its star), the system on a badge at the right.
    fn paint_hit(&mut self, c: &mut Canvas, hit: Hit, y: i32, h: i32, thumb: i32, selected: bool) {
        let Some((system, name, path)) = self.hit_game(hit) else { return };
        let (x, w) = (MARGIN, c.w - 2 * MARGIN);
        let colour = stripe(&system);
        let (bg, fg, sub) = if selected { (pal().label, pal().ink, pal().label_dust) } else { (pal().spine, pal().chalk, pal().dust) };
        c.rect(x, y, w, h, bg);
        if selected {
            pocket_ui::game_card::lift_shadow(c, x, y + h, w, pal().t);
        }
        c.rect(x, y, STRIPE, h, colour);
        // The cover, or a tile in the system's colour with the first letter while there is none (or it is coming).
        let (tx, ty) = (x + STRIPE + 14, y + (h - thumb) / 2);
        match self.search_thumb(&system, &path, thumb) {
            Some(img) => {
                let (iw, ih) = (img.w as i32, img.h as i32);
                c.blit_scaled(&img, tx + (thumb - iw) / 2, ty + (thumb - ih) / 2, iw, ih);
            }
            None => {
                c.rect(tx, ty, thumb, thumb, mix(colour, bg, 150));
                let letter = letters::initial(&name).to_string();
                let lw = self.text.width(Face::Title, 37, &letter);
                self.text.draw(c, Face::Title, 37, tx + (thumb - lw) / 2, ty + thumb / 2 + pocket_ui::type_scale::base(13, 37), sub, &letter);
            }
        }
        // The system badge: a dot of its colour and its short name.
        let short = system_short(&self.systems, &system);
        let short = self.text.fit(Face::Body, 21, &short, pocket_ui::type_scale::wide(220, 21));
        let sw = self.text.width(Face::Body, 21, &short);
        let (bw, bh) = (sw + 52, pocket_ui::type_scale::row(36, 21));
        let bx = x + w - 20 - bw;
        let by = y + (h - bh) / 2;
        pocket_ui::retro::pill(c, bx, by, bw, bh, bh / 2, if selected { mix(pal().label, pal().ink, 24) } else { pal().keycap });
        c.disc(bx + 20, by + bh / 2, 6, colour);
        self.text.draw(c, Face::Body, 21, bx + 34, by + bh / 2 + pocket_ui::type_scale::base(8, 21), if selected { pal().ink } else { pal().chalk }, &short);
        let title_x = tx + thumb + 22;
        let fav = self.favorites.contains(&path);
        // The name whole, or the part that tells the game apart, a step smaller before it is cut (`title_block::row`).
        let room = bx - 20 - title_x - if fav { star_room(37) } else { 0 };
        let (shown, px) = pocket_ui::title_block::row(&mut self.text, Face::Title, 37, &name, room);
        let baseline = y + h / 2 + pocket_ui::type_scale::base(13, px);
        let w = self.text.draw_name(c, Face::Title, px, title_x, baseline, fg, &shown);
        if fav {
            App::paint_title_star(c, title_x + w, baseline, px, fg);
        }
    }

    /// The keyboard under the results while typing.
    fn paint_search_keys(&mut self, c: &mut Canvas, page: &SearchPage) {
        let width = c.w - 2 * MARGIN;
        let key_w = (width - KEY_GAP * 9) / 10;
        for (r, row) in page.kb.rows().iter().enumerate() {
            let key_h = key_h(c.w, c.h);
            let y = kb_top(c.w, c.h) + r as i32 * (key_h + pocket_ui::kit::chrome(KEY_GAP, c.h));
            let widths: Vec<i32> = row
                .iter()
                .map(|k| match k {
                    Key::Special(Special::Space) => 4 * key_w + 3 * KEY_GAP,
                    Key::Special(_) => 2 * key_w + KEY_GAP,
                    Key::Char(_) => key_w,
                })
                .collect();
            let total: i32 = widths.iter().sum::<i32>() + KEY_GAP * (widths.len() as i32 - 1);
            let mut x = (c.w - total) / 2;
            for (col, key) in row.iter().enumerate() {
                let on = r == page.kb.row && col == page.kb.col;
                c.rect(x, y, widths[col], key_h, if on { pal().label } else { pal().spine });
                let (label, face, px) = match key {
                    Key::Char(ch) => (ch.to_string(), Face::Title, 37),
                    Key::Special(Special::Space) => ("Space".to_string(), Face::Body, 24),
                    Key::Special(Special::Delete) => ("Delete".to_string(), Face::Body, 24),
                    Key::Special(_) => ("Results".to_string(), Face::Body, 24),
                };
                let lw = self.text.width(face, px, &label);
                self.text.draw(c, face, px, x + (widths[col] - lw) / 2, y + key_h / 2 + pocket_ui::type_scale::base(12, px), if on { pal().ink } else { pal().chalk }, &label);
                self.find.keys.push((Area::new(x, y, widths[col], key_h), r, col));
                x += widths[col] + KEY_GAP;
            }
        }
    }

    /// A toast over the search ("Added to Favourites"), as on the shelf.
    fn paint_toast(&mut self, c: &mut Canvas) {
        if let Some((msg, at)) = self.toast.clone() {
            if super::toast_age(at) < super::toast_len(&msg) {
                let w = self.text.width(Face::Body, 28, &msg) + 48;
                pocket_ui::retro::pill(c, c.w / 2 - w / 2, 36, w, 52, 26, KEYCAP);
                self.text.draw(c, Face::Body, 28, c.w / 2 - w / 2 + 24, 72, CHALK, &msg);
            }
        }
    }

    /// Touch on the search: a key types, a row is selected and then started, a swipe moves the list. False when the
    /// touch is for the rest of the screen (the hints at the bottom).
    pub(crate) fn search_touch(&mut self, el: &ActiveEventLoop, gesture: Option<Gesture>) -> bool {
        let Some(page) = self.find.page.as_mut() else { return false };
        match gesture {
            Some(Gesture::Tap { x, y }) => {
                if let Some(&(_, r, col)) = self.find.keys.iter().find(|(a, _, _)| a.contains(x, y)) {
                    // As if the cursor were on it and A pressed (with its sound and tick).
                    page.focus = Focus::Keys;
                    page.kb.row = r;
                    page.kb.col = col;
                    self.tap_button(el, CONFIRM);
                    return true;
                }
                if let Some(&(_, i)) = self.find.rows.iter().find(|(a, _)| a.contains(x, y)) {
                    if page.focus == Focus::Results && page.sel == i {
                        self.tap_button(el, CONFIRM);
                    } else {
                        self.marquee.restart();
                        let action = page.tap_row(i, CONFIRM, CANCEL);
                        self.search_action(action);
                        self.request_redraw();
                    }
                    return true;
                }
                false
            }
            // The list follows the finger: a swipe up shows what is further down.
            Some(Gesture::Scroll { steps, vertical: true }) => {
                let before = page.sel;
                page.scroll(-steps);
                if page.sel != before {
                    self.marquee.restart();
                }
                self.request_redraw();
                true
            }
            _ => false,
        }
    }

    /// `--snapshot search:<home|continue>[:<look>]`, `search:<fresh|empty|typing|results|none|romm>[:<text>[:<downs>]]`,
    /// `search:kept[:<query>]` (any of them with `:below`: the keys on a lower touch screen) and
    /// `--snapshot letters:<system>:<R2 presses>[:<look>]`: the search screen, Home's Search row, the letter of a jump.
    pub(crate) fn find_snapshot(&mut self, state: &str) -> bool {
        if let Some(rest) = state.strip_prefix("letters:") {
            let mut parts = rest.split(':');
            let id = parts.next().unwrap_or_default();
            let presses: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1);
            self.theme = snapshot_theme(parts.next());
            let Some(s) = self.systems.iter().position(|sys| pocket_ui::region_pairs::same_shelf(&sys.name, &id)) else { return false };
            self.screen = Screen::Games(s);
            self.rebuild();
            self.sel = 0;
            for _ in 0..presses {
                self.letter_jump(true);
            }
            // A snapshot is one picture of a state, painted whenever this machine gets to it: the letter shows whole,
            // as in the jump's first frame, not faded or gone by the clock (`Flash::alpha`). Its box still covers what
            // is under it on purpose (`paint_letter_flash`).
            self.find.flash = self.find.flash.and_then(|f| Flash::pinned(f.letter));
            self.prev_sel = self.sel;
            self.moved_at = Instant::now() - Duration::from_secs(2);
            return true;
        }
        let Some(rest) = state.strip_prefix("search:") else { return false };
        // "…:below": the keys on a lower touch screen (`app_lower_keys`), the list on the whole screen above.
        self.lower_keys.forced = rest.split(':').any(|p| p == "below");
        let mut parts = rest.split(':');
        let mut mode = parts.next().unwrap_or_default();
        self.find.inline = true;
        // "romm": the results with R2's All RomM on, a paired RomM's copies of the library's games standing in for
        // the ones the shelf leaves out; "romm-typing": the same on the keyboard.
        let romm = matches!(mode, "romm" | "romm-typing");
        if romm {
            mode = if mode == "romm" { "results" } else { "typing" };
            self.find.off_shelf = Arc::new(self.systems.clone());
        }
        self.find.shelf_len = self.systems.len();
        let names = self.systems.iter().chain(self.find.off_shelf.iter()).enumerate();
        let index = Index::build(names.flat_map(|(s, sys)| sys.games.iter().enumerate().map(move |(g, game)| (s, g, game.name.as_str()))));
        self.find.index = Some(Arc::new(index));
        self.find.asked = true;
        // "home": Home with the Search row selected; "continue": Home as it opens, on Continue under it.
        if mode == "home" || mode == "continue" {
            self.theme = snapshot_theme(parts.next());
            self.screen = Screen::Home;
            self.rebuild();
            // The Search row is under Curator's when that is on top (`shelf::Item::with_curator`).
            self.sel = if mode == "home" { self.items.iter().position(|i| *i == Item::Search).unwrap_or(0) } else { Item::first_row(&self.items) };
            self.prev_sel = self.sel;
            self.moved_at = Instant::now() - Duration::from_secs(2);
            return true;
        }
        // "kept:<query>": opened again after a game, the last query typed and marked (`SearchPage::kept`).
        if mode == "kept" {
            let last = parts.next().filter(|q| !q.is_empty()).unwrap_or("mario").to_string();
            self.find.recent = Some(Recent { list: vec!["zelda".into(), "metroid".into()], last });
            self.open_search();
            return self.find.page.is_some();
        }
        let text = parts.next().unwrap_or_default().to_string();
        let downs: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        // The recent searches the snapshot shows (not the ones saved in POCKETUI_DATA).
        self.find.recent = Some(if mode == "fresh" {
            Recent::default()
        } else {
            Recent { list: ["zelda", "mario kart", "pokemon crystal", "castlevania", "metroid"].iter().map(|s| s.to_string()).collect(), ..Default::default() }
        });
        self.open_search();
        let Some(page) = self.find.page.as_mut() else { return false };
        for ch in text.chars() {
            page.kb.text.push(ch);
        }
        // One keystroke filters what was typed.
        page.kb.text.push(' ');
        page.press(CANCEL, CONFIRM, CANCEL);
        // The cursor on the last letter typed, as after typing it.
        if let Some(last) = text.chars().last() {
            let rows = page.kb.rows();
            if let Some((r, col)) = rows.iter().enumerate().find_map(|(r, row)| row.iter().position(|k| *k == Key::Char(last)).map(|col| (r, col))) {
                page.kb.row = r;
                page.kb.col = col;
            }
        }
        if romm {
            let shown = vec![true; self.find.shelf_len + self.find.off_shelf.len()];
            page.set_systems(shown, Some(self.find.shelf_len));
            page.press(Button::R2, CONFIRM, CANCEL);
        }
        if mode == "results" {
            page.press(Button::Start, CONFIRM, CANCEL);
            for _ in 0..downs {
                page.press(Button::Down, CONFIRM, CANCEL);
            }
        }
        true
    }

    /// The cabinet's top shelf, where Up opens the search.
    pub(crate) fn cabinet_top_search(&self) -> bool {
        self.theme == Theme::Cabinet && self.screen != Screen::Crate && self.cabinet_cursor().is_some_and(|(s, _)| s == 0) && !self.systems.is_empty()
    }

    /// The search has something to find: a game on the card, and not in Kids Mode (whose shelf takes SELECT itself). SELECT
    /// opens it then, and the bars name SELECT Search; else SELECT keeps opening Recent games.
    pub(crate) fn search_works(&self) -> bool {
        !self.kids_live() && self.systems.iter().any(|s| !s.games.is_empty())
    }

    /// SELECT tapped on the shelf (`select_key`): the search, in every look; Recent games where there is nothing to search.
    /// Easy has no game switcher.
    pub(crate) fn select_tap(&mut self) {
        if self.search_works() {
            self.open_search();
        } else if !self.big_on() {
            self.open_switcher(false, false);
        }
    }

    /// SELECT pressed with no other button held: the start of a tap or a hold (`select_key`).
    pub(crate) fn select_alone_now(&self) -> bool {
        !pocket_ui::pad::Button::ALL.iter().any(|b| *b != Button::Select && self.pad.is_pressed(*b))
    }

    /// SELECT held alone on the shelf: Recent games (the game switcher) once it has been down for `select_key::HOLD`,
    /// while it is still held. Only on the page it went down on; in Easy, which has no switcher, the search.
    pub(crate) fn select_hold_tick(&mut self) {
        if self.select_key.wake().is_none() {
            return;
        }
        if self.running.is_some() || !self.on_press_page(Button::Select) {
            self.select_key.disarm();
            return;
        }
        if self.select_key.due(Instant::now()).is_some() {
            // The hold's sound, as for a press that opens the same (no input event comes with it).
            let before = self.feedback_view();
            self.select_held();
            self.sound_after(pocket_ui::ui_sound::Input::Release(Button::Select), before);
            self.request_redraw();
        }
    }

    /// What a SELECT hold opens: Recent games; in Easy the search.
    pub(crate) fn select_held(&mut self) {
        if self.big_on() {
            self.select_tap();
        } else {
            // For scripts/latency.py: the switcher's time counts from here.
            pocket_ui::trace::step("shelf: select held");
            self.open_switcher(false, false);
        }
    }
}

fn snapshot_theme(name: Option<&str>) -> Theme {
    match name.unwrap_or("shelf") {
        "split" => Theme::Split,
        "cabinet" => Theme::Cabinet,
        _ => Theme::Shelf,
    }
}

/// What the query found, said where the count stands (the field above, the line over the keys below): empty while
/// nothing is typed or nothing is found (the list says so in words).
pub(crate) fn search_count(page: &SearchPage) -> String {
    if page.waiting() {
        "Getting the list ready…".to_string()
    } else if page.showing_recent() || page.hits.is_empty() {
        String::new()
    } else {
        // Only the closest matches (a typo in the first letter was forgiven): said quietly, where the count is.
        match (page.hits.len(), page.closest) {
            (1, false) => "1 game".to_string(),
            (n, false) => format!("{n} games"),
            (1, true) => "1 close match".to_string(),
            (n, true) => format!("{n} close matches"),
        }
    }
}

/// The end of `s` that fits in `max` pixels, with an ellipsis in front when something was left out.
fn tail_fit(text: &mut pocket_ui::text::Text, s: &str, max: i32) -> String {
    tail_fit_at(text, 50, s, max)
}

/// `tail_fit` at type of `px`.
pub(crate) fn tail_fit_at(text: &mut pocket_ui::text::Text, px: u32, s: &str, max: i32) -> String {
    if text.width(Face::Title, px, s) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    for start in 1..chars.len() {
        let tail: String = std::iter::once('…').chain(chars[start..].iter().copied()).collect();
        if text.width(Face::Title, px, &tail) <= max {
            return tail;
        }
    }
    String::new()
}

/// A rounded rectangle mixed over what is there with `alpha` (0–255).
#[allow(clippy::too_many_arguments)]
fn blend_round_rect(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32, alpha: u8) {
    let r = r.min(w / 2).min(h / 2);
    // Its rows as one shape (gfx::Canvas::fill_rects_at): natively each screen pixel mixed by how much of it the shape
    // covers, not only every fourth design pixel.
    let rows: Vec<_> = (0..h)
        .map(|dy| {
            // How far this row is inset at the corners.
            let from_edge = if dy < r { r - dy } else if dy >= h - r { dy - (h - r - 1) } else { 0 };
            let inset = if from_edge > 0 { r - ((r * r - from_edge * from_edge) as f32).sqrt() as i32 } else { 0 };
            (x + inset, y + dy, w - 2 * inset, 1)
        })
        .collect();
    c.fill_rects_at(&rows, color, alpha);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r36s_readers_search_waits_for_the_game_before_reading_a_requested_cover() {
        let _guard = super::super::READER_GAME_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let r = Reader::start().unwrap();
        pocket_ui::covers::set_game_on(true);
        r.ask(((PathBuf::from("no-search-cover.n64"), 60), Vec::new()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let early = r.take();
        pocket_ui::covers::set_game_on(false);
        assert!(early.is_empty(), "the queued thumbnail must wait");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < until {
            if !r.take().is_empty() { return; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the thumbnail request was lost");
    }

    #[test]
    fn no_match_says_the_game_may_not_be_on_the_card_in_two_lines_at_most() {
        assert!(NO_MATCH.contains("not be in your games folder"));
        let de = pocket_ui::i18n::german().translate(NO_MATCH).expect("a German line");
        let mut text = pocket_ui::text::Text::new();
        text.set_translate(false);
        for s in [NO_MATCH, de.as_ref()] {
            // As painted: wrapped to the page's width (1240 less the margins), two lines at most, nothing left over.
            let lines = text.wrap_prose(Face::Body, 28, s, 1240 - 2 * MARGIN);
            assert!(lines.len() <= 2, "{s:?} takes {} lines", lines.len());
        }
    }
}
