//! The App's side of the starter pack (`pocket_ui::starter`, docs/STARTER-PACK.md): Settings → Games → Box art & downloads → Starter pack,
//! and the calm hint on Home while the card has no games at all ("Get the starter pack", A).
//!
//! The page lists the pack's games, each with its size or "On your card"; A downloads one, or "Get all". A download
//! runs on a thread of its own (the Store's curl, the SHA-256 checked before anything is placed) and reports back as
//! `UserEvent::Starter`; B cancels and checkpoints the download. When a game has been added the library is read again
//! (`library_rescan`, `app_library.rs`), so the games appear on the shelf by themselves. Everything that touches the
//! card (finding the folders, what is there already, free space) happens on that thread, never on the UI's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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
/// Home's line, with no games on the shelf, when the ROM folders hold files it can't read: in the shelf notice's words
/// ("game files") and with the key that opens Game check (`App::starter_unread_line`).
pub(crate) const UNREAD_LINE: &str = "Some game files couldn't be read. Press Y to see why in Game check.";
/// The same in Kids Mode, which has no Y for Game check: the shelf notice's line.
const UNREAD_LINE_KIDS: &str = "Some game files can't be read. Settings › Games › Game check says why.";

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

/// Which of the pills on the empty Home screen currently holds D-pad focus, in the order they stand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum HomeButton {
    /// The first pill, whatever it does here (`HomeLead`).
    #[default]
    Primary,
    /// "Get the starter pack", where Add games leads.
    Pack,
    /// "Add games" (the player's own ROMs).
    AddGames,
    /// "Pocket Media", where it is on: a card with only films and music has no shelf with its tile (`App::media_there`).
    Media,
}

/// What the first pill of the empty Home screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeLead {
    /// "Get the starter pack".
    Pack,
    /// "Connect to Wi-Fi": the pack comes over the internet, and this handheld can go online here.
    Wifi,
    /// "Add games": the pack can't come now, and nothing pocket-ui offers changes that (no Wi-Fi chip, or Android without
    /// a network, whose Wi-Fi is Android's).
    AddGames,
}

/// The first pill's action. `offline`: there is no network.
fn home_lead(android: bool, darkos: bool, kids: bool, chip: bool, offline: bool) -> HomeLead {
    if darkos {
        HomeLead::AddGames
    } else if !android && chip && offline {
        HomeLead::Wifi
    // Kids Mode leaves adding games to the grown-ups: the pack's page says what is missing.
    } else if !kids && (!chip || android && offline) {
        HomeLead::AddGames
    } else {
        HomeLead::Pack
    }
}

/// Where pills of these widths stand on a page `width` wide, from its first pill's corner: beside each other while they
/// fit, else on the next row. With the height of all rows.
fn place_pills(widths: &[i32], width: i32) -> (Vec<(i32, i32)>, i32) {
    let (mut x, mut y) = (0, 0);
    let places = widths
        .iter()
        .map(|&w| {
            if x > 0 && x + w > width {
                (x, y) = (0, y + PILL_H + 16);
            }
            let at = (x, y);
            x += w + 20;
            at
        })
        .collect();
    (places, y + PILL_H)
}

