//! The App's side of the starter pack (`pocket_ui::starter`, docs/STARTER-PACK.md): Settings → Games → Box art & downloads → Starter pack,
//! and the calm hint on Home while the card has no games at all ("Get the starter pack", A).
//!
//! The page lists the pack's games, each with its size or "On your card"; A downloads one, or "Get all". A download
//! runs on a thread of its own (the Store's curl, the SHA-256 checked before anything is placed) and reports back as
//! `UserEvent::Starter`; B cancels and checkpoints the download. When a game has been added the library is read again
//! (`library_rescan`, `app_library.rs`), so the games appear on the shelf by themselves. Everything that touches the
//! card (finding the folders, what is there already, free space) happens on that thread, never on the UI's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::pad::Button;
use pocket_ui::starter::{self, Failure, Game, Outcome};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

enum Marker { None, Text(String) }
fn row_h() -> i32 { pocket_ui::type_scale::row(66, 36) }
use crate::{App, Screen, SettingsPage, UserEvent, CANCEL, CONFIRM, EMPTY_ART_TOP, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// What Home says (here and as the note) when the whole system list can't be read.
pub(crate) const SYSTEM_LIST_LINE: &str = "Your system list can't be read; using defaults. See Settings › Games › Game check.";

/// The name of the Settings row.
pub(crate) const SETTINGS_NAME: &str = "Starter pack";

#[derive(Debug)]
pub enum Event {
    /// The folders of the pack's systems, and which games are in them already.
    Scanned { folders: BTreeMap<String, PathBuf>, there: BTreeMap<String, bool> },
    /// The thread began on this game.
    Started(String),
    /// Bytes of the download so far.
    Progress(u64),
    /// One game is done, or why not.
    Done { id: String, result: Result<Outcome, Failure> },
    /// The whole job ended (all done, or stopped at the first thing that needs the player).
    Finished,
}

/// A running job: which game it is on, how far, and how many there are.
struct Busy {
    id: String,
    title: String,
    position: usize,
    count: usize,
    total: u64,
    done: u64,
    /// For `update::busy_blocks_sleep`: a stuck job stops keeping the Pocket awake after a while.
    since: Instant,
}

impl Drop for StarterUi {
    fn drop(&mut self) { self.cancel.cancel(); }
}

#[derive(Default)]
pub(crate) struct StarterUi {
    /// The folder of each system the pack has games for and the shelf knows (`es_systems.cfg`).
    folders: BTreeMap<String, PathBuf>,
    /// Game id -> whether its file is in the folder.
    there: BTreeMap<String, bool>,
    scanned: bool,
    sel: usize,
    busy: Option<Busy>,
    cancel: pocket_ui::update::Cancel,
    /// What the last job said: text, and whether it is a problem.
    message: Option<(String, bool)>,
    /// Opened from Home's hint: B goes back to Home, not to Settings.
    from_home: bool,
    pub(crate) from_extras: bool,
    /// Games added by the job that runs or ran last.
    added: usize,
    /// `--snapshot starter-home:wifi-off`: Home as it is on a handheld that is not online (the mock always is).
    demo_offline: Option<bool>,
    /// B on Home's hint: the player looks around the empty shelf. Only this run; the hint is back on the next start while the
    /// card has no games, and gone for good when games appear (`rebuild`).
    pub(crate) looking_around: bool,
}

/// A row of the page.
#[derive(Clone, Copy)]
enum Row {
    All,
    Game(&'static Game),
}

impl Busy {
    /// "39 %", or "…" while the size is not known.
    fn percent(&self) -> String {
        (self.done.min(self.total) * 100).checked_div(self.total).map_or("…".to_string(), |p| format!("{p}%"))
    }
}

impl StarterUi {
    pub(crate) fn busy_since(&self) -> Option<Instant> {
        self.busy.as_ref().map(|b| b.since)
    }

    /// What changes when the page moves, for the UI sounds.
    pub(crate) fn mark(&self) -> (usize, bool) {
        (self.sel, self.busy.is_some())
    }

    /// The games the page offers: all of them until the folders are known, then those whose system the shelf has.
    fn games(&self) -> Vec<&'static Game> {
        starter::games().iter().filter(|g| !self.scanned || self.folders.contains_key(&g.system)).collect()
    }

    fn rows(&self) -> Vec<Row> {
        std::iter::once(Row::All).chain(self.games().into_iter().map(Row::Game)).collect()
    }

    fn is_there(&self, g: &Game) -> bool {
        self.there.get(&g.id).copied().unwrap_or(false)
    }

    fn missing(&self) -> Vec<&'static Game> {
        self.games().into_iter().filter(|g| !self.is_there(g)).collect()
    }

    /// "Getting Tobu Tobu Girl (2 of 5), 25 %" while a job runs.
    fn busy_text(&self) -> Option<String> {
        let b = self.busy.as_ref()?;
        let pct = b.percent();
        Some(if b.count > 1 { format!("Getting {} ({} of {}), {}", b.title, b.position, b.count, pct) } else { format!("Getting {}, {}", b.title, pct) })
    }
}

