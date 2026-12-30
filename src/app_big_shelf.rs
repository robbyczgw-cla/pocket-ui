//! Part of the pocket-ui binary: the Easy look, "Big" in the code (docs/BIG-SHELF.md; the order and the jumps are
//! `pocket_ui::big_shelf`). Kids Mode's shelf for a grown-up with 10 to 30 games: its big case and its big pause buttons
//! (`app_kids`), the normal game start and Quit, a short details card and the normal pause menu one press away, and
//! none of its closed doors.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::big_shelf::{self, Group};
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::kids::Colours;
use pocket_ui::pad::Button;
use pocket_ui::palette::pal;
use pocket_ui::settings::Theme;
use pocket_ui::shelf::Item;
use pocket_ui::text::Face;

use super::{App, MainItem, Screen, CANCEL, CONFIRM};

/// The lines under a game's name (`big_info`).
#[derive(Default)]
pub(crate) struct Info {
    top: Vec<String>,
    about: Option<String>,
    played: Option<String>,
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

#[derive(Default)]
pub(crate) struct Big {
    /// The lines under the selected game's name, made when the selection or the list changes.
    info: Option<(Item, pocket_ui::i18n::Lang, Rc<Info>)>,
    /// Cached wrapped description lines keyed by `(item, lang, effective_px, room, font_style, retro_letters)`.
    about_lines: Option<(Item, pocket_ui::i18n::Lang, u32, i32, pocket_ui::font_style::FontStyle, pocket_ui::font_style::RetroLetters, Rc<[String]>)>,
    groups: Vec<Group>,
    /// How many places in front are the favourites, and how many games on the systems behind them.
    front: usize,
    total: usize,
    /// Every game with a usable moment (`frozen::moments`), and which read that was.
    moments: Vec<PathBuf>,
    moments_read: u64,
    /// The list on Home is this look's.
    built: bool,
    /// The launcher was told of the first frame (`big_first_frame_noted`): until then the moment list waits (`moments_due`).
    ready: bool,
    moments_due: bool,
    /// A game didn't start: what to say and its file, until it is read (`big_paint_failure`).
    failure: Option<(big_shelf::Failure, String)>,
    /// A game with no saved moment: Quit has asked once.
    asked: bool,
    /// On the pause screen, the More row is selected.
    more_selected: bool,
    /// The line about an open case ("Open means your moment is waiting") was told once, ever (`Settings::open_case_told`).
    pub(crate) open_case_told: bool,
    /// That line is on the screen now.
    open_hint_up: bool,
    /// More was pressed: this pause shows the normal menu.
    more_open: bool,
}

/// Where the case row starts and how much of the screen it may take: smaller than Kids Mode's (0.095, (0.64, 0.61)).
const SHELF_TOP: f32 = 0.09;
const SHELF_ROOM: (f32, f32) = (0.55, 0.41);

/// Where the case row starts and its room on a screen `w` x `h`. Under 1000 lines the row starts a little higher, and
/// on the wide ones among them (1280x720) the case is smaller too: the hint bar is as large as on 1080 while the type
/// shrinks with the screen, and the lines under the name need the room. The 4:3 ones have it to spare.
fn case_room(w: i32, h: i32) -> (f32, (f32, f32)) {
    if h >= 1000 {
        (SHELF_TOP, SHELF_ROOM)
    } else if w * 2 > h * 3 {
        (SHELF_TOP - 0.02, (SHELF_ROOM.0, SHELF_ROOM.1 - 0.05))
    } else {
        (SHELF_TOP - 0.02, SHELF_ROOM)
    }
}

/// The pause screen's three rows, in a 1080-high screen's pixels: where the first starts, how tall each is, the gap.
pub(crate) const PAUSE_TOP: f32 = 232.0;
pub(crate) const PAUSE_ROW: f32 = 150.0;
pub(crate) const PAUSE_GAP: f32 = 26.0;
/// The name's type and its distance from the case, against Kids Mode's.
const NAME_SCALE: f32 = 0.84;

/// The player's own colours, in the shape Kids Mode's screens take them.
pub(crate) fn colours() -> Colours {
    let p = pal();
    Colours { top: p.void, bottom: mix(p.void, p.spine, 180), shape: p.spine, spark: p.dust, ink: p.chalk, accent: p.label, on_accent: p.ink }
}

pub(crate) fn paint_background(c: &mut Canvas) {
    let k = colours();
    let ch = c.h;
    let h = ch.max(1);
    if c.n() == 1 {
        let w = c.w as usize;
        let px = c.pixels_mut();
        for y in 0..ch {
            let col = mix(k.top, k.bottom, (y * 255 / h) as u32);
            px[y as usize * w..(y as usize + 1) * w].fill(col);
        }
        return;
    }
    // At n > 1 each screen row is filled once with the colour of its last covered design row,
    // identical to painting every design row 0..c.h in order via `c.rect(0, y, c.w, 1, ...)`.
    let n = c.n();
    let (_, _, _, fy) = c.cell(0, 0);
    let mut y = (n - 1 - fy as i32).min(c.h - 1);
    while y < c.h {
        c.rect(0, y, c.w, 1, mix(k.top, k.bottom, (y * 255 / h) as u32));
        y += n;
    }
    let last = c.h - 1;
    if last >= 0 && y - n != last {
        c.rect(0, last, c.w, 1, mix(k.top, k.bottom, (last * 255 / h) as u32));
    }
}

/// The colour a page's transition fades from (`motion_after_paint`): the background's middle, never what stands on it.
pub(crate) fn page_colour() -> u32 {
    let k = colours();
    mix(k.top, k.bottom, 128)
}

/// A tap beside the hints: as on Kids Mode's shelf, left and right of the case move, the case plays.
pub(crate) fn tap_button(x: f32, w: u32) -> Button {
    let w = w as f32;
    if x < w / 4.0 {
        Button::Left
    } else if x > w - w / 4.0 {
        Button::Right
    } else {
        CONFIRM
    }
}

impl Big {
    pub(crate) fn new(open_case_told: bool) -> Big {
        Big { open_case_told, ..Default::default() }
    }
}

impl App {
    /// The look is Big. (A child's shelf sets the Shelf look for itself: `kids_enter`.)
    pub(crate) fn big_on(&self) -> bool {
        self.theme == Theme::Big && !self.kids_live()
    }