const PILL_H: i32 = 72;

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
    /// Active D-pad focus on the empty Home screen's action buttons.
    pub(crate) home_focus: HomeButton,
    /// Last painted touch area of the primary pill ("Get the starter pack" / "Connect to Wi-Fi").
    home_primary_area: Option<Area>,
    /// Last painted touch area of the secondary pill ("Add games").
    home_own_area: Option<Area>,
    /// Last painted touch area of the starter pack's pill where Add games is the first.
    home_pack_area: Option<Area>,
    /// Last painted touch area of the "Pocket Media" pill.
    home_media_area: Option<Area>,
    /// B on Android's "Read your games" (`app_android_files`): not asked again in this run.
    pub(crate) files_later: bool,
    /// Why Android's folder picker gave no games, on that sheet until a folder is asked for again (`app_android_files`).
    pub(crate) folder_trouble: Option<&'static str>,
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

    /// Shifts recorded empty-Home pill touch areas when Home is painted inside a centered wide-screen column.
    pub(crate) fn shift_home_areas(&mut self, dx: i32) {
        for a in [&mut self.home_primary_area, &mut self.home_own_area, &mut self.home_pack_area, &mut self.home_media_area].into_iter().flatten() {
            a.x += dx;
        }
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

    /// Single source of truth for whether Home shows the empty-library starter screen ("No games yet" /
    /// starter pack + Add games). Shared by rendering (`paint_home_page`), input dispatch (`press`, `step`,
    /// `starter_home_press`), Big-look activation (`big_live`), touch handling (`touch_event`), and Android Back.
    pub(crate) fn showing_starter_screen(&self) -> bool {
        self.screen == Screen::Home && self.load_error.is_none() && self.systems.is_empty() && !starter::games().is_empty() && !self.starter.looking_around
    }

    /// Home on a card with no games after B on the hint: the shelf in the chosen look, empty on purpose, with a line saying so.
    pub(crate) fn empty_home_around(&self) -> bool {
        self.screen == Screen::Home && self.load_error.is_none() && self.systems.is_empty() && !starter::games().is_empty() && self.starter.looking_around
    }

    /// What Home's first button does (`home_lead`), from the network as it is now (a snapshot's made-up one too).
    fn starter_lead(&self) -> HomeLead {
        let offline = self.starter.demo_offline.unwrap_or_else(|| pocket_ui::wifi::ip().is_none());
        let (android, darkos) = (pocket_ui::device::android_profile(), pocket_ui::device::darkos_port());
        home_lead(android, darkos, self.kids_live(), pocket_ui::device::current().has_wifi(), offline)
    }

    /// Whether Home's first button is "Connect to Wi-Fi", which opens pocket-ui's Wi-Fi page. Never on Android: it has none.
    pub(crate) fn starter_home_offline(&self) -> bool {
        self.starter_lead() == HomeLead::Wifi
    }

    /// Android without a network, where the pack waits for Android's own Wi-Fi settings.
    fn starter_android_offline(&self) -> bool {
        pocket_ui::device::android_profile() && self.starter.demo_offline.unwrap_or_else(|| pocket_ui::wifi::ip().is_none())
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
        let (proxy, es, data) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        let _ = std::thread::Builder::new().name("starter-scan".into()).spawn(move || {
            let known = pocket_ui::library::all_systems(&es);
            let mut folders = BTreeMap::new();
            let mut all = BTreeMap::new();
            for g in starter::games() {
                let mut paths: Vec<PathBuf> = match &known {
                    Ok(list) => list.iter().filter(|s| s.id == g.system).map(|s| s.path.clone()).collect(),
                    // No es_systems.cfg to read (a computer): the places ROCKNIX uses.
                    Err(_) => vec![PathBuf::from("/storage/roms").join(&g.system)],
                };
                if paths.is_empty() {
                    continue;
                }
                let dest = if pocket_ui::device::android_profile() { android_destination(&g.system, &paths, &data) } else { paths.first().cloned() };
                let Some(dest) = dest else { continue };
                if !paths.contains(&dest) {
                    paths.push(dest.clone());
                }
                folders.insert(g.system.clone(), dest);
                all.insert(g.system.clone(), paths);
            }
            let there = starter::scan_all(&all);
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
        let data = self.data_dir.clone();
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
                // Before the shelf reads its folders again for it: the pack's own folder on Android is one of them now.
                if let Ok(Outcome::Added(path)) = &result { keep_own_folder(path, &data); }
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

    /// The pills of the empty Home screen, left to right, each with its words.
    fn starter_pills(&self) -> Vec<(HomeButton, &'static str)> {
        let mut pills = match self.starter_lead() {
            // The dArkOS port: one button for games, Add games (its folders).
            HomeLead::AddGames if pocket_ui::device::darkos_port() => vec![(HomeButton::Primary, "Add games")],
            HomeLead::AddGames => vec![(HomeButton::Primary, "Add games"), (HomeButton::Pack, "Get the starter pack")],
            HomeLead::Wifi => vec![(HomeButton::Primary, "Connect to Wi-Fi"), (HomeButton::AddGames, "Add games")],
            HomeLead::Pack => vec![(HomeButton::Primary, "Get the starter pack"), (HomeButton::AddGames, "Add games")],
        };
        if self.media_there() {
            pills.push((HomeButton::Media, crate::app_media::NAME));
        }
        pills
    }

    /// The pill A runs. Kids Mode has no focus to move, and a pill that has gone since gives it back to the first.
    fn starter_focus(&self) -> HomeButton {
        let focus = self.starter.home_focus;
        let there = !self.kids_live() && self.starter.busy.is_none() && self.starter_pills().iter().any(|p| p.0 == focus);
        if there { focus } else { HomeButton::Primary }
    }

    /// Moves the focus one pill on or back; it stops at the ends. False where there is only one.
    fn starter_focus_move(&mut self, on: bool) -> bool {
        let pills = self.starter_pills();
        let focus = self.starter_focus();
        let at = pills.iter().position(|p| p.0 == focus).unwrap_or(0);
        let to = if on { (at + 1).min(pills.len() - 1) } else { at.saturating_sub(1) };
        self.starter.home_focus = pills[to].0;
        pills.len() > 1
    }

    /// Buttons on Home's hint (the card has no games): Left/Right (and Up/Down when stacked) move focus between the
    /// starter pack, Add games and Pocket Media, A runs the focused button, X opens Add games directly, B looks around, Y opens Game
    /// check while files can't be read. On the empty shelf after B (`empty_home_around`), A brings the hint back, Y as
    /// on the hint.
    pub(crate) fn starter_home_press(&mut self, b: Button) -> bool {
        if self.settings_page.is_some() || self.setup.is_some() {
            return false;
        }
        if (self.empty_home_around() || self.showing_starter_screen()) && self.starter_y_game_check(b) {
            return true;
        }
        if self.empty_home_around() {
            if b == CONFIRM {
                self.starter.looking_around = false;
                self.starter.home_focus = HomeButton::Primary;
                self.rebuild();
                return true;
            }
            return false;
        }
        if !self.showing_starter_screen() {
            return false;
        }
        if !self.kids_live() && self.starter.busy.is_none() {
            let moved = match b {
                Button::Right | Button::Down => self.starter_focus_move(true),
                Button::Left | Button::Up => self.starter_focus_move(false),
                _ => false,
            };
            if moved {
                return true;
            }
        }
        if b == CONFIRM && self.starter_focus() == HomeButton::Media {
            self.media_open();
            return true;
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
            match (self.starter_focus(), self.starter_lead()) {
                (HomeButton::AddGames, _) | (HomeButton::Primary, HomeLead::AddGames) => {
                    self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Games));
                }
                // Not online: the Wi-Fi page first; Home with its pack hint is there when B comes back.
                (HomeButton::Primary, HomeLead::Wifi) => self.setup = Some(self.new_setup().only(pocket_ui::setup::Only::Wifi)),
                _ => self.settings_page = self.open_starter(true),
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
            self.unread_notice_on_a_full_shelf();
            return true;
        }
        false
    }

    /// Resolves a direct tap on one of the empty-Home action pills so tapping either pill activates that exact
    /// action regardless of which pill currently has D-pad focus.
    pub(crate) fn starter_home_tap(&mut self, x: f32, y: f32) -> Option<Button> {
        if !self.showing_starter_screen() || self.starter.busy.is_some() {
            return None;
        }
        if self.starter.home_media_area.is_some_and(|a| a.contains(x, y)) {
            self.starter.home_focus = HomeButton::Media;
            return Some(CONFIRM);
        }
        if self.starter.home_primary_area.is_some_and(|a| a.contains(x, y)) {
            self.starter.home_focus = HomeButton::Primary;
            return Some(CONFIRM);
        }
        if self.starter.home_pack_area.is_some_and(|a| a.contains(x, y)) {
            self.starter.home_focus = HomeButton::Pack;
            return Some(CONFIRM);
        }
        if !self.kids_live() && self.starter.home_own_area.is_some_and(|a| a.contains(x, y)) {
            self.starter.home_focus = HomeButton::AddGames;
            return Some(Button::North);
        }
        None
    }

    /// After B on the empty card: a shelf with something on it all the same (a PC streaming tile) is painted as any
    /// shelf, without the empty shelf's line about unread files, so the warning comes up as the shelf's notice, whose A
    /// opens Game check (`notice::lead_for`), in every look (it disappeared there).
    fn unread_notice_on_a_full_shelf(&mut self) {
        if self.items.is_empty() || self.kids_live() {
            return;
        }
        match self.library_ui.unread {
            Some(1) => self.warn("1 game file can't be read. Settings › Games › Game check says why."),
            Some(n) if n > 1 => self.warn("Some game files can't be read. Settings › Games › Game check says why."),
            _ => {}
        }
    }

    /// Home's line when the ROM folders hold files the shelf can't read (`library_unread`), with the key that opens Game
    /// check (`starter_home_press`). Kids Mode leaves Settings to the grown-ups: the shelf notice's own words, no key.
    pub(crate) fn starter_unread_line(&self) -> Option<&'static str> {
        if !self.library_ui.unread.is_some_and(|n| n > 0) {
            return None;
        }
        // A TV remote has no Y: its held-OK sheet offers Game check from the bar, so the line names no key there either.
        Some(if self.kids_live() || (pocket_ui::tv_mode::on() && pocket_ui::tv_mode::remote_in_use()) { UNREAD_LINE_KIDS } else { UNREAD_LINE })
    }

    /// Y on Home's empty card (or the empty shelf after B) while files can't be read: Game check, as the shelf notice's A
    /// does (`Go::GameCheckAll`); B there comes back here.
    fn starter_y_game_check(&mut self, b: Button) -> bool {
        // Only where the line with its Y stands: the empty card, or the shelf after B with nothing on it (a PC streaming
        // tile makes it a shelf whose Y is its own, and the warning a notice: `unread_notice_on_a_full_shelf`).
        let shown = self.showing_starter_screen() || (self.empty_home_around() && self.items.is_empty());
        if b != Button::West || !shown || self.kids_live() || self.starter_unread_line().is_none() {
            return false;
        }
        self.settings_page = self.open_game_check_from_home();
        true
    }

    /// The unread files' line from `y` (its first baseline) on, wrapped, a tap on it opening Game check like Y: returns the
    /// baseline after it. `starter`: Home's hint (wrapped as its other lines); else the empty shelf after B (as prose).
    fn paint_unread_line(&mut self, c: &mut Canvas, line: &str, mut y: i32, starter: bool) -> i32 {
        let max_w = c.w - 2 * MARGIN;
        let lines = if starter { self.text.wrap(Face::Body, 28, line, max_w) } else { self.text.wrap_prose(Face::Body, 28, line, max_w) };
        let first = y;
        for l in &lines {
            self.text.draw(c, Face::Body, 28, MARGIN, y, pal().chalk, l);
            y += pocket_ui::type_scale::line(28, 10);
        }
        if !self.kids_live() && !lines.is_empty() {
            let cap = pocket_ui::type_scale::px(28) as i32;
            self.hits.button(Area::new(MARGIN, first - cap, max_w, y - first), Button::West);
        }
        y
    }

    /// How `paint_starter_home` fits the page over the hint bar: how far it lifts it so that its last line stands over the
    /// bar (at most 110 px; the picture and the heading go up with the rest), and which of two lines that only repeat a
    /// button are shown: the note under the buttons ("Free homebrew over Wi-Fi…", the A button's) and "Or add your own…"
    /// (the Add games button's). Where even the lifted page would run under the bar (the warning about unread files,
    /// German, Large text, the Brick's 1024x768) the note goes first, then that line. Counted from the
    /// lines it paints, without painting. Returns (lift, note, own games line).
    fn starter_home_fit(&mut self, c: &Canvas) -> (i32, bool, bool) {
        let max_w = c.w - 2 * MARGIN;
        let line28 = pocket_ui::type_scale::line(28, 10);
        // The picture over the heading pushes the words down by the same amount however high the page stands. The lines
        // step as their type grows (`type_scale::line`): a fixed 38 ran Large's 45 px lines into each other on the 720x720
        // square, whose type is the Brick's millimetres (`type_scale::density_for`).
        let dy = pocket_ui::ui_art::words_drop(c.h, pocket_ui::ui_art::Art::NoGames, EMPTY_ART_TOP, 300, 50);
        let intro = self.text.wrap_prose(Face::Body, 28, self.starter_home_intro(), max_w);
        let clear = intro.first().map_or(0, |l| self.text.lower_under((Face::Title, 50, "No games yet"), (Face::Body, 28, l), 50));
        let mut y = 350 + dy + clear + line28 * intro.len() as i32;
        let darkos = pocket_ui::device::darkos_port();
        // Where Add games leads, the first line is the way for one's own games already.
        let own_first = self.starter_lead() == HomeLead::AddGames;
        if let Some(line) = self.starter_unread_line() {
            y += line28 * self.text.wrap(Face::Body, 28, line, max_w).len() as i32;
        }
        if self.system_list_fallback {
            y += line28 * self.text.wrap(Face::Body, 28, SYSTEM_LIST_LINE, max_w).len() as i32;
        }
        y += 24;
        let own = if own_first { 0 } else { line28 * self.text.wrap_prose(Face::Body, 28, own_games_line(pocket_ui::device::android_profile()), max_w).len() as i32 };
        // The last baseline may stand 6 px over the content's bottom, a button's lower edge on it.
        let need = |last: i32| last - (pocket_ui::kit::content_bottom(c.h) - 6);
        let lift = |last: i32| need(last).clamp(0, 110);
        if self.starter.busy_text().is_some() {
            return (lift(y + own + 36), true, true);
        }
        let widths = self.starter_pill_widths();
        let (_, h) = place_pills(&widths, max_w);
        if darkos {
            return (lift(y + h + 6), true, true);
        }
        let note = self.starter_home_note();
        let (line24, line26) = (pocket_ui::type_scale::line(24, 10), pocket_ui::type_scale::line(26, 10));
        let note_lines = self.text.wrap_prose(Face::Body, 24, &note, max_w).len() as i32;
        let message = match &self.starter.message {
            Some((m, true)) => {
                let m = m.clone();
                Some(self.text.wrap_prose(Face::Body, 26, &m, max_w).len() as i32)
            }
            _ => None,
        };
        // With the note: its lines 44 under the buttons, a message 46 under its first line. Without it: a message 44
        // under the buttons, else the buttons are the last thing.
        let last = |with_note: bool, own: i32| match (with_note, message) {
            (true, Some(n)) => y + own + h + 44 + (note_lines - 1).max(0) * line24 + 46 + (n - 1).max(0) * line26,
            (true, None) => y + own + h + 44 + (note_lines - 1).max(0) * line24,
            (false, Some(n)) => y + own + h + 44 + (n - 1).max(0) * line26,
            (false, None) => y + own + h + 6,
        };
        if need(last(true, own)) <= 110 {
            (lift(last(true, own)), true, true)
        } else if need(last(false, own)) <= 110 {
            (lift(last(false, own)), false, true)
        } else {
            (lift(last(false, 0)), false, false)
        }
    }

    fn starter_pill_widths(&mut self) -> Vec<i32> {
        self.starter_pills().iter().map(|(_, label)| self.text.width(Face::Body, 34, label) + 2 * NU_BTN_PAD).collect()
    }

    /// Paints the pills with the first one's corner at `y` and keeps where each can be touched: the height they take.
    fn paint_starter_pills(&mut self, c: &mut Canvas, y: i32) -> i32 {
        let (pills, widths, focus) = (self.starter_pills(), self.starter_pill_widths(), self.starter_focus());
        let (places, height) = place_pills(&widths, c.w - 2 * MARGIN);
        for (((button, label), w), (dx, dy)) in pills.into_iter().zip(widths).zip(places) {
            let (x, y, h) = (MARGIN + dx, y + dy, PILL_H);
            let ink = if button == focus {
                pocket_ui::retro::select(c, x, y, w, h, h / 2, pal().select);
                pocket_ui::nav_probe::focus(c, (x, y, w, h));
                pal().ink
            } else {
                pocket_ui::retro::pill(c, x, y, w, h, h / 2, pal().spine);
                pal().chalk
            };
            self.text.draw(c, Face::Body, 34, x + NU_BTN_PAD, y + h / 2 + pocket_ui::type_scale::mid(34), ink, label);
            let area = Area::new(x, y, w, h);
            self.hits.button(area, if button == HomeButton::AddGames { Button::North } else { CONFIRM });
            *match button {
                HomeButton::Primary => &mut self.starter.home_primary_area,
                HomeButton::AddGames => &mut self.starter.home_own_area,
                HomeButton::Pack => &mut self.starter.home_pack_area,
                HomeButton::Media => &mut self.starter.home_media_area,
            } = Some(area);
        }
        height
    }

    /// The first line under "No games yet" on Home's empty card: the free games, or the way for one's own where those can't
    /// come now.
    fn starter_home_intro(&self) -> &'static str {
        if pocket_ui::device::darkos_port() {
            DARKOS_OWN_GAMES
        } else if self.starter_lead() == HomeLead::AddGames {
            pocket_ui::setup::own_games_way()
        } else {
            "Grab a few free games and start playing now."
        }
    }

    /// The line under Home's buttons: what the starter pack needs or brings.
    fn starter_home_note(&self) -> String {
        if self.starter_android_offline() {
            starter::ANDROID_OFFLINE.to_string()
        } else if pocket_ui::wifi::ip().is_none() && !pocket_ui::device::current().has_wifi() {
            "Needs a network; this handheld has no Wi-Fi.".to_string()
        } else if self.starter_home_offline() {
            "Free homebrew over Wi-Fi, ready when you connect.".to_string()
        } else {
            format!("{} free homebrew games, shared by their creators.", starter::games().len())
        }
    }

    /// Home with no games: what the card needs, and the one thing to press.
    pub(crate) fn paint_starter_home(&mut self, c: &mut Canvas, with_hints: bool) {
        // An empty shelf with a plant above the words (`ui_art`); the words move down as far as it needs. Where the lines
        // under the buttons would run under the hint bar (German, Large text, 1280x800) the whole page stands higher, and
        // where even that is not enough the lines that only repeat a button are left out (`starter_home_fit`).
        let (up, with_note, with_own) = self.starter_home_fit(c);
        let dy = pocket_ui::ui_art::above_words(c, pocket_ui::ui_art::Art::NoGames, MARGIN, false, EMPTY_ART_TOP - up, 300 - up, 50);
        self.text.draw(c, Face::Title, 50, MARGIN, 300 - up + dy, pal().chalk, "No games yet");
        let max_w = c.w - 2 * MARGIN;
        let lines = self.text.wrap_prose(Face::Body, 28, self.starter_home_intro(), max_w);
        // The first line clears the title (Large on the 720x720 square in Vietnamese ran "Chưa có game nào" into it).
        let clear = lines.first().map_or(0, |l| self.text.lower_under((Face::Title, 50, "No games yet"), (Face::Body, 28, l), 50));
        let mut y = 350 - up + dy + clear;
        for line in &lines {
            self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, line);
            y += pocket_ui::type_scale::line(28, 10);
        }
        let darkos = pocket_ui::device::darkos_port();
        if self.starter_lead() != HomeLead::AddGames && with_own {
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
        // Files in the ROM folders that the shelf leaves out: said here, so the copy doesn't look like it never happened,
        // with Y for Game check (a tap on the line too).
        if let Some(unread) = self.starter_unread_line() {
            y = self.paint_unread_line(c, unread, y, true);
        }
        y += 24;
        self.starter.home_primary_area = None;
        self.starter.home_own_area = None;
        self.starter.home_pack_area = None;
        self.starter.home_media_area = None;
        let busy = self.starter.busy_text();
        if let Some(text) = busy {
            // A job is running (the page was left meanwhile): say so, calmly, instead of offering it again.
            self.text.draw(c, Face::Body, 32, MARGIN, y + 36, pal().chalk, &text);
        } else if darkos {
            self.paint_starter_pills(c, y);
        } else {
            let h = self.paint_starter_pills(c, y);
            // Said before anyone tries: the games come over the internet. Wrapped like the message below: a long note
            // runs off the right edge in German.
            let mut my = y + h + 44;
            if with_note {
                let note = self.starter_home_note();
                let mut ny = y + h + 44;
                for (i, line) in self.text.wrap_prose(Face::Body, 24, &note, max_w).iter().enumerate() {
                    self.text.draw(c, Face::Body, 24, MARGIN, ny, pal().dust, line);
                    ny += pocket_ui::type_scale::line(24, 10);
                    if i > 0 {
                        my += pocket_ui::type_scale::line(24, 10);
                    }
                }
                my += 46;
            }
            if let Some((m, true)) = &self.starter.message {
                let m = m.clone();
                // Wrapped like the lines above: one long line runs off the right edge
                // (German, Large text, 1280x800; monkey run 2026-10-30, seed 8). Where even the fit's last step leaves
                // too little room (a long download error on a short screen in Large text), the lines that fit above the
                // bar, the last ending in "…".
                let room = (pocket_ui::kit::content_bottom(c.h) - 6 - my) / pocket_ui::type_scale::line(26, 10) + 1;
                for line in self.text.wrap_at_most(Face::Body, 26, &m, max_w, room.max(1) as usize) {
                    self.text.draw(c, Face::Body, 26, MARGIN, my, pal().alert, &line);
                    my += pocket_ui::type_scale::line(26, 10);
                }
            }
        }
        if with_hints && darkos {
            // Y Game check as on the other systems (the line said Y, the bar didn't).
            let first = if self.starter_focus() == HomeButton::Media { "Open" } else { "Add games" };
            let mut hints = vec![("A", first), ("START", "Settings")];
            if self.starter_unread_line().is_some() && !self.kids_live() {
                hints.insert(1, ("Y", "Game check"));
            }
            self.paint_hint_row(c, &hints);
        } else if with_hints {
            // Not offered again while it is under way.
            let mut hints: Vec<(&str, &str)> = if self.starter.busy.is_some() {
                vec![("X", "Add games"), ("B", "Look around"), ("START", "Settings")]
            } else if matches!((self.starter_focus(), self.starter_lead()), (HomeButton::AddGames, _) | (HomeButton::Primary, HomeLead::AddGames)) {
                vec![("A", "Add games"), ("B", "Look around"), ("START", "Settings")]
            } else {
                let first = match self.starter_focus() {
                    HomeButton::Media => "Open",
                    HomeButton::Primary if self.starter_home_offline() => "Connect to Wi-Fi",
                    _ => "Get the starter pack",
                };
                vec![("A", first), ("X", "Add games"), ("B", "Look around"), ("START", "Settings")]
            };
            // Files that can't be read: Y opens Game check (the line says so too, should the bar have no room for it).
            if self.starter_unread_line().is_some() && !self.kids_live() {
                hints.insert(hints.len() - 1, ("Y", "Game check"));
            }
            self.paint_hint_row(c, &hints);
        }
    }

    /// B on Home's hint: the look's own shelf with nothing on it, a line saying why, and A to bring the hint back.
    pub(crate) fn paint_empty_home_around(&mut self, c: &mut Canvas, with_hints: bool) {
        match self.theme {
            crate::Theme::Shelf => self.paint_empty_shelf(c),
            // Under the words, which say how tall it can be: painted after them.
            crate::Theme::Cabinet => {}
            crate::Theme::Split | crate::Theme::Big => {}
        }
        let dy = pocket_ui::ui_art::above_words(c, pocket_ui::ui_art::Art::NoGames, MARGIN, false, EMPTY_ART_TOP, 300, 50);
        self.text.draw(c, Face::Title, 50, MARGIN, 300 + dy, pal().chalk, "No games yet");
        let max_w = c.w - 2 * MARGIN;
        let line28 = pocket_ui::type_scale::line(28, 10);
        let intro = self.text.wrap_prose(Face::Body, 28, "Press A for the starter pack or to add your own games.", max_w);
        let clear = intro.first().map_or(0, |l| self.text.lower_under((Face::Title, 50, "No games yet"), (Face::Body, 28, l), 50));
        let mut y = 350 + dy + clear;
        for line in &intro {
            self.text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, line);
            y += line28;
        }
        // An unreadable system list is the likely cause of an empty shelf: said here too.
        if self.system_list_fallback {
            for line in self.text.wrap_prose(Face::Body, 28, SYSTEM_LIST_LINE, max_w) {
                self.text.draw(c, Face::Body, 28, MARGIN, y, pal().chalk, &line);
                y += line28;
            }
        }
        // Files that can't be read stay said after B (the warning vanished with the hint), Y as on the hint.
        let unread = self.starter_unread_line();
        if let Some(line) = unread {
            y = self.paint_unread_line(c, line, y, false);
        }
        if self.theme == crate::Theme::Cabinet {
            self.paint_empty_cabinet(c, y);
        }
        if with_hints {
            let mut hints = vec![("A", "Show the starter pack"), ("START", "Settings")];
            if unread.is_some() && !self.kids_live() {
                hints.insert(1, ("Y", "Game check"));
            }
            self.paint_hint_row(c, &hints);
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
        let hint: &[(&str, &str)] = if self.starter.busy.is_some() {
            // B ends the download (`starter_input`), so it says so.
            &[("B", "Cancel")]
        } else if pocket_ui::device::darkos_port() {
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
    /// is on the card), `offline`, `failed`. `starter-home[:busy|offline|wifi-off|around][:unread]`: Home with no games
    /// (`unread`: with files the shelf can't read).
    pub(crate) fn starter_snapshot(&mut self, state: &str) -> bool {
        let mut parts = state.split(':');
        match parts.next() {
            Some("starter-home") => {
                // Online unless the state says otherwise: the snapshot suite must not depend on the machine's Wi-Fi.
                self.starter.demo_offline = Some(false);
                self.systems.clear();
                self.screen = Screen::Home;
                // `…:unread` anywhere after it: files in the ROM folders the shelf can't read (`library_unread`).
                if state.split(':').any(|p| p == "unread") {
                    self.library_ui.unread = Some(2);
                }
                self.rebuild();
                match parts.next() {
                    Some("busy") => self.starter_fake_busy(),
                    Some("offline") => self.starter.message = Some((Failure::Offline.message(), true)),
                    // A long error from the card (the system's own words after "Couldn't save the game:").
                    Some("disk-error") => self.starter.message = Some((Failure::Disk("Read-only file system (os error 30) while writing /storage/roms/gb/Tobu Tobu Girl (World).gb.part".into()).message(), true)),
                    Some("wifi-off") => self.starter.demo_offline = Some(true),
                    Some("add-games") => self.starter.home_focus = HomeButton::AddGames,
                    Some("media") => self.starter.home_focus = HomeButton::Media,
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

/// Where the pack's games of `system` go on Android (`starter::destination`): `folders` are what the shelf reads. Shared
/// storage takes files by path only with All files access.
fn android_destination(system: &str, folders: &[PathBuf], data: &Path) -> Option<PathBuf> {
    let access = crate::app_android_files::has_files_access();
    starter::destination(system, folders, &data.join(pocket_ui::android_handheld::picked::DIR), own_root(data).as_deref(), |f| access && starter::writable(f))
}

/// The pack's own folder on Android (`starter::OWN_DIR`); None while the shared storage is away.
fn own_root(data: &Path) -> Option<PathBuf> {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    let shared = {
        let _ = data;
        Some(pocket_ui::platform::android::string("diagnosticsPath")).filter(|p| !p.is_empty()).map(PathBuf::from)
    };
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    let shared = Some(data.to_path_buf());
    shared.map(|s| s.join(starter::OWN_DIR))
}

/// A game went into the pack's own folder: it is one of the games folders the view reads from now on, after a restart too.
fn keep_own_folder(game: &Path, data: &Path) {
    if !pocket_ui::device::android_profile() {
        return;
    }
    if let Some(root) = own_root(data).filter(|r| game.starts_with(r)) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        crate::app_android::add_games_folder(&root);
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        pocket_ui::android_first_start::keep_folder(data, &root);
    }
}

/// Home's empty shelf, under the starter pack: how to bring your own games. Android's Add games has no phone page and no
/// file sharing, only the ROMs folders, so it never promises those there.
pub(crate) fn own_games_line(android: bool) -> &'static str {
    if android {
        ANDROID_OWN
    } else if pocket_ui::card_health::image_card() {
        pocket_ui::card_health::IMAGE_CARD_NOTE
    } else if pocket_ui::card_health::games_drive() {
        "Or add your own: pop the card into a PC and copy to the GAMES drive."
    } else if pocket_ui::device::no_own_wifi() {
        // No phone or file sharing without Wi-Fi: Add games shows the second card (or the computer) instead.
        "Or bring your own: Add games shows how."
    } else {
        "Or bring your own from a phone or computer with Add games."
    }
}

/// Android's way in: the ROMs folder, from a computer over USB or with a file manager.
pub(crate) const ANDROID_OWN: &str = "Or bring your own from any folder on this device with Add games.";


#[cfg(test)]
mod tests {
    use super::*;

    /// Android's empty shelf promised the phone page and file sharing, which its Add games doesn't have: its line names
    /// the folders on the device and the Add games button, in every language, never the Linux line's phone or computer.
    #[test]
    fn androids_empty_shelf_promises_only_what_android_has() {
        use pocket_ui::i18n::{tr_in, Lang};
        let line = own_games_line(true);
        assert!(line.contains("folder") && line.contains("Add games") && !line.contains("phone") && !line.contains("computer"), "{line}");
        let linux = own_games_line(false);
        assert!(linux.contains("Add games") && linux != line, "Linux keeps its own line: {linux}");
        for lang in Lang::ALL.into_iter().filter(|l| l.complete() && *l != Lang::En) {
            let (said, linux_said) = (tr_in(lang, line), tr_in(lang, linux));
            assert!(said != line && linux_said != linux, "{lang:?} has both lines: {said} / {linux_said}");
            assert_ne!(said, linux_said, "{lang:?} says the same on Android as on Linux");
            // The button the line points at, in the words the hint bar uses.
            assert!(said.contains(tr_in(lang, "Add games").as_str()), "{lang:?} names the Add games button: {said}");
        }
        assert!(own_games_line(false).contains("Add games"), "Linux keeps its line");
    }

    /// The empty Home's first button always leads somewhere that works: pocket-ui's Wi-Fi page only with a chip of ours and
    /// never on Android, and Add games where the pack can't come. A child gets no Add games.
    #[test]
    fn the_first_button_of_the_empty_home_works_on_every_device() {
        for (android, darkos, kids, chip, offline, want) in [
            (false, false, false, true, false, HomeLead::Pack),
            (false, false, false, true, true, HomeLead::Wifi),
            (false, false, true, true, true, HomeLead::Wifi),
            (false, false, false, false, true, HomeLead::AddGames),
            (false, false, true, false, true, HomeLead::Pack),
            (true, false, false, true, false, HomeLead::Pack),
            (true, false, false, true, true, HomeLead::AddGames),
            (true, false, true, true, true, HomeLead::Pack),
            (false, true, false, true, true, HomeLead::AddGames),
        ] {
            assert_eq!(home_lead(android, darkos, kids, chip, offline), want, "android {android} darkos {darkos} kids {kids} chip {chip} offline {offline}");
        }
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

    #[test]
    fn the_pills_stand_beside_each_other_while_they_fit() {
        assert_eq!(place_pills(&[320, 220], 600), (vec![(0, 0), (340, 0)], 72));
        assert_eq!(place_pills(&[320, 220], 559), (vec![(0, 0), (0, 88)], 160));
        assert_eq!(place_pills(&[320, 220, 260], 600), (vec![(0, 0), (340, 0), (0, 88)], 160));
        assert_eq!(place_pills(&[320, 220, 260], 559), (vec![(0, 0), (0, 88), (240, 88)], 160));
        assert_eq!(place_pills(&[900], 600), (vec![(0, 0)], 72), "one that is too wide still has its row");
    }

    #[test]
    fn empty_home_areas_shift_with_wide_column_and_default_focus_is_primary() {
        let mut ui = StarterUi::default();
        assert_eq!(ui.home_focus, HomeButton::Primary);
        ui.home_primary_area = Some(Area::new(40, 500, 320, 72));
        ui.home_own_area = Some(Area::new(380, 500, 220, 72));
        ui.home_media_area = Some(Area::new(40, 588, 260, 72));
        ui.home_pack_area = Some(Area::new(320, 588, 320, 72));
        ui.shift_home_areas(240);
        assert_eq!(ui.home_pack_area, Some(Area::new(560, 588, 320, 72)));
        assert_eq!(ui.home_primary_area, Some(Area::new(280, 500, 320, 72)));
        assert_eq!(ui.home_own_area, Some(Area::new(620, 500, 220, 72)));
        assert_eq!(ui.home_media_area, Some(Area::new(280, 588, 260, 72)));
    }
}