/// What a job that added `n` games says at its end.
fn added_text(n: usize, kids: bool) -> String {
    match (n, kids) {
        (1, false) => "Added 1 game. B shows your shelf.".to_string(),
        (_, false) => format!("Added {n} games. B shows your shelf."),
        // Kids Mode's picker waits behind this page: B goes back to it, not to a shelf.
        (1, true) => "Added 1 game. B goes back to pick games.".to_string(),
        (_, true) => format!("Added {n} games. B goes back to pick games."),
    }
}

fn short_system(id: &str) -> &'static str {
    match id {
        "gb" => "Game Boy",
        "gbc" => "Game Boy Color",
        "gba" => "GBA",
        "nes" => "NES",
        "snes" => "SNES",
        "megadrive" => "Mega Drive",
        _ => "",
    }
}

impl App {
    fn starter_row(&mut self, c: &mut Canvas, y: i32, label: &str, selected: bool, marker: Marker) {
        let (pad, right, row, font) = (NU_PAD, c.w - NU_PAD, row_h(), 36);
        let base = y + row / 2 + pocket_ui::type_scale::mid(font);
        let label = self.text.fit(Face::Body, font, label, right - pad - 2 * NU_BTN_PAD - 300);
        if selected {
            pocket_ui::kit::selection(c, pad, y, right - pad, row);
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, &label);
        } else {
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, &label);
        }
        let quiet = if selected { pal().label_dust } else { pal().dust };
        match marker {
            Marker::None => {}
            Marker::Text(t) => self.text.draw_right(c, Face::Body, NU_SMALL, right - NU_BTN_PAD, base - 2, quiet, &t),
        }
    }

    /// Whether Home shows the starter pack's hint: the card has no games at all (and the list could be read).
    pub(crate) fn starter_home(&self) -> bool {
        self.screen == Screen::Home && self.load_error.is_none() && self.systems.is_empty() && !starter::games().is_empty() && !self.starter.looking_around
    }

    /// Home on a card with no games after B on the hint: the shelf in the chosen look, empty on purpose, with a line saying so.
    pub(crate) fn empty_home_around(&self) -> bool {
        self.screen == Screen::Home && self.load_error.is_none() && self.systems.is_empty() && !starter::games().is_empty() && self.starter.looking_around
    }

    /// Whether Home's one button is "Connect to Wi-Fi": the games come over the internet and this handheld has a Wi-Fi
    /// chip and no network. Without a chip the pack's page says what is missing.
    pub(crate) fn starter_home_offline(&self) -> bool {
        let chip = pocket_ui::device::current().has_wifi();
        // A snapshot's made-up "offline" too: a handheld without a chip has no Wi-Fi to connect to.
        self.starter.demo_offline.map_or_else(|| chip && pocket_ui::wifi::ip().is_none(), |d| d && chip)
    }

    /// Settings → Games → Box art & downloads → Starter pack (`from_home`: opened by A on Home's hint).
    pub(crate) fn open_starter(&mut self, from_home: bool) -> Option<SettingsPage> {
        self.starter.from_home = from_home;
        self.starter.from_extras = false;
        self.starter.sel = 0;
        if self.starter.busy.is_none() {
            self.starter.message = None;
        }
        self.starter_scan();
        Some(SettingsPage::Starter)
    }

    /// Reads, on a thread, where each system's games live and which of the pack's are there.
    fn starter_scan(&mut self) {
        let (proxy, es) = (self.proxy.clone(), self.es_systems.clone());
        let _ = std::thread::Builder::new().name("starter-scan".into()).spawn(move || {
            let known = pocket_ui::library::all_systems(&es);
            let mut folders = BTreeMap::new();
            for g in starter::games() {
                let path = match &known {
                    Ok(list) => list.iter().find(|s| s.id == g.system).map(|s| s.path.clone()),
                    // No es_systems.cfg to read (a computer): the places ROCKNIX uses.
                    Err(_) => Some(PathBuf::from("/storage/roms").join(&g.system)),
                };
                if let Some(path) = path {
                    folders.insert(g.system.clone(), path);
                }
            }
            let there = starter::scan(&folders);
            let _ = proxy.send_event(UserEvent::Starter(Event::Scanned { folders, there }));
        });
    }

    /// Starts adding `games` on a thread. One job at a time.
    fn starter_start(&mut self, games: Vec<&'static Game>) {
        if self.starter.busy.is_some() || games.is_empty() {
            return;
        }
        if pocket_ui::device::darkos_port() {
            self.starter.message = Some((starter::NOT_IN_DARKOS.into(), true));
            return;
        }
        let count = games.len();
        self.starter.added = 0;
        self.starter.message = None;
        self.starter.cancel = Default::default();
        let cancel = self.starter.cancel.clone();
        self.starter.busy = Some(Busy { id: games[0].id.clone(), title: games[0].title.clone(), position: 1, count, total: games[0].file.size, done: 0, since: Instant::now() });
        let (proxy, folders, work) = (self.proxy.clone(), self.starter.folders.clone(), self.data_dir.join("starter"));
        let _ = std::thread::Builder::new().name("starter".into()).spawn(move || {
            let send = |e| {
                let _ = proxy.send_event(UserEvent::Starter(e));
            };
            let Some(_optional) = pocket_ui::optional_data::lock(&cancel) else { send(Event::Finished); return };
            if pocket_ui::covers::game_on() { send(Event::Finished); return; }
            // A cheap "is there a network at all" first (a process, up to a second: here, not on the UI's thread).
            let online = pocket_ui::wifi::ip_now().is_some();
            for g in games {
                if cancel.is_cancelled() || pocket_ui::covers::game_on() { break; }
                send(Event::Started(g.id.clone()));
                let Some(dest) = folders.get(&g.system) else { continue };
                let env = starter::Env { dest_dir: dest, work_dir: &work, free_dest: starter::free_bytes(dest), free_work: starter::free_bytes(&work), online };
                let result = starter::install_cancellable(g, &env, &cancel, &|n| {
                    if pocket_ui::covers::game_on() { cancel.cancel(); }
                    send(Event::Progress(n));
                });
                if cancel.is_cancelled() { break; }
                // Without a network, or without room, the next game would meet the same wall.
                let stop = matches!(result, Err(Failure::Offline | Failure::NoSpace { .. }));
                send(Event::Done { id: g.id.clone(), result });
                if stop {
                    break;
                }
            }
            send(Event::Finished);
        });
    }

    pub(crate) fn starter_event(&mut self, e: Event) {
        match e {
            Event::Scanned { folders, there } => {
                self.starter.folders = folders;
                self.starter.there = there;
                self.starter.scanned = true;
                self.starter.sel = self.starter.sel.min(self.starter.rows().len().saturating_sub(1));
            }
            Event::Started(id) => {
                if let (Some(b), Some(g)) = (self.starter.busy.as_mut(), starter::games().iter().find(|g| g.id == id)) {
                    if b.id != id {
                        b.position += 1;
                    }
                    b.id = id;
                    b.title = g.title.clone();
                    b.total = g.file.size;
                    b.done = 0;
                }
            }
            Event::Progress(n) => {
                if let Some(b) = self.starter.busy.as_mut() {
                    b.done = n;
                }
            }
            Event::Done { id, result } => {
                let title = starter::games().iter().find(|g| g.id == id).map_or(id.clone(), |g| g.title.clone());
                match result {
                    Ok(Outcome::Added(path)) => {
                        println!("starter pack: added {} ({})", title, path.display());
                        self.starter.there.insert(id, true);
                        self.starter.added += 1;
                        self.starter.message = Some((format!("{title} added."), false));
                        // The shelf reads the folders again and shows it.
                        self.starter_library_changed();
                    }
                    Ok(Outcome::AlreadyThere(_)) => {
                        self.starter.there.insert(id, true);
                        self.starter.message = Some((format!("{title} is already here. Nothing was changed."), false));
                    }
                    Err(f) => {
                        println!("starter pack: {title}: {f:?}");
                        self.starter.message = Some((f.message(), true));
                    }
                }
            }
            Event::Finished => {
                self.starter.busy = None;
                let added = self.starter.added;
                if added > 0 && !self.starter.message.as_ref().is_some_and(|m| m.1) {
                    self.starter.message = Some((added_text(added, self.kids_adding()), false));
                }
                if added > 0 {
                    // Once more, in case the first read was still running when the last game arrived.
                    self.starter_library_changed();
                }
            }
        }
    }

    /// Games arrived: read the folders again (on a thread); the list that comes back is swapped in at the next moment
    /// nothing on screen holds a game by its place (`library_apply_pending`), which is when the page is left.
    fn starter_library_changed(&mut self) {
        self.game_check_no_offer();
        if pocket_ui::library_cache::enabled() {
            self.library_rescan("starter pack");
        } else if let Ok(systems) = pocket_ui::library::load_shown(&self.es_systems, &self.data_dir) {
            self.library_replace_systems(systems);
            self.rebuild();
        }
    }

    pub(crate) fn starter_input(&mut self, b: Button) -> Option<SettingsPage> {
        let rows = self.starter.rows();
        let n = rows.len();
        // Moving puts away what the last job said (a running job keeps its line).
        if matches!(b, Button::Up | Button::Down | Button::L1 | Button::R1) && self.starter.busy.is_none() {
            self.starter.message = None;
        }
        match b {
            Button::Up if n > 0 => self.starter.sel = (self.starter.sel + n - 1) % n,
            Button::Down if n > 0 => self.starter.sel = (self.starter.sel + 1) % n,
            Button::L1 => self.starter.sel = self.starter.sel.saturating_sub(5),
            Button::R1 if n > 0 => self.starter.sel = (self.starter.sel + 5).min(n - 1),
            b if b == CANCEL => {
                self.starter.cancel.cancel();
                if self.starter.from_extras {
                    self.setup = Some(self.new_extras_setup().only(pocket_ui::setup::Only::Extras).at_starter());
                    return Some(SettingsPage::List(crate::settings_row(crate::EXTRAS_ROW)));
                }
                return if self.starter.from_home { None } else { Some(SettingsPage::List(crate::settings_row(crate::EXTRAS_ROW))) };
            }
            b if b == CONFIRM && self.starter.busy.is_none() && self.starter.scanned => match rows.get(self.starter.sel).copied() {
                Some(Row::All) => {
                    let missing = self.starter.missing();
                    if missing.is_empty() {
                        self.starter.message = Some(("Every game in the pack is already here.".into(), false));
                    } else {
                        self.starter_start(missing);
                    }
                }
                Some(Row::Game(g)) if self.starter.is_there(g) => {
                    self.starter.message = Some((format!("{} is already here.", g.title), false));
                }
                Some(Row::Game(g)) => self.starter_start(vec![g]),
                None => {}
            },
            _ => {}
        }
        Some(SettingsPage::Starter)
    }

    /// Buttons on Home's hint (the card has no games): A the starter pack, X Add games, B look around. On the empty shelf
    /// after B (`empty_home_around`), A brings the hint back.
    pub(crate) fn starter_home_press(&mut self, b: Button) -> bool {
        if self.settings_page.is_some() || self.setup.is_some() {
            return false;
        }
        if self.empty_home_around() {
            if b == CONFIRM {
                self.starter.looking_around = false;
                self.rebuild();
                return true;
            }
            return false;
        }
        if !self.starter_home() {
            return false;
        }
        // The dArkOS port: A is Add games (dArkOS's folders); no starter pack, no looking around (`DARKOS_OWN_GAMES`).
        if pocket_ui::device::darkos_port() {
            if b == CONFIRM || b == Button::North {
                self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Games));
                return true;
            }
            return false;
        }
        if b == CONFIRM {
            if self.starter_home_offline() {
                // Not online: the Wi-Fi page first; Home with its pack hint is there when B comes back.
                self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Wifi));
            } else {
                self.settings_page = self.open_starter(true);
            }
            return true;
        }
        // Kids Mode has its own page for an empty card; its Home is not looked around.
        if self.kids_live() {
            return false;
        }
        if b == Button::North {
            // The player's own games: the Add games page (phone, file sharing), online or not; B comes back here.
            self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Games));
            return true;
        }
        if b == CANCEL {
            self.starter.looking_around = true;
            self.rebuild();
            return true;
        }
        false
    }

    /// Home with no games: what the card needs, and the one thing to press.
    /// How far `paint_starter_home` lifts the page so that its last line stands over the hint bar: the same lines it
    /// paints, counted without painting (at most 70 px; the picture and the heading go up with the rest).
    fn starter_home_lift(&mut self, c: &Canvas) -> i32 {
        if self.starter.busy_text().is_some() {
            return 0;
        }
        let max_w = c.w - 2 * MARGIN;
        let line28 = pocket_ui::type_scale::line(28, 10);
        let mut y = 350 + 38 * self.text.wrap_prose(Face::Body, 28, starter_home_intro(), max_w).len() as i32;
        if !pocket_ui::device::darkos_port() {
            let own = own_games_line(pocket_ui::device::android_profile());
            y += line28 * self.text.wrap_prose(Face::Body, 28, own, max_w).len() as i32;
        }
        if self.library_ui.unread.is_some_and(|n| n > 0) {
            y += line28 * self.text.wrap(Face::Body, 28, "Some ROM files couldn't be read. See Settings › Games › Game check.", max_w).len() as i32;
        }
        if self.system_list_fallback {
            y += line28 * self.text.wrap(Face::Body, 28, SYSTEM_LIST_LINE, max_w).len() as i32;
        }
        y += 24;
        let (label, own_label) = (if self.starter_home_offline() { "Connect to Wi-Fi" } else { "Get the starter pack" }, "Add games");
        let (w, own_w) = (self.text.width(Face::Body, 34, label) + 2 * NU_BTN_PAD, self.text.width(Face::Body, 34, own_label) + 2 * NU_BTN_PAD);
        let h = if MARGIN + w + 20 + own_w <= c.w - MARGIN { 72 } else { 72 * 2 + 16 };
        let note = if pocket_ui::wifi::ip().is_none() && !pocket_ui::device::current().has_wifi() {
            "Needs a network; this handheld has no Wi-Fi.".to_string()
        } else if self.starter_home_offline() {
            "Free homebrew over Wi-Fi, ready when you connect.".to_string()
        } else {
            format!("{} free homebrew games, shared by their creators.", starter::games().len())
        };
        let note_lines = self.text.wrap_prose(Face::Body, 24, &note, max_w).len() as i32;
        let extra = (note_lines - 1).max(0) * pocket_ui::type_scale::line(24, 10);
        let last = match &self.starter.message {
            Some((m, true)) => {
                let m = m.clone();
                let n = self.text.wrap_prose(Face::Body, 26, &m, max_w).len() as i32;
                y + h + 90 + extra + (n - 1).max(0) * pocket_ui::type_scale::line(26, 10)
            }
            _ => y + h + 44 + (note_lines - 1).max(0) * pocket_ui::type_scale::line(24, 10),
        };
        (last - (pocket_ui::kit::content_bottom(c.h) - 6)).clamp(0, 110)
    }

    pub(crate) fn paint_starter_home(&mut self, c: &mut Canvas, with_hints: bool) {
        // An empty shelf with a plant above the words (`ui_art`); the words move down as far as it needs. Where the lines
        // under the buttons would run under the hint bar (German, Large text, 1280x800) the whole page stands higher.
        let up = self.starter_home_lift(c);
        let dy = pocket_ui::ui_art::above_words(c, pocket_ui::ui_art::Art::NoGames, MARGIN, false, EMPTY_ART_TOP - up, 300 - up, 50);
        self.text.draw(c, Face::Title, 50, MARGIN, 300 - up + dy, pal().chalk, "No games yet");
        let max_w = c.w - 2 * MARGIN;
        let lines = self.text.wrap_prose(Face::Body, 28, starter_home_intro(), max_w);
        let mut y = 350 - up + dy;
        for line in &lines {
            self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, line);
            y += 38;
        }
        let darkos = pocket_ui::device::darkos_port();
        if !darkos {
            let own = own_games_line(pocket_ui::device::android_profile());
            for line in self.text.wrap_prose(Face::Body, 28, own, max_w) {
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, &line);
                y += pocket_ui::type_scale::line(28, 10);
            }
        }
        // The system list itself can't be read (the shelf runs on the built-in one and found nothing): the cause, here too.
        if self.system_list_fallback {
            for line in self.text.wrap(Face::Body, 28, SYSTEM_LIST_LINE, max_w) {
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().chalk, &line);
                y += pocket_ui::type_scale::line(28, 10);
            }
        }
        // Files in the ROM folders that the shelf leaves out: said here, so the copy doesn't look like it never happened.
        if self.library_ui.unread.is_some_and(|n| n > 0) {
            for line in self.text.wrap(Face::Body, 28, "Some ROM files couldn't be read. See Settings › Games › Game check.", max_w) {
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().chalk, &line);
                y += pocket_ui::type_scale::line(28, 10);
            }
        }
        y += 24;
        let busy = self.starter.busy_text();
        if let Some(text) = busy {
            // A job is running (the page was left meanwhile): say so, calmly, instead of offering it again.
            self.text.draw(c, Face::Body, 32, MARGIN, y + 36, pal().chalk, &text);
        } else if darkos {
            // The dArkOS port: one button, Add games (its folders), A.
            let (label, h) = ("Add games", 72);
            let w = self.text.width(Face::Body, 34, label) + 2 * NU_BTN_PAD;
            pocket_ui::retro::select(c, MARGIN, y, w, h, h / 2, pal().select);
            self.text.draw(c, Face::Body, 34, MARGIN + NU_BTN_PAD, y + h / 2 + 12, pal().ink, label);
            self.hits.button(Area::new(MARGIN, y, w, h), CONFIRM);
        } else {
            let offline = self.starter_home_offline();
            let label = if offline { "Connect to Wi-Fi" } else { "Get the starter pack" };
            let w = self.text.width(Face::Body, 34, label) + 2 * NU_BTN_PAD;
            let h = 72;
            pocket_ui::retro::select(c, MARGIN, y, w, h, h / 2, pal().select);
            self.text.draw(c, Face::Body, 34, MARGIN + NU_BTN_PAD, y + h / 2 + 12, pal().ink, label);
            self.hits.button(Area::new(MARGIN, y, w, h), CONFIRM);
            // The player's own games, one press away (X): beside the first button when it fits, else under it.
            let own_label = "Add games";
            let own_w = self.text.width(Face::Body, 34, own_label) + 2 * NU_BTN_PAD;
            let (ox, oy) = if MARGIN + w + 20 + own_w <= c.w - MARGIN { (MARGIN + w + 20, y) } else { (MARGIN, y + h + 16) };
            pocket_ui::retro::pill(c, ox, oy, own_w, h, h / 2, pal().spine);
            self.text.draw(c, Face::Body, 34, ox + NU_BTN_PAD, oy + h / 2 + 12, pal().chalk, own_label);
            self.hits.button(Area::new(ox, oy, own_w, h), Button::North);
            let h = if oy > y { h * 2 + 16 } else { h };
            // Said before anyone tries: the games come over the internet.
            let note = if pocket_ui::wifi::ip().is_none() && !pocket_ui::device::current().has_wifi() {
                "Needs a network; this handheld has no Wi-Fi.".to_string()
            } else if offline {
                "Free homebrew over Wi-Fi, ready when you connect.".to_string()
            } else {
                format!("{} free homebrew games, shared by their creators.", starter::games().len())
            };
            // Wrapped like the message below: a long note runs off the right edge in German.
            let (mut ny, mut extra) = (y + h + 44, 0);
            for (i, line) in self.text.wrap_prose(Face::Body, 24, &note, max_w).iter().enumerate() {
                self.text.draw(c, Face::Body, 24, MARGIN, ny, pal().dust, line);
                ny += pocket_ui::type_scale::line(24, 10);
                if i > 0 {
                    extra += pocket_ui::type_scale::line(24, 10);
                }
            }
            if let Some((m, true)) = &self.starter.message {
                let m = m.clone();
                // Wrapped like the lines above: one long line runs off the right edge
                // (German, Large text, 1280x800; monkey run 2026-10-30, seed 8).
                let mut my = y + h + 90 + extra;
                for line in self.text.wrap_prose(Face::Body, 26, &m, max_w) {
                    self.text.draw(c, Face::Body, 26, MARGIN, my, pal().alert, &line);
                    my += pocket_ui::type_scale::line(26, 10);
                }
            }
        }
        if with_hints && darkos {
            self.paint_hint_row(c, &[("A", "Add games"), ("START", "Settings")]);
        } else if with_hints {
            // Not offered again while it is under way.
            let first = if self.starter_home_offline() { "Connect to Wi-Fi" } else { "Get the starter pack" };
            // Not offered again while it is under way.
            let hints: &[(&str, &str)] = if self.starter.busy.is_some() {
                &[("X", "Add games"), ("B", "Look around"), ("START", "Settings")]
            } else {
                &[("A", first), ("X", "Add games"), ("B", "Look around"), ("START", "Settings")]
            };
            self.paint_hint_row(c, hints);
        }
    }

    /// B on Home's hint: the look's own shelf with nothing on it, a line saying why, and A to bring the hint back.
    pub(crate) fn paint_empty_home_around(&mut self, c: &mut Canvas, with_hints: bool) {
        match self.theme {
            crate::Theme::Shelf => self.paint_empty_shelf(c),
            crate::Theme::Split | crate::Theme::Cabinet | crate::Theme::Big => {}
        }
        let dy = pocket_ui::ui_art::above_words(c, pocket_ui::ui_art::Art::NoGames, MARGIN, false, EMPTY_ART_TOP, 300, 50);
        self.text.draw(c, Face::Title, 50, MARGIN, 300 + dy, pal().chalk, "No games yet");
        let max_w = c.w - 2 * MARGIN;
        let mut y = 350 + dy;
        for line in self.text.wrap_prose(Face::Body, 28, "Press A for the starter pack or to add your own games.", max_w) {
            self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, &line);
            y += 38;
        }
        // An unreadable system list is the likely cause of an empty shelf: said here too.
        if self.system_list_fallback {
            for line in self.text.wrap_prose(Face::Body, 28, SYSTEM_LIST_LINE, max_w) {
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().chalk, &line);
                y += 38;
            }
        }
        if with_hints {
            self.paint_hint_row(c, &[("A", "Show the starter pack"), ("START", "Settings")]);
        }
    }

    pub(crate) fn paint_starter(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        self.sheet_header(c, SETTINGS_NAME);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let rows = self.starter.rows();
        let sel = self.starter.sel.min(rows.len().saturating_sub(1));
        // Under the list: progress, what the last job said, or what the selected game is. Worked out before the rows: a
        // footer whose lines need more room than the design's (`starter_footer_layout`) takes it from the list.
        let mut bar: Option<f32> = None;
        let lines: Vec<(String, u32)> = if let Some(text) = self.starter.busy_text() {
            let b = self.starter.busy.as_ref();
            bar = Some(b.map_or(0.0, |b| if b.total > 0 { (b.done as f32 / b.total as f32).clamp(0.0, 1.0) } else { 0.0 }));
            vec![(text, pal().chalk)]
        } else if let Some((m, err)) = self.starter.message.clone() {
            vec![(m, if err { pal().alert } else { pal().chalk })]
        } else if pocket_ui::device::darkos_port() {
            // The dArkOS port can't write into the games folders: the page says so at once, not after a write error.
            vec![(starter::NOT_IN_DARKOS.to_string(), pal().chalk)]
        } else if !self.starter.scanned {
            vec![("Looking at your games folder…".to_string(), pal().dust)]
        } else {
            match rows.get(sel) {
                _ if rows.len() == 1 => vec![("No matching systems on this Pocket for the starter pack.".to_string(), pal().chalk)],
                Some(Row::Game(g)) => {
                    vec![(g.description.clone(), pal().chalk), (format!("By {} · {}", g.author, g.license_short), pal().dust)]
                }
                // No Wi-Fi chip: A says `NEEDS_NETWORK` (`starter::Failure::Offline`), so the page says it first.
                _ => vec![(pocket_ui::device::wifi_or(
                    "Free homebrew shared by their creators. Downloads over Wi-Fi, only when you press A.",
                    "Free homebrew shared by their creators. Needs a network; this handheld has no Wi-Fi.",
                ).to_string(), pal().chalk)],
            }
        };
        let (footer, step, footer_y) = self.starter_footer_layout(c, &lines);
        // The rows end 160 over the hint bar; where the footer's lines stand further apart than the design's 40, they end
        // above its first line too (the design's own layouts don't move).
        let rows_end = pocket_ui::kit::hint_bar_top(c.h) - 160;
        let rows_end = if step > 40 { rows_end.min(footer_y - pocket_ui::type_scale::px(NU_SMALL) as i32 - 8) } else { rows_end };
        let visible = (rows_end - top) / row_h();
        let visible = visible.max(1) as usize;
        let first = crate::window_start(sel, visible, rows.len());
        let missing = self.starter.missing();
        let (busy_id, busy_pct) = match &self.starter.busy {
            Some(b) => (Some(b.id.clone()), b.percent()),
            None => (None, String::new()),
        };
        for (i, row) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row_h();
            let (label, marker) = match row {
                Row::All if !self.starter.scanned => ("Get all games".to_string(), Marker::None),
                Row::All if rows.len() == 1 => ("Nothing to get here".to_string(), Marker::None),
                Row::All if missing.is_empty() => ("All games are already here".to_string(), Marker::None),
                Row::All if missing.len() == 1 => ("Get the last game".to_string(), Marker::Text(starter::size_label(missing.iter().map(|g| g.file.size).sum()))),
                Row::All => (format!("Get all {} games", missing.len()), Marker::Text(starter::size_label(missing.iter().map(|g| g.file.size).sum()))),
                Row::Game(g) => {
                    let marker = if busy_id.as_deref() == Some(g.id.as_str()) {
                        Marker::Text(busy_pct.clone())
                    } else if self.starter.is_there(g) {
                        Marker::Text("Already here".into())
                    } else {
                        Marker::Text(format!("{} · {}", short_system(&g.system), starter::size_label(g.file.size)))
                    };
                    (g.title.clone(), marker)
                }
            };
            self.starter_row(c, y, &label, i == sel, marker);
            self.hits.row(Area::new(NU_PAD, y, c.w - 2 * NU_PAD, row_h()), i);
        }
        self.hits.list(sel, rows.len(), 0.0, row_h() as f32);

        if let Some(frac) = bar {
            let (w, by) = (c.w - 2 * NU_PAD - 2 * NU_BTN_PAD, pocket_ui::kit::hint_bar_top(c.h) - 110);
            pocket_ui::retro::pill(c, NU_PAD + NU_BTN_PAD, by, w, 12, 6, pal().keycap);
            pocket_ui::retro::pill(c, NU_PAD + NU_BTN_PAD, by, ((w as f32 * frac) as i32).max(12), 12, 6, pal().label);
        }
        let mut y = footer_y;
        for (line, colour) in &footer {
            self.text.draw(c, Face::Body, NU_SMALL, NU_PAD + NU_BTN_PAD, y, *colour, line);
            y += step;
        }
        // The dArkOS port adds no game (`starter::NOT_IN_DARKOS`): A offers nothing there.
        let hint: &[(&str, &str)] = if self.starter.busy.is_some() || pocket_ui::device::darkos_port() {
            &[("B", "Back")]
        } else {
            match rows.get(sel) {
                Some(Row::All) if missing.is_empty() => &[("B", "Back")],
                Some(Row::All) => &[("B", "Back"), ("A", "Get all")],
                Some(Row::Game(g)) if self.starter.is_there(g) => &[("B", "Back")],
                _ => &[("B", "Back"), ("A", "Get")],
            }
        };
        self.nu_hints(c, hint);
    }

    /// Wrapped lines, left aligned with the rows' names like every page's explanation, ending just above the hint bar:
    /// the lines, their step and the first one's baseline. 40 apart, more where the lines' letters would meet
    /// (`Text::line_step`: Vietnamese marks on the square's page at Large text).
    fn starter_footer_layout(&mut self, c: &Canvas, lines: &[(String, u32)]) -> (Vec<(String, u32)>, i32, i32) {
        let max_w = c.w - 2 * NU_PAD - 2 * NU_BTN_PAD;
        let mut all: Vec<(String, u32)> = Vec::new();
        for (text, colour) in lines {
            for l in self.text.wrap_prose(Face::Body, NU_SMALL, text, max_w) {
                all.push((l, *colour));
            }
        }
        let shown: Vec<String> = all.iter().map(|(l, _)| self.text.translated(l).to_string()).collect();
        let step = self.text.line_step(Face::Body, NU_SMALL, &shown, 40);
        let y = pocket_ui::kit::hint_bar_top(c.h) - 30 - step * (all.len() as i32 - 1).max(0);
        (all, step, y)
    }

    /// `pocket-ui --snapshot starter[:<row>[:<state>]]`: the page with the folders under `data_dir/starter-roms` (or the
    /// ones in es_systems), the row selected, and a state: `busy` (a download at 40 %), `there` (the first game
    /// is on the card), `offline`, `failed`. `starter-home[:busy|offline]`: Home with no games.
    pub(crate) fn starter_snapshot(&mut self, state: &str) -> bool {
        let mut parts = state.split(':');
        match parts.next() {
            Some("starter-home") => {
                // Online unless the state says otherwise: the snapshot suite must not depend on the machine's Wi-Fi.
                self.starter.demo_offline = Some(false);
                self.systems.clear();
                self.screen = Screen::Home;
                self.rebuild();
                match parts.next() {
                    Some("busy") => self.starter_fake_busy(),
                    Some("offline") => self.starter.message = Some((Failure::Offline.message(), true)),
                    Some("wifi-off") => self.starter.demo_offline = Some(true),
                    // B pressed: the empty shelf in the chosen look.
                    Some("around") => {
                        self.starter.looking_around = true;
                        self.rebuild();
                    }
                    _ => {}
                }
                true
            }
            Some("starter") => {
                self.settings_page = Some(SettingsPage::Starter);
                let root = self.data_dir.join("starter-roms");
                for g in starter::games() {
                    self.starter.folders.insert(g.system.clone(), root.join(&g.system));
                }
                self.starter.scanned = true;
                self.starter.sel = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                match parts.next() {
                    Some("busy") => self.starter_fake_busy(),
                    Some("there" | "there-kids") => {
                        for g in starter::games().iter().take(3) {
                            self.starter.there.insert(g.id.clone(), true);
                        }
                        self.starter.message = Some((added_text(3, state.contains("kids")), false));
                    }
                    Some("offline") => self.starter.message = Some((Failure::Offline.message(), true)),
                    Some("failed") => self.starter.message = Some((Failure::Damaged.message(), true)),
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    fn starter_fake_busy(&mut self) {
        if let Some(g) = starter::games().get(1) {
            self.starter.busy = Some(Busy { id: g.id.clone(), title: g.title.clone(), position: 2, count: 4, total: g.file.size, done: g.file.size * 2 / 5, since: Instant::now() });
        }
    }
}

/// Home's empty card in the dArkOS port, where the starter pack can't add games (`starter::NOT_IN_DARKOS`): where games go
/// instead. Home offers only Add games there (A), no starter pack and no looking around.
pub(crate) const DARKOS_OWN_GAMES: &str = "Copy games into dArkOS's EASYROMS folders (one per system), then restart pocket-ui.";

/// The first line under "No games yet" on Home's empty card.
fn starter_home_intro() -> &'static str {
    if pocket_ui::device::darkos_port() { DARKOS_OWN_GAMES } else { "Grab a few free games and start playing now." }
}

/// Home's empty shelf, under the starter pack: how to bring your own games. Android's Add games has no phone page and no
/// file sharing, only the ROMs folders (review 19.11. #1), so it never promises those there.
pub(crate) fn own_games_line(android: bool) -> &'static str {
    if android {
        ANDROID_OWN
    } else if pocket_ui::card_health::image_card() {
        pocket_ui::card_health::IMAGE_CARD_NOTE
    } else if pocket_ui::card_health::games_drive() {
        "Or add your own: pop the card into a PC and copy to the GAMES drive."
    } else if pocket_ui::device::no_own_wifi() {
        // No phone or file sharing without Wi-Fi: Add games shows the second card (or the computer) instead.
        "Or add your own: Settings › Games › Add games."
    } else {
        "Or add your own: Settings › Games › Add games (phone, file sharing)."
    }
}

/// Android's way in: the ROMs folder, from a computer over USB or with a file manager.
pub(crate) const ANDROID_OWN: &str = "Or copy your own into ROMs (one folder per system) via USB or file manager. See Settings › Games › Add games.";


#[cfg(test)]
mod tests {
    use super::*;

    /// Review 19.11. #1: Android's empty shelf promised the phone page and file sharing, which its Add games doesn't have.
    #[test]
    fn androids_empty_shelf_promises_only_what_android_has() {
        use pocket_ui::i18n::{tr_in, Lang};
        let line = own_games_line(true);
        assert!(line.contains("ROMs") && line.contains("Add games"), "{line}");
        for lang in Lang::ALL.into_iter().filter(|l| l.complete()) {
            let said = tr_in(lang, line);
            assert!(lang == Lang::En || said != line, "{lang:?} has the Android line");
            // The two ways the Linux line names in brackets ("phone, file sharing"), in this language's own words.
            let linux = tr_in(lang, "Or add your own: Settings › Games › Add games (phone, file sharing).");
            // Brackets and commas as the language writes them: （，、 in Chinese and Japanese.
            let ways = linux.split_once(['(', '（']).and_then(|(_, w)| w.split_once([')', '）'])).map(|(w, _)| w.to_string()).unwrap();
            for way in ways.split([',', '，', '、']).map(|w| w.trim().to_lowercase()) {
                assert!(!said.to_lowercase().contains(&way), "{lang:?} promises {way}: {said}");
            }
        }
        assert!(own_games_line(false).contains("Add games"), "Linux keeps its line");
    }

    #[test]
    fn the_page_offers_all_then_each_game_of_a_system_the_shelf_has() {
        let mut ui = StarterUi::default();
        assert_eq!(ui.rows().len(), 1 + starter::games().len(), "before the folders are known every game is listed");
        ui.scanned = true;
        assert_eq!(ui.rows().len(), 1, "no system known: only the 'all' row");
        ui.folders.insert("gb".into(), PathBuf::from("/x/gb"));
        let n = starter::games().iter().filter(|g| g.system == "gb").count();
        assert_eq!(ui.rows().len(), 1 + n);
        assert_eq!(ui.missing().len(), n);
        let first = starter::games().iter().find(|g| g.system == "gb").unwrap();
        ui.there.insert(first.id.clone(), true);
        assert_eq!(ui.missing().len(), n - 1);
    }

    #[test]
    fn progress_reads_in_percent_and_in_order() {
        let mut ui = StarterUi::default();
        assert_eq!(ui.busy_text(), None);
        ui.busy = Some(Busy { id: "a".into(), title: "Tobu Tobu Girl".into(), position: 2, count: 5, total: 200, done: 50, since: Instant::now() });
        assert_eq!(ui.busy_text().unwrap(), "Getting Tobu Tobu Girl (2 of 5), 25%");
        ui.busy.as_mut().unwrap().count = 1;
        assert_eq!(ui.busy_text().unwrap(), "Getting Tobu Tobu Girl, 25%");
    }
}