    /// The big case is on Home. An empty card showing the starter screen keeps the normal starter flow even when
    /// a non-ROM tile such as PC streaming is present in `items`.
    pub(crate) fn big_live(&self) -> bool {
        big_live_state(self.big_on(), self.screen, self.items.is_empty(), self.showing_starter_screen())
    }

    /// The pause menu is Continue, Stop and More; More and its other pages (a card that refuses saves) are the normal ones.
    pub(crate) fn big_pause(&self) -> bool {
        // Cartridge mode's game: the normal menu, whose Shelf and "Save & power off" say what happens.
        self.big_on() && !self.big.more_open && self.running.is_some() && self.menu.as_ref().is_some_and(|m| matches!(m.page, super::Page::Main) && !m.cartridge)
    }

    pub(crate) fn big_menu_opened(&mut self) {
        self.kids.stop_selected = false;
        self.big.more_selected = false;
        self.big.more_open = false;
        self.big.asked = false;
    }

    pub(crate) fn big_more_selected(&self) -> bool {
        self.big.more_selected && self.big_pause()
    }

    /// Whether this pause's Quit keeps the moment, by the route and Continue where I quit (`quit_leaves_out_resume`).
    pub(crate) fn big_keeps_moment(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| !m.without_saving && !matches!(m.saves, pocket_ui::pause_saves::Saves::InGame(_)))
    }

    pub(crate) fn big_quit_word(&self) -> Option<&'static str> {
        self.big_on().then(|| if self.big_keeps_moment() { "Save & quit" } else { "Quit" })
    }

    /// The line at the bottom of the pause screen. No emulator's name: only what happens.
    pub(crate) fn big_pause_line(&self) -> Option<&'static str> {
        if !self.big_on() {
            return None;
        }
        let in_game = self.menu.as_ref().is_some_and(|m| matches!(m.saves, pocket_ui::pause_saves::Saves::InGame(_)));
        Some(if self.big.asked {
            "Have you saved in the game? A quits."
        } else if self.big_keeps_moment() {
            "Next time, A brings you back to this moment."
        } else if in_game {
            "This game keeps only what you save in it."
        } else {
            "Doesn't save where you are. In-game saves are kept."
        })
    }

    /// Up and Down go through the three; A on More opens the normal menu; START the quick settings; B and HOME go on.
    pub(crate) fn big_pause_press(&mut self, b: Button) {
        if self.menu.as_ref().is_some_and(|m| m.quitting) {
            return;
        }
        let at = if self.big.more_selected { 2 } else { self.kids.stop_selected as usize };
        match b {
            Button::Up | Button::Down => {
                let to = if b == Button::Up { (at + 2) % 3 } else { (at + 1) % 3 };
                self.big.more_selected = to == 2;
                self.kids.stop_selected = to == 1;
                self.big.asked = false;
            }
            Button::Start if !self.pad.is_pressed(Button::Select) => self.open_quick_settings_over_game(),
            Button::Mode => self.resume_game(None),
            b if b == CANCEL => self.resume_game(None),
            b if b == CONFIRM => match at {
                0 => self.resume_game(None),
                1 => self.big_quit(),
                _ => self.big.more_open = true,
            },
            _ => {}
        }
    }

    /// The pause menu's own Quit. A game that saves only in the game asks once; Continue where I quit off is the player's own choice.
    fn big_quit(&mut self) {
        let saves = self.menu.as_ref().map(|m| m.saves);
        if saves.is_some_and(asks_before_quit) && !std::mem::replace(&mut self.big.asked, true) {
            return;
        }
        let Some(menu) = self.menu.as_mut() else { return };
        menu.sel = menu.items().iter().position(|i| *i == MainItem::Quit).unwrap_or(menu.sel);
        self.menu_input(CONFIRM);
    }

    /// B on the normal menu's first page: back to Continue, Stop and More, where it came from. True: it is taken.
    pub(crate) fn big_back_from_more(&mut self, b: Button) -> bool {
        let first_page = self.menu.as_ref().is_some_and(|m| !m.quitting && matches!(m.page, super::Page::Main));
        if b == CANCEL && first_page && self.big_on() && self.big.more_open {
            self.big.more_open = false;
            return true;
        }
        false
    }

    /// A touch on the pause screen, on its release: each of the three where it stands.
    pub(crate) fn big_pause_touch(&mut self, ev: pocket_ui::touch::TouchEvent) {
        if ev.phase != pocket_ui::touch::Phase::Up || self.menu.as_ref().is_some_and(|m| m.quitting) {
            return;
        }
        let h = super::snapshot_dims().1 as f32;
        let y = ev.y;
        // The row the finger is nearest to (`kids_paint_pause`'s layout).
        let row = (((y / h * 1080.0 - PAUSE_TOP + PAUSE_GAP / 2.0) / (PAUSE_ROW + PAUSE_GAP)).floor() as i32).clamp(0, 2);
        self.big.more_selected = row == 2;
        self.kids.stop_selected = row == 1;
        self.big_pause_press(CONFIRM);
    }

    /// All the games of the systems on the shelf, in their stable order (`big_shelf::arrange`); with Shelf space on, only
    /// those on the shelf (the rest are in the crate, as in the other looks; 19.11.2026: Easy showed every game).
    pub(crate) fn big_items(&mut self) -> Vec<Item> {
        let shown: Vec<usize> = (0..self.systems.len()).filter(|s| !self.hidden.contains(&self.systems[*s].name)).collect();
        let favourites: Vec<(usize, usize)> = self
            .favorite_items()
            .into_iter()
            .filter_map(|i| match i {
                Item::Game(s, g) if shown.contains(&s) => Some((s, g)),
                _ => None,
            })
            .collect();
        let counts: Vec<(usize, usize)> = shown.iter().map(|s| (*s, self.systems[*s].games.len())).collect();
        let order = big_shelf::arrange_on_shelf(&counts, &favourites, |(s, g)| self.shelf_space.on_shelf(&self.systems[s].games[g].path));
        (self.big.groups, self.big.front, self.big.total) = (order.groups, order.front, order.total);
        let mut items: Vec<Item> = order.games.into_iter().map(|(s, g)| Item::Game(s, g)).collect();
        // Pocket Media stands behind the games, a group of its own that no game count knows (`big_title`).
        if self.media_there() {
            self.big.groups.push(big_shelf::Group { start: items.len(), system: None });
            items.push(Item::Media);
        }
        items
    }

    /// Before the list is made again: the game selected, and whether it is on the favourites in front.
    pub(crate) fn big_before_rebuild(&self) -> Option<(Item, bool)> {
        self.big_live().then(|| self.items.get(self.sel).map(|i| (*i, self.sel < self.big.front))).flatten()
    }

    /// A new list put the selection on a game's first place by its path (`KeepSelection`): back in the part of the list it was in.
    /// `in_front`: before the new list.
    pub(crate) fn big_keep_part(&mut self, in_front: bool) {
        if !self.big_live() || in_front || self.sel >= self.big.front {
            return;
        }
        let item = self.items[self.sel];
        if let Some(at) = self.items.iter().skip(self.big.front).position(|i| *i == item) {
            self.sel = self.big.front + at;
            self.prev_sel = self.sel;
        }
    }

    pub(crate) fn big_in_front(&self) -> bool {
        self.sel < self.big.front
    }

    /// After: the same game stays selected, in the same part of the list when it is still there. Coming to this look it
    /// opens on the game played last; leaving it, the other look's first row.
    pub(crate) fn big_after_rebuild(&mut self, was: Option<(Item, bool)>) {
        // The games, their plays or their descriptions may have changed.
        self.big.info = None;
        self.big.about_lines = None;
        let here = self.big_on() && self.screen == Screen::Home;
        if here && !self.big.built {
            self.sel = self.big_last_played().unwrap_or(0);
            self.big_moments_refresh();
        } else if let Some((item, in_front)) = was.filter(|_| here) {
            let from = if in_front { 0 } else { self.big.front };
            let at = self.items.iter().skip(from).position(|i| *i == item).map(|at| at + from).or_else(|| self.items.iter().position(|i| *i == item));
            if let Some(at) = at {
                self.sel = at;
            }
        } else if !here && self.big.built && self.screen == Screen::Home {
            self.sel = Item::first_row(&self.items);
        }
        self.big.built = here;
    }

    /// At the start, after the first list: on the game played last.
    pub(crate) fn big_open_on_last(&mut self) {
        if self.big_live() {
            self.sel = self.big_last_played().unwrap_or(0);
            self.prev_sel = self.sel;
        }
    }

    fn big_last_played(&self) -> Option<usize> {
        let last = self.recents.list.iter().find(|r| self.recent_visible(r))?;
        self.items.iter().position(|i| matches!(i, Item::Game(s, g) if self.systems.get(*s).and_then(|s| s.games.get(*g)).is_some_and(|g| g.path == last.path)))
    }

    /// A game didn't start: the notice stays as a page of its own until it is read.
    pub(crate) fn big_note_failure(&mut self, path: &Path, system: &str, name: &str) {
        if !self.big_on() {
            return;
        }
        if let Some(notice) = self.notice.take() {
            println!("easy: {name} didn't start: {}", notice.text());
            let file = path.file_name().map_or_else(PathBuf::new, PathBuf::from).to_string_lossy().into_owned();
            self.big.failure = Some((big_shelf::failure(name, system, notice.text()), file));
        }
    }

    /// Invalidates cached Big Shelf info lines after a game's patch choice changed.
    pub(crate) fn big_patch_changed(&mut self) {
        self.big.info = None;
        self.big.about_lines = None;
    }

    /// Reads which games have a usable moment, on a thread. Not on a device whose host owns the states (`frozen::available`).
    pub(crate) fn big_moments_refresh(&mut self) {
        if !self.big_on() || !pocket_ui::frozen::available() {
            return;
        }
        // Not before the launcher knows of the first frame: the list routes every game on the UI thread, and with a big
        // card (1432 games on an H700) that kept the screen black past the launcher's 45-second guard. Every way here
        // (the start's rebuild, a game ended before the first frame, the first frame's own refresh) waits for
        // `big_first_frame_noted`; a snapshot has no first frame and reads it at once.
        if !self.big.ready && !super::snapshot_requested() {
            self.big.moments_due = true;
            return;
        }
        let mut games = self.big_game_list();
        self.big.moments_read += 1;
        self.moment_reads.big_started();
        let (proxy, read, data_dir) = (self.proxy.clone(), self.big.moments_read, self.data_dir.clone());
        std::thread::spawn(move || {
            let choices = pocket_ui::softpatch::Choices::load(&data_dir);
            for g in &mut games {
                if g.emulator == "pocket-core" && pocket_ui::softpatch::is_patchable(&g.path, &[]) {
                    g.patches = choices.active_patches(&g.path);
                }
            }
            let _ = proxy.send_event(super::UserEvent::BigMoments(read, pocket_ui::frozen::moments_timed(&games)));
        });
    }

    /// The launcher has been told of the first frame (`rescue::note_first_frame`): Easy's moment list may be made now, once
    /// if a refresh waited for it.
    pub(crate) fn big_first_frame_noted(&mut self) {
        if self.big.ready {
            return;
        }
        self.big.ready = true;
        if std::mem::take(&mut self.big.moments_due) {
            self.big_moments_refresh();
        }
    }

    fn big_game_list(&self) -> Vec<pocket_ui::frozen::Game> {
        let (started, reads) = (Instant::now(), pocket_ui::library::source_reads());
        let host = Path::new(super::host_bin()).exists();
        let (states_ci, sources) = (std::cell::OnceCell::new(), std::cell::OnceCell::new());
        let mut games = Vec::new();
        for sys in self.systems.iter().filter(|s| !self.hidden.contains(&s.name)) {
            for g in &sys.games {
                let (emulator, core) = self.route(sys, Some(&g.path), host);
                // The moment of another game of this file name: a start won't continue it (`frozen_at_launch`), so no Resume.
                if self.shared_moment_not_own_with(&sys.name, &g.path, &emulator, &states_ci, &sources) {
                    continue;
                }
                let mark = self.recents.list.iter().find(|r| r.path == g.path).and_then(|r| r.frozen.clone());
                // Active patches are filled off the UI thread in `big_moments_refresh` via a single `Choices::load`.
                games.push(pocket_ui::frozen::Game { system: sys.own_id(&g.path).to_string(), path: g.path.clone(), emulator, core, mark, patches: Vec::new() });
            }
        }
        // On the start's way to its first frame: tests/big_shelf.rs holds it to a bound for a big card.
        println!(
            "easy: moment list of {} games made in {:.1} ms, {} source reads",
            games.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            pocket_ui::library::source_reads() - reads
        );
        games
    }

    pub(crate) fn big_moments_got(&mut self, read: u64, list: Vec<pocket_ui::frozen::Moment>) {
        if read == self.big.moments_read {
            self.big.moments = list.iter().map(|m| m.0.clone()).collect();
            self.moment_reads.big_got(list);
            self.request_redraw();
        }
    }

    pub(crate) fn big_has_moment(&self, item: Item) -> bool {
        let Item::Game(s, g) = item else { return false };
        self.systems.get(s).and_then(|s| s.games.get(g)).is_some_and(|g| self.big.moments.contains(&g.path))
    }

    /// Whether the Easy look's failure screen is currently open (B/Back dismisses it).
    pub(crate) fn big_failure_open(&self) -> bool {
        self.big.failure.is_some()
    }

    /// A button on the shelf. SELECT does nothing, START opens Settings as everywhere.
    pub(crate) fn big_press(&mut self, b: Button) {
        if b != Button::North {
            self.box_key.disarm();
        }
        // The failure's page: B goes back, A does the one thing that helps, and plays nothing.
        if let Some((failure, _)) = self.big.failure.as_ref() {
            let fix = failure.fix;
            // A warning that waited behind the failure (`warn`'s queue) comes up when its page closes.
            if (b == CANCEL || b == CONFIRM) && self.notice.is_none() && !self.notice_later.is_empty() {
                self.notice = Some(super::Notice::new(self.notice_later.remove(0)));
            }
            if b == CANCEL {
                self.big.failure = None;
            } else if b == CONFIRM {
                self.big.failure = None;
                match fix {
                    big_shelf::Fix::GameCheck => self.settings_page = self.open_game_check(),
                    big_shelf::Fix::AddGames => self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Games)),
                    big_shelf::Fix::Dismiss => {}
                }
            }
            return;
        }
        if matches!(b, Button::Left | Button::Right | Button::Up | Button::Down) || b == CONFIRM {
            self.big_open_told();
        }
        // X on a game waits for its release or its hold, R3 opens the box at once (`box_key`).
        if self.box_key_pressed(b) {
            return;
        }
        match b {
            Button::Left | Button::Right | Button::Up | Button::Down => {
                self.big_step(b, false);
            }
            b if b == CONFIRM => self.activate(),
            // The normal game card, as in the other looks (`show_card`); B comes back here.
            Button::North => self.open_details(),
            Button::West => self.toggle_favorite(),
            // SELECT: the search, on its release or after a hold (`select_key`; Easy has no game switcher).
            Button::Select => self.select_key.pressed(Button::Select, self.select_alone_now(), Instant::now()),
            // B does nothing here, as B on any other Home: Quick settings are HOME's (`quick::Sys`).
            _ => {}
        }
    }

    /// `held`: the key repeat, which doesn't go round at the ends.
    pub(crate) fn big_step(&mut self, b: Button, held: bool) {
        let (len, at) = (self.items.len(), self.sel);
        match b {
            Button::Left | Button::Right => {
                if let Some(to) = big_shelf::step(len, at, b == Button::Right, held) {
                    self.select(to);
                }
            }
            Button::Up | Button::Down if self.big_jumps() => {
                if let Some(to) = big_shelf::group_jump(&self.big.groups, at, b == Button::Down, held) {
                    self.select(to);
                }
            }
            _ => {}
        }
    }

    /// Up and Down go between systems when there is more than one; Pocket Media behind them is a place to go to as well.
    fn big_jumps(&self) -> bool {
        big_places(&self.big.groups, self.items.last() == Some(&Item::Media)) > 1
    }

    /// The top line: where you are, and the game's system. The favourites in front have no place; one game has none to say.
    pub(crate) fn big_title(&self) -> Option<String> {
        if self.big.failure.is_some() {
            return None;
        }
        let Item::Game(s, _) = *self.items.get(self.sel)? else { return None };
        let system = self.systems.get(s)?.fullname.clone();
        if self.sel < self.big.front {
            return Some(format!("Favourites  ·  {system}"));
        }
        if self.big.total < 2 {
            return Some(system);
        }
        let number = self.sel - self.big.front + 1;
        // In English: the painter translates the line part by part ("{t} · {t2}": "{n} of {m}", the system kept as a name) and
        // records what it made, so the snapshot check sees a translation. Translated here first, it was painted as an unknown
        // German line ("53 von 81  ·  PlayStation 2" in the de/es snapshots, 06.12.).
        Some(format!("{number} of {}  ·  {system}", self.big.total))
    }

    /// What stands under the name: "system · year · players", a line or two of what the game is, and how long and how
    /// lately it was played. Each line is left out when nothing is known for it. Made once per game (`Big::info`).
    fn big_info(&mut self, item: Item) -> Rc<Info> {
        let lang = pocket_ui::i18n::current();
        if let Some((_, _, info)) = self.big.info.as_ref().filter(|(at, l, _)| *at == item && *l == lang) {
            return info.clone();
        }
        let info = Rc::new(self.big_info_of(item));
        self.big.info = Some((item, lang, info.clone()));
        info
    }

    fn big_info_of(&mut self, item: Item) -> Info {
        if item == Item::Media {
            return Info { top: vec![super::app_media::LINE.into()], ..Info::default() };
        }
        let Item::Game(s, g) = item else { return Info::default() };
        let (system, path) = (self.systems[s].name.clone(), self.systems[s].games[g].path.clone());
        let data = self.game_info(&system, &path);
        let entry = self.gamelist.index.get(&system, &path).cloned();
        // Year and players: pocket-ui's own data first, then the player's EmulationStation gamelist.
        let year = data.as_ref().and_then(|i| i.year).or_else(|| entry.as_ref().map(|e| e.year).filter(|y| *y != 0));
        let players = data
            .as_ref()
            .and_then(pocket_ui::gamedb::players_text)
            .or_else(|| entry.as_ref().filter(|e| !e.players.is_empty()).map(|e| pocket_ui::gamelist::players_text(&e.players)))
        ;
        // English parts: the painter translates each as it is drawn (`big_paint`).
        let patch = self
            .can_softpatch(&system, &path)
            .then(|| pocket_ui::softpatch::active_entry(&self.data_dir, &path))
            .flatten()
            .map(|e| e.label);
        let top = [Some(super::system_label(&self.systems, &system)), year.map(|y| y.to_string()), players, patch].into_iter().flatten().collect::<Vec<_>>();
        // What the game is: the player's own description, else the sentence made of the facts (English only; in
        // another language the genre alone: as the tables say it, else Curator's word for its kind, which every
        // language has; "Action game" stood in English on the German Easy look).
        let about = entry.as_ref().map(|e| e.desc.trim().to_string()).filter(|d| !d.is_empty()).or_else(|| {
            let data = data.as_ref()?;
            let lang = pocket_ui::i18n::current();
            if lang == pocket_ui::i18n::Lang::En {
                pocket_ui::game_card::sentence(data)
            } else {
                let raw = data.genres.first()?;
                let genre = capitalised(raw.strip_suffix(" video game").unwrap_or(raw));
                if pocket_ui::i18n::tr_in(lang, &genre) != genre {
                    return Some(genre);
                }
                let vocab = pocket_ui::curatordb::vocabulary();
                let kind = vocab.genre_tags(raw).first().map(|&t| capitalised(&pocket_ui::i18n::tr_in(lang, &vocab.tag(t).label)));
                Some(kind.unwrap_or(genre))
            }
        });
        let played = self.recents.list.iter().find(|r| r.path == path).map(|r| {
            let time = (r.play_secs >= 60).then(|| pocket_ui::recents::duration(r.play_secs));
            let last = pocket_ui::recents::ago(r.last_played);
            [time.map(|t| format!("{} {t}", pocket_ui::i18n::tr("Played"))), Some(last)].into_iter().flatten().collect::<Vec<_>>().join("  ·  ")
        });
        Info { top, about, played }
    }


    pub(crate) fn big_animating(&self) -> bool {
        self.big_live() && self.running.is_none() && self.moved_at.elapsed() < Duration::from_millis(320)
    }

    /// On a case with a saved moment: the word on the case itself, as big as the name's neighbours, across its lower edge.
    fn big_paint_resume_mark(&mut self, c: &mut Canvas, colours: Colours) {
        let Some((front, fx, fy)) = self.cabinet.shelf_lit.clone() else { return };
        let u = c.h as f32 / 1080.0;
        let px = (50.0 * u).round() as u32;
        let word = "Continue";
        let w = self.text.width(Face::Title, px, word);
        let (pad, h) = ((30.0 * u) as i32, (78.0 * u) as i32);
        let (x, y) = (fx + (front.w - w) / 2 - pad, fy + front.h - h * 3 / 4);
        pocket_ui::retro::pill(c, x, y, w + 2 * pad, h, h / 2, colours.accent);
        self.text.draw(c, Face::Title, px, x + pad, y + h / 2 + px as i32 * 34 / 100, colours.on_accent, word);
    }

    /// A game that didn't start, until it is read: what happened, the file under it, and Back.
    fn big_paint_failure(&mut self, c: &mut Canvas, colours: Colours, failure: &big_shelf::Failure, file: &str) {
        let u = c.h as f32 / 1080.0;
        super::app_rescue::paint_plaster(c, colours, 70.0);
        let (big, small) = ((76.0 * u).round() as u32, (44.0 * u).round() as u32);
        let width = c.w - (120.0 * u) as i32;
        let mut y = c.h * 44 / 100;
        for l in self.text.wrap_at_most(Face::Title, big, "This game didn't start", width, 2) {
            let w = self.text.width(Face::Title, big, &l);
            self.text.draw(c, Face::Title, big, (c.w - w) / 2, y, colours.ink, &l);
            y += (big as f32 * 1.15) as i32;
        }
        y += (10.0 * u) as i32;
        for l in self.text.wrap_at_most(Face::Body, small, &failure.says, width, 4) {
            let w = self.text.width(Face::Body, small, &l);
            self.text.draw(c, Face::Body, small, (c.w - w) / 2, y, colours.ink, &l);
            y += (small as f32 * 1.3) as i32;
        }
        y += (14.0 * u) as i32;
        // What was tried, small.
        let tiny = (34.0 * u).round() as u32;
        let file = self.text.fit(Face::Body, tiny, file, width);
        let w = self.text.width(Face::Body, tiny, &file);
        self.text.draw(c, Face::Body, tiny, (c.w - w) / 2, y, pal().dust, &file);
        y += (tiny as f32 * 1.3) as i32;
        for l in failure.detail.as_ref().map_or_else(Vec::new, |d| self.text.wrap_at_most(Face::Body, tiny, d, width, 2)) {
            let w = self.text.width(Face::Body, tiny, &l);
            self.text.draw(c, Face::Body, tiny, (c.w - w) / 2, y, pal().dust, &l);
            y += (tiny as f32 * 1.3) as i32;
        }
        match failure.fix {
            big_shelf::Fix::GameCheck => self.paint_hint_row(c, &[("A", "Game check"), ("B", "Back")]),
            big_shelf::Fix::AddGames => self.paint_hint_row(c, &[("A", "Add games"), ("B", "Back")]),
            big_shelf::Fix::Dismiss => self.paint_hint_row(c, &[("A", "Close")]),
        }
    }

    /// The shelf: the case and the name as a child has them, the picture larger. The rest of the screen is `paint_home`'s.
    pub(crate) fn big_paint(&mut self, c: &mut Canvas) {
        let colours = colours();
        if let Some((failure, file)) = self.big.failure.clone() {
            self.cabinet.shelf_lit = None;
            return self.big_paint_failure(c, colours, &failure, &file);
        }
        self.cabinet.shelf_lit = None;
        let item = self.items[self.sel.min(self.items.len() - 1)];
        // Calmer than a child's shelf: the case, the name and the lines a little smaller, with more air between them.
        let (top, room) = case_room(c.w, c.h);
        let (top, room) = below_top_line(c.h, top, room);
        let below = self.kids_case_row(c, colours, top, room);
        if self.launch_at.is_some() {
            return;
        }
        let (end, star_at, baseline) = self.kids_shelf_name_at(c, item, below, colours, NAME_SCALE, 2);
        let u = c.h as f32 / 1080.0;
        if self.is_favorite(item) {
            App::paint_name_star(c, end, star_at, (50.0 * u) as u32);
        }
        // Under the name, calm and short: system · year · players, a line or two of what the game is, time and last
        // played. A line without data is left out, with no gap.
        let info = self.big_info(item);
        let wide = c.w - (80.0 * u) as i32;
        let mut line = baseline;
        // The lowest baseline a line may have: clear of the hint bar, which keeps its size on a small screen. A line that
        // would not fit is left out, the last ones first, like a part of the top line.
        let limit = pocket_ui::kit::hint_bar_top(c.h) - 16;
        // A line's step grows by as much as its type does (`type_scale::grow`: Large, and the Brick's millimetres on a
        // denser screen, `type_scale::density_for`); the gaps stay. Fixed steps ran the square's Large lines into each other.
        let step = |design: f32, px: u32| (design * u) as i32 + pocket_ui::type_scale::grow(px);
        if !info.top.is_empty() {
            let px = (30.0 * u).round() as u32;
            let sep = "  ·  ";
            // Each part is painted (and so translated) on its own; the last parts go first where there is no room.
            let mut parts: Vec<&str> = info.top.iter().map(String::as_str).collect();
            let sepw = self.text.width(Face::Body, px, sep);
            let total = |text: &mut pocket_ui::text::Text, parts: &[&str]| parts.iter().map(|p| text.width(Face::Body, px, p)).sum::<i32>() + sepw * (parts.len() as i32 - 1).max(0);
            while parts.len() > 1 && total(&mut self.text, &parts) > wide {
                parts.pop();
            }
            let mut x = (c.w - total(&mut self.text, &parts)) / 2;
            line += step(50.0, px);
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    x += self.text.draw(c, Face::Body, px, x, line, pal().dust, sep);
                }
                x += self.text.draw(c, Face::Body, px, x, line, pal().dust, part);
            }
        }
        if let Some(about) = info.about.as_deref() {
            let px = (28.0 * u).round() as u32;
            let room = ((c.w as f32 * 0.72) as i32).min(wide);
            // Under the top line the larger of the two types sets the step.
            let mut next = if info.top.is_empty() { step(40.0, px) } else { step(40.0, px.max((30.0 * u).round() as u32)) };
            let lang = pocket_ui::i18n::current();
            let eff_px = pocket_ui::type_scale::px(px);
            let style = pocket_ui::font_style::get();
            let letters = pocket_ui::font_style::retro_letters();
            let lines = match self.big.about_lines.as_ref().filter(|(it, l, p, r, st, lt, _)| {
                *it == item && *l == lang && *p == eff_px && *r == room && *st == style && *lt == letters
            }) {
                Some((_, _, _, _, _, _, lines)) => lines.clone(),
                None => {
                    let lines: Rc<[String]> = self.big_about_lines(about, px, room).into();
                    self.big.about_lines = Some((item, lang, eff_px, room, style, letters, lines.clone()));
                    lines
                }
            };
            for l in lines.iter() {
                let w = self.text.width(Face::Body, px, l);
                if line + next > limit {
                    break;
                }
                line += next;
                next = step(40.0, px);
                self.text.draw(c, Face::Body, px, (c.w - w) / 2, line, pal().chalk, l);
            }
        }
        let px28 = (28.0 * u).round() as u32;
        if let Some(played) = info.played.as_deref().filter(|_| line + step(44.0, px28) <= limit) {
            let px = px28;
            let played = self.text.fit(Face::Body, px, played, wide);
            let w = self.text.width(Face::Body, px, &played);
            line += step(44.0, px);
            self.text.draw(c, Face::Body, px, (c.w - w) / 2, line, pal().dust, &played);
        }
        let moment = self.big_has_moment(item);
        if moment {
            self.big_paint_resume_mark(c, colours);
        }
        // The first open case ever on screen says what open means, once (`big_open_told`).
        let px30 = (30.0 * u).round() as u32;
        self.big.open_hint_up = moment && !self.big.open_case_told && line + step(56.0, px30) <= limit;
        if self.big.open_hint_up {
            let px = px30;
            let said = self.text.fit(Face::Body, px, "Open means your moment is waiting", c.w - (80.0 * u) as i32);
            let w = self.text.width(Face::Body, px, &said);
            self.text.draw(c, Face::Body, px, (c.w - w) / 2, line + step(56.0, px), pal().chalk, &said);
        }
        let word = match item {
            Item::Media => "Open",
            _ if moment => "Continue",
            _ => "Play",
        };
        // Easy shows four hints: what plays, SELECT Search, the quick settings and Settings, its way out (`kit::EASY_LEAD`).
        // Details, Favourite and the jump between systems are in the tour and the manual (`kit::at_most`); a TV remote's
        // sheet still offers them all.
        let mut hints = vec![("A", word), (pocket_ui::shelf::quick_settings_key(), "Quick settings")];
        if matches!(item, Item::Game(..)) {
            hints.extend([("X", "Details"), ("Y", "Favourite")]);
        }
        if self.search_works() {
            hints.push(("SELECT", "Search"));
        }
        hints.push(("START", "Settings"));
        if self.big_jumps() {
            hints.push(("Up/Down", "Systems"));
        }
        let _three = pocket_ui::kit::at_most(pocket_ui::kit::EASY_HINTS);
        let _lead = pocket_ui::kit::lead_ranks(pocket_ui::kit::EASY_LEAD);
        self.paint_game_hints(c, &hints);
    }

    /// A description in at most two lines, cut after a whole sentence where one fits; a longer first sentence ends in "…".
    fn big_about_lines(&mut self, about: &str, px: u32, room: i32) -> Vec<String> {
        let mut kept = String::new();
        for sentence in about.split_inclusive(['.', '!', '?']) {
            let tried = format!("{kept}{sentence}");
            if self.text.wrap(Face::Body, px, tried.trim(), room).len() > 2 {
                break;
            }
            kept = tried;
        }
        let kept = kept.trim();
        if kept.is_empty() {
            self.text.wrap_at_most(Face::Body, px, about.trim(), room, 2)
        } else {
            self.text.wrap_prose(Face::Body, px, kept, room)
        }
    }

    /// The line about an open case has been on screen and the player went on (a step, or A): it never comes again.
    pub(crate) fn big_open_told(&mut self) {
        if std::mem::take(&mut self.big.open_hint_up) {
            self.big.open_case_told = true;
            self.save_settings();
        }
    }

    // ---- snapshots ----------------------------------------------------------------------------------------------

    /// "big-shelf[:<game>]", "big-twin", "big-back", "big-thread", "big-jump", "big-failed", "big-frozen", "big-details", "big-insert[:<ms>]", "big-pause[:stop|more|more-open|saving|forgets|retroarch|port|port-asked]": the Big
    /// shelf whatever the settings say; the covers are read before the picture. Says how much is on it on stdout.
    pub(crate) fn big_snapshot(&mut self, state: &str, background: Option<pocket_ui::image::Image>, w: u32, h: u32) -> bool {
        let Some(rest) = state.strip_prefix("big-") else { return false };
        let mut parts = rest.split(':');
        let (what, arg) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        self.theme = Theme::Big;
        self.screen = Screen::Home;
        self.cabinet.inline = true;
        let t0 = Instant::now();
        self.rebuild();
        println!("big-shelf games={} groups={} rebuild_us={}", self.items.len(), self.big.groups.len(), t0.elapsed().as_micros());
        // Without a number: where the look opens.
        if let Ok(at) = arg.parse::<usize>() {
            self.sel = at.min(self.items.len().saturating_sub(1));
        } else if !arg.is_empty() && what == "shelf" {
            if let Some(at) = self.items.clone().iter().position(|item| self.item_rom(*item).is_some_and(|(_, path)| path.file_name().is_some_and(|name| name == arg))) {
                self.sel = at;
            }
        }
        self.prev_sel = self.sel;
        self.moved_at = Instant::now() - Duration::from_secs(5);
        match what {
            "shelf" => {}
            // Two games of one file name: what the Resume list leaves out, the note as a RetroArch start shows it, and the
            // size of the pill pocket-core shows it in on this panel.
            "twin" => {
                println!("big-twin candidates={}", self.big_game_list().len());
                self.notice = Some(super::Notice::new(pocket_ui::frozen::SHARED));
                let _fixed = pocket_ui::type_scale::fixed();
                let (pw, ph, _) = pocket_ui::overlay::paint_pill_on(&mut self.text, pocket_ui::frozen::SHARED, super::snapshot_panel_dims().0);
                println!("big-twin pill={pw}x{ph}");
            }
            // The page's transition just begun, as B back from the card: says the colour it fades from.
            "back" => println!("big-back bg={:06x} neighbour-side={:06x}", page_colour(), {
                let mut buf = vec![0u32; (w * h) as usize];
                let mut c = Canvas::new(&mut buf, w, h);
                self.big_paint(&mut c);
                buf[(h / 2 * w + w - 2) as usize] & 0xffffff
            }),
            "details" => {
                self.open_details();
                if let Some(open) = self.card.as_mut() {
                    match arg {
                        "description" => {
                            open.card.press(Button::Down);
                            open.card.press(Button::East);
                            open.card.press(Button::East);
                        }
                        "record" => {
                            open.card.press(Button::Down);
                            open.card.press(Button::East);
                            open.card.press(Button::Down);
                            open.card.press(Button::East);
                        }
                        _ => {}
                    }
                }
            }
            // The covers come from the thread, as on a device: paints as the paint loop does until they stop coming.
            "thread" => {
                self.cabinet.inline = false;
                let mut buf = vec![0u32; (w * h) as usize];
                let mut c = Canvas::new(&mut buf, w, h);
                let mut frames = 0;
                loop {
                    self.big_paint(&mut c);
                    frames += 1;
                    if self.cabinet.pending == 0 || frames > 300 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let ready = self.items.get(self.sel).copied().is_some_and(|item| self.kids_cover_ready(item));
                println!("big-cover ready={ready} frames={frames}");
            }
            "failed" => {
                let name = self.case_title(self.items.get(self.sel).copied().unwrap_or(Item::Search));
                let (system, notice) = match parts.next() {
                    Some("bios") => ("psx", pocket_ui::fallback::not_started_notice_on("psx", &name, Some("PlayStation needs a BIOS file in roms/bios: scph5501.bin"))),
                    Some("core") => ("gba", pocket_ui::fallback::core_missing_notice(&name)),
                    Some("port") => ("ports", pocket_ui::fallback::port_not_started_notice(&name)),
                    _ => ("psx", pocket_ui::fallback::not_started_notice_on("psx", &name, None)),
                };
                self.notice = Some(super::Notice::new(notice));
                self.big_note_failure(Path::new("/roms/Some Game (USA).chd"), system, &name);
            }
            // A game with a moment to go back to (the list is read on a thread on a device).
            "frozen" => {
                let path = self.items.get(self.sel).and_then(|i| self.item_rom(*i)).map(|(_, p)| p);
                self.big.moments = path.into_iter().collect();
            }
            "jump" => {
                self.big_step(Button::Down, false);
                self.moved_at = Instant::now() - Duration::from_secs(5);
            }
            "insert" => {
                let mut buf = vec![0u32; (w * h) as usize];
                let mut c = Canvas::new(&mut buf, w, h);
                self.big_paint(&mut c);
                self.launch_animation_snapshot(Duration::from_millis(arg.parse().unwrap_or(900)));
            }
            "pause" => {
                let Some(Item::Game(s, g)) = self.items.first().copied() else { return false };
                let (system, name, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
                let emulator = match arg {
                    "retroarch" => "retroarch",
                    "port" | "port-asked" => "ports",
                    _ => "pocket-core",
                };
                self.running = Some(super::Running { system, name, path, emulator: emulator.into(), core: String::new(), started: Instant::now(), pgid: None, options: Default::default(), started_with: Default::default(), quit_keys: Default::default() });
                self.open_menu();
                if let Some(m) = self.menu.as_mut() {
                    m.frame = background;
                    m.quitting = arg == "saving";
                    m.without_saving = m.without_saving || arg == "forgets";
                }
                self.big.asked = arg == "port-asked";
                self.kids.stop_selected = arg == "stop" || arg == "port-asked";
                self.big.more_selected = arg == "more";
                self.big.more_open = arg == "more-open";
            }
            _ => return false,
        }
        true
    }
}

/// The case row starts under the top line, on every screen and in every text size: 7 % of 960 or 768 lines (640x480
/// and the Brick's 1024x768) was above the top line's baseline, and a long place ran into the cover. The case keeps its
/// size and the row moves down, the name and the lines under it with it: there is room above the hints. (Its bottom
/// stayed from 17.11. to 0.6, and the Brick's case lost 39 of its 276 lines.)
fn below_top_line(h: i32, top: f32, room: (f32, f32)) -> (f32, (f32, f32)) {
    let least = (super::app_status_corner::top_line_bottom(h) + TOP_LINE_GAP) as f32 + 0.5;
    if h as f32 * top >= least {
        return (top, room);
    }
    (least / h as f32, room)
}

/// Air between the top line's type and the case.
const TOP_LINE_GAP: i32 = 12;

/// Pure predicate for `App::big_live`: Big-look shelf rendering and input are suppressed whenever Home is
/// showing the empty-library starter screen.
pub(crate) fn big_live_state(big_on: bool, screen: Screen, items_empty: bool, showing_starter: bool) -> bool {
    big_on && screen == Screen::Home && !items_empty && !showing_starter
}

/// How many places Up and Down can go to: the systems, and Pocket Media behind them. The favourites in front are no
/// place of their own.
fn big_places(groups: &[big_shelf::Group], media: bool) -> usize {
    groups.iter().filter(|g| g.system.is_some()).count() + media as usize
}

/// Only a game that saves nothing but in the game asks before it quits.
fn asks_before_quit(saves: pocket_ui::pause_saves::Saves) -> bool {
    matches!(saves, pocket_ui::pause_saves::Saves::InGame(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::pause_saves::Saves;

    #[test]
    fn the_pause_screens_three_rows_end_above_the_line_and_the_hint() {
        // In a 1080-high screen: the line (two lines of type) starts about 135 + 2 * 55 above the bottom.
        let last_row_ends = PAUSE_TOP + 3.0 * PAUSE_ROW + 2.0 * PAUSE_GAP;
        assert!(last_row_ends < 1080.0 - 135.0 - 2.0 * 55.0 - 20.0, "{last_row_ends}");
        assert!(PAUSE_ROW > 120.0 && PAUSE_GAP >= 20.0, "rows a thumb can hit, with air between");
        // Smaller than a child's two buttons (210 high, 40 apart), as the shelf's case is smaller than the child's.
        assert!(PAUSE_ROW < 210.0 && SHELF_ROOM.0 < 0.64 && SHELF_ROOM.1 < 0.61 && NAME_SCALE < 1.0);
    }

    #[test]
    fn the_case_row_starts_under_the_top_line_and_keeps_its_size() {
        for (w, h) in [(640, 480), (960, 544), (1280, 720), (1024, 768), (1280, 960), (1440, 960), (1920, 1080), (1440, 1440)] {
            let least = super::super::app_status_corner::top_line_bottom(h) + TOP_LINE_GAP;
            let (top, room) = case_room(w, h);
            let (t, r) = below_top_line(h, top, room);
            // As `kids_case_row` places it.
            assert!((h as f32 * t) as i32 >= least, "{h}: {t}");
            assert_eq!(r, room, "{h}: the case keeps its size");
        }
    }

    #[test]
    fn pocket_media_is_one_more_place_behind_the_systems() {
        let mut groups = vec![big_shelf::Group { start: 0, system: None }, big_shelf::Group { start: 2, system: Some(0) }];
        assert_eq!(big_places(&groups, false), 1, "the favourites are none of their own");
        groups.push(big_shelf::Group { start: 9, system: None });
        assert_eq!(big_places(&groups, true), 2);
        assert_eq!(big_shelf::group_jump(&groups, 4, true, false), Some(9), "Down from the games goes to Pocket Media");
        assert_eq!(big_shelf::group_jump(&groups, 9, false, false), Some(2), "and Up back to the system");
    }

    #[test]
    fn only_a_game_that_saves_in_the_game_asks_before_quitting() {
        assert!(asks_before_quit(Saves::InGame("This emulator keeps its own saves.")));
        assert!(!asks_before_quit(Saves::Slots), "Continue where I quit off: no extra press");
        assert!(!asks_before_quit(Saves::One));
    }
}
