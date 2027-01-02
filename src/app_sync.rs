//! Part of the pocket-ui binary: the App's side of `pocket_ui::sync` and `pocket_ui::sync_page`. Settings > Sync,
//! the poller that keeps its status current, and the scan after a game with the small notice it leaves on Home.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::sync::{self, Config, CurlApi, Outcome, Prefs, Problem, Snapshot};
use pocket_ui::sync_page::{rows, Action, Event, SyncPage};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// How long the notice after a game stays on Home.
const NOTE_FOR: Duration = Duration::from_secs(6);
/// A thread that watches files while no game runs (`app_sync_conflicts`, `app_library_sync`): the way to it, and whether
/// a game runs, which is also kept while there is no thread yet (On start begins a game before the start's work).
pub(crate) struct Watch<M> {
    state: Mutex<(Option<mpsc::Sender<M>>, bool)>,
}

impl<M> Watch<M> {
    pub(crate) const fn new() -> Watch<M> {
        Watch { state: Mutex::new((None, false)) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, (Option<mpsc::Sender<M>>, bool)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A game started or ended: remembered, and passed on as `message` when the watcher is there.
    pub(crate) fn playing(&self, on: bool, message: M) {
        let mut state = self.state();
        state.1 = on;
        if let Some(tx) = &state.0 {
            let _ = tx.send(message);
        }
    }

    pub(crate) fn send(&self, message: M) {
        if let Some(tx) = &self.state().0 {
            let _ = tx.send(message);
        }
    }

    /// Takes the watcher's end once and says whether a game runs now: what came before is in the answer, what comes later
    /// in the channel. None: there is a watcher already.
    pub(crate) fn begin(&self, tx: mpsc::Sender<M>) -> Option<bool> {
        let mut state = self.state();
        if state.0.is_some() {
            return None;
        }
        state.0 = Some(tx);
        Some(state.1)
    }

    /// The watcher's thread could not start: nothing is sent, the game is still followed.
    pub(crate) fn gone(&self) {
        self.state().0 = None;
    }
}

/// Whether a look for changes also says that no game runs: after a game, or when none does. A look asked for in the middle
/// of a game (another Pocket's news) must not set the watchers going.
pub(crate) fn game_over(after_game: bool, running: bool) -> bool {
    after_game || !running
}

/// How often the open page asks Syncthing how it is.
const POLL_EVERY: Duration = Duration::from_secs(3);

/// What the App keeps of sync: the choices, the open page, the notice.
pub(crate) struct SyncUi {
    pub prefs: Prefs,
    pub(crate) page: Option<SyncPage>,
    asked: pocket_ui::sync_page::Asked,
    note: Option<(String, Instant)>,
    /// Saves with two versions (`app_sync_conflicts`).
    pub conflicts: super::app_sync_conflicts::ConflictsUi,
    /// Library data merged while a game ran: applied when it ends (`app_library_sync`).
    pub library_waiting: Option<Box<pocket_ui::library_sync::Outcome>>,
}

impl SyncUi {
    pub fn load(data_dir: &Path) -> SyncUi {
        sync::release_leftover_holds();
        let mut prefs = Prefs::load(data_dir);
        // PaperPlane keeps the switch itself.
        if pocket_ui::paperplane::host() && !pocket_ui::proc::mock() {
            use pocket_ui::paperplane::services::{Place, SYNCTHING};
            prefs.enabled = Place::here().enabled(&SYNCTHING);
        }
        SyncUi {
            prefs,
            page: None,
            asked: Default::default(),
            note: None,
            conflicts: super::app_sync_conflicts::ConflictsUi::load(data_dir),
            library_waiting: None,
        }
    }

    fn new_page(&self, ip: Option<String>) -> SyncPage {
        SyncPage::new(self.prefs.clone(), ip, self.asked)
    }

    fn press(&mut self, b: Button) -> Option<Action> {
        let page = self.page.as_mut()?;
        let action = page.press(b, CONFIRM, CANCEL);
        if let Action::SetEnabled(on) = action {
            page.busy = Some(if on { "Turning Syncthing on" } else { "Turning Syncthing off" });
        }
        self.asked = page.asked();
        if action == Action::Close {
            self.page = None;
        }
        Some(action)
    }

    /// Syncthing's answer, for the open page or without one; returns the choices to keep.
    fn answer(&mut self, e: Event) -> Prefs {
        let Some(page) = self.page.as_mut() else {
            // The page was closed before the answer: what went through counts all the same.
            self.asked.answered(&e);
            let mut prefs = self.prefs.clone();
            e.went_through(&mut prefs);
            return prefs;
        };
        page.event(e);
        self.asked = page.asked();
        page.prefs.clone()
    }
}

/// Syncthing as the scan sees it when there is no readable configuration: not running.
struct NoSyncthing;

impl sync::Api for NoSyncthing {
    fn running(&mut self) -> bool {
        false
    }
    fn scan(&mut self, _: &sync::ScanReq) -> Result<(), String> {
        Err("no configuration".into())
    }
    fn peers(&mut self) -> Result<sync::Peers, String> {
        Err("no configuration".into())
    }
    fn outstanding(&mut self, _: &[String]) -> Result<u64, String> {
        Err("no configuration".into())
    }
    fn set_paused(&mut self, _: &str, _: bool) -> Result<(), String> {
        Err("no configuration".into())
    }
    fn add_folder(&mut self, _: &'static sync::Dir) -> Result<(), String> {
        Err("no configuration".into())
    }
}

impl App {
    pub(crate) fn open_sync(&mut self) -> Option<SettingsPage> {
        let mut page = self.sync.get().new_page(pocket_ui::wifi::ip());
        // What the last search found; a new one now, as the page may be opened to look (`app_sync_conflicts`).
        page.waiting = self.sync.get().conflicts.found.len();
        self.sync_conflicts_look(&self.sync.get().prefs, false);
        // Library data merged now too, when it is on.
        self.library_sync_look(&self.sync.get().prefs, false);
        let (alive, proxy, prefs) = (page.alive.clone(), self.proxy.clone(), self.sync.get().prefs.clone());
        // The page reads Syncthing's state now and then while it is open; the UI thread never waits for it.
        std::thread::spawn(move || {
            while alive.load(Ordering::Relaxed) {
                let cfg = Config::read().ok();
                let snap = sync::snapshot(&prefs);
                let _ = proxy.send_event(UserEvent::Sync(Event::Poll {
                    cfg,
                    snap,
                    password: sync::password(),
                    held: sync::held_now(),
                }));
                let until = Instant::now() + POLL_EVERY;
                while alive.load(Ordering::Relaxed) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        self.sync.get_mut().page = Some(page);
        Some(SettingsPage::Sync)
    }

    pub(crate) fn sync_input(&mut self, b: Button) -> Option<SettingsPage> {
        // The saves with two versions, opened from the page's row.
        if self.conflicts_over_sync() {
            self.conflicts_input(b);
            return Some(SettingsPage::Sync);
        }
        match self.sync.get_mut().press(b).unwrap_or(Action::Close) {
            Action::Nothing => {}
            Action::Close => return Some(super::settings_back("Syncthing")),
            Action::SetEnabled(on) => {
                let (proxy, prefs) = (self.proxy.clone(), self.sync.get().prefs.clone());
                std::thread::spawn(move || {
                    let result = if on {
                        sync::switch_on(&prefs).map(Some)
                    } else {
                        sync::disable().map(|()| None)
                    };
                    let _ = proxy.send_event(UserEvent::Sync(Event::Switched { on, result }));
                });
            }
            Action::SetAfterPlay(_) => self.keep_sync_prefs(),
            Action::OpenVersions => self.open_conflicts_all(),
            // Only this choice resumes a pause (`sync::resume_share`); what it does is checked again on the thread.
            Action::Resume(share) => {
                if self.running.is_some() {
                    self.sync_event(Event::Resumed(share, Err(sync::PLAYING.into())));
                } else {
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || {
                        let _ = proxy.send_event(UserEvent::Sync(Event::Resumed(share, sync::resume(share))));
                    });
                }
            }
            Action::SetShare(share, on) => {
                self.keep_sync_prefs();
                if self.sync.get().page.as_ref().is_some_and(|p| p.on()) {
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || {
                        let _ = proxy.send_event(UserEvent::Sync(Event::ShareApplied(share, on, sync::apply_share(share, on))));
                    });
                }
            }
        }
        Some(SettingsPage::Sync)
    }

    /// The page's choices are the saved ones.
    fn keep_sync_prefs(&mut self) {
        // Only a change is written: the page's poller reports every few seconds.
        if let Some(prefs) = self.sync.get().page.as_ref().map(|p| p.prefs.clone()) {
            self.save_sync_prefs(prefs);
        }
    }

    fn save_sync_prefs(&mut self, prefs: Prefs) {
        if prefs != self.sync.get().prefs {
            self.sync.get_mut().prefs = prefs;
            self.sync.get().prefs.save(&self.data_dir);
            // Syncthing or a share switched: what waits for a choice follows (none while it is off), and Library data
            // starts or stops merging.
            self.sync_conflicts_look(&self.sync.get().prefs, false);
            self.library_sync_look(&self.sync.get().prefs, false);
        }
    }

    pub(crate) fn sync_event(&mut self, e: Event) {
        match e {
            Event::AfterGame(outcome) => {
                println!("sync after game: {outcome:?}");
                self.sync.get_mut().note = outcome.notice().map(|text| (text, Instant::now()));
            }
            Event::Conflicts(groups) => self.conflicts_found(groups),
            Event::Kept { original, result } => self.conflict_kept(original, result),
            Event::Library(out) => self.library_merged(out),
            e => {
                let prefs = self.sync.get_mut().answer(e);
                self.save_sync_prefs(prefs);
            }
        }
    }

    /// A game has ended: ask Syncthing to look for the new saves. Spawns a thread and returns; the shelf is
    /// already on its way back and never waits for this.
    pub(crate) fn sync_after_game(&mut self, game: &Path) {
        let prefs = self.sync.get().prefs.clone();
        if self.running.is_none() {
            sync::game_ended();
        }
        // Saves with two versions: looked for again now and once Syncthing has pulled what came meanwhile.
        self.sync_conflicts_look(&prefs, true);
        // Library data: what came while the game ran is applied, and merged again (`app_library_sync`).
        self.library_sync_after_game();
        self.library_sync_look(&prefs, true);
        if !sync::after_game_due(&prefs, game, Path::new(sync::HELD_PATH)) {
            sync::want_held(&prefs, None);
            return;
        }
        let proxy = self.proxy.clone();
        let done = move |outcome: Outcome| {
            let _ = proxy.send_event(UserEvent::Sync(Event::AfterGame(outcome)));
        };
        match Config::read() {
            Ok(cfg) => {
                let api = CurlApi::new(&cfg);
                sync::after_game(prefs, Some(cfg), game.to_path_buf(), api, done);
            }
            Err(_) => {
                sync::after_game(prefs, None, game.to_path_buf(), NoSyncthing, done);
            }
        }
    }

    /// A game starts: the folders it writes (battery saves, states, a standalone emulator's own) are paused until
    /// it ends, so nothing Syncthing brings in meanwhile is overwritten by the game.
    pub(crate) fn sync_game_started(&mut self, system: &str) {
        sync::hold_for_game(&self.sync.get().prefs, system);
        self.sync_conflicts_playing();
        self.library_sync_playing();
    }

    /// Where the page's selection and switches stand: a change is what the menu sounds answer.
    pub(crate) fn sync_row(&self) -> Option<(usize, bool, bool, [bool; 7])> {
        self.sync
            .loaded()?
            .page
            .as_ref()
            .map(|p| (p.sel, p.on(), p.prefs.after_play, sync::Share::ALL.map(|s| p.prefs.shared(s))))
    }

    /// The small line on Home after a game: "Saves synced".
    pub(crate) fn sync_note(&self) -> Option<String> {
        // Painted on Home: never waits for sync's state (read after the first frame, `startup::Later`).
        self.sync.loaded()?.note.as_ref().filter(|(_, at)| at.elapsed() < NOTE_FOR).map(|(text, _)| text.clone())
    }

    /// Something of sync's moves on screen: the switch is working. The still confirmation has its own expiry timer.
    pub(crate) fn sync_note_active(&self) -> bool {
        self.sync.loaded().and_then(|s| s.page.as_ref()).is_some_and(|p| p.busy.is_some() || p.resuming.is_some())
    }

    /// The still confirmation changes only when it expires.
    pub(crate) fn sync_note_wake(&mut self, now: Instant) -> Option<Instant> {
        let end = self.sync.loaded()?.note.as_ref()?.1 + NOTE_FOR;
        if now >= end {
            self.sync.get_mut().note = None;
            self.request_redraw();
            None
        } else {
            Some(end)
        }
    }

    /// `:offline`: on, but Syncthing waits for the network (PaperPlane).
    ///
    /// `--snapshot sync[:off|:nowifi|:on|:busy|:open|:bios|:library|:conflicts|:conflicts-list|:conflicts-card]` draws the page with made-up
    /// data, for checking the layout (`conflicts…`: two saves with two versions, `App::sync_conflicts_snapshot`). The paused
    /// rows: `:paused-ours` (the battery saves, paused by pocket-ui), `:paused-unknown` (GameCube & Wii, not by pocket-ui),
    /// `:resuming`, `:resume-failed`, `:paused-offline` (Syncthing not answering: no Resume).
    pub(crate) fn sync_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("sync") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let mode = parts.next().unwrap_or_default();
        let row: Option<usize> = parts.next().and_then(|r| r.parse().ok());
        let mut prefs = Prefs {
            enabled: !matches!(mode, "off" | "nowifi" | ""),
            ..Prefs::default()
        };
        if mode == "bios" {
            prefs.bios = true;
        }
        // Library data shared, its row selected.
        if mode == "library" {
            prefs.library = true;
        }
        // "nowifi": off and without an address, the line that says to connect first under the text.
        let mut page = SyncPage::new(prefs, (mode != "nowifi").then(|| "192.0.2.57".into()), Default::default());
        if page.prefs.enabled {
            let xml = include_str!("fixtures/syncthing-pocket.xml");
            page.cfg = Config::parse(xml).ok();
            page.password = Some("maple-river-stone-482".into());
            let peers = sync::Peers {
                configured: 2,
                connected: if mode == "waiting" { 0 } else { 1 },
            };
            page.snap = Some(Snapshot {
                running: true,
                peers,
                outstanding: if mode == "syncing" { 3 } else { 0 },
                offline: false,
            });
        }
        if mode == "offline" {
            page.snap = Some(Snapshot { offline: true, ..Snapshot::default() });
            page.ip = None;
        }
        if mode == "busy" {
            page.prefs.enabled = false;
            page.busy = Some("Turning Syncthing on");
        }
        if mode == "open" {
            page.cfg = Config::parse(include_str!("fixtures/syncthing-rocknix.xml")).ok();
        }
        let paused_share = match mode {
            "paused-ours" => Some(sync::Share::Saves),
            "paused-unknown" | "resuming" | "resume-failed" | "paused-offline" => Some(sync::Share::Dolphin),
            _ => None,
        };
        if let Some(share) = paused_share {
            let cfg = page.cfg.get_or_insert_with(|| Config::parse(include_str!("fixtures/syncthing-pocket.xml")).unwrap());
            for d in share.dirs() {
                cfg.folders.retain(|f| f.id != d.id);
                cfg.folders.push(sync::Folder { id: d.id.into(), label: d.label.into(), path: d.path.into(), paused: true });
            }
            if mode == "paused-ours" {
                page.held = vec!["pocket-saves".into()];
            }
            if mode == "paused-offline" {
                page.snap = Some(Snapshot::default());
            }
            if mode == "resuming" {
                page.resuming = Some(share);
            }
            if mode == "resume-failed" {
                page.error = Some(sync::PLAYING.into());
            }
        }
        // "sync:on:<row>" selects a row.
        page.sel = match (mode, row) {
            (_, Some(row)) => row.min(rows().len() - 1),
            (_, None) if paused_share.is_some() => rows().iter().position(|r| Some(*r) == paused_share.map(pocket_ui::sync_page::Row::Share)).unwrap_or(0),
            ("bios", _) => rows().len() - 1,
            ("library", _) => rows().iter().position(|r| *r == pocket_ui::sync_page::Row::Share(sync::Share::Library)).unwrap_or(0),
            _ => 0,
        };
        self.sync.get_mut().page = Some(page);
        self.settings_page = Some(SettingsPage::Sync);
        if let Some(what) = mode.strip_prefix("conflicts") {
            self.sync_conflicts_snapshot(what.trim_start_matches('-'));
        }
        true
    }

    pub(crate) fn paint_sync(&mut self, c: &mut Canvas) {
        if self.conflicts_over_sync() {
            return self.paint_conflicts(c);
        }
        let Some(page) = self.sync.get_mut().page.take() else { return };
        c.clear(pal().void);
        // Rows a little tighter than other pages' 54 px: nine of them leave room for the device ID and the web interface
        // (taller with Settings → Text size, where the list scrolls instead).
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(49, 34), 34u32);
        self.sheet_header(c, "Syncthing");
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        // The details under the list keep their room above the hints: with larger text (Settings → Text size) the
        // list shows fewer rows and scrolls, with a bar at the edge.
        let need = DETAILS_H + 6 * pocket_ui::type_scale::grow(28);
        // Three rows at the least; two on 1024x768 with the largest text, where the details under them must stay over the hint bar.
        let least = if pocket_ui::kit::short_screen(c.h) { 2 } else { 3 };
        // Over the hints and over the foot's explanation in two lines, which stands higher than the flat hint bar's top
        // (18.11.2026: the login line ran into it in Large text).
        let two_lines_top = pocket_ui::kit::footer_baseline(c.h) - pocket_ui::type_scale::line(pocket_ui::kit::SMALL, 10) - pocket_ui::type_scale::px(pocket_ui::kit::SMALL) as i32 * 4 / 5;
        let visible = ((((pocket_ui::kit::hint_bar_top(c.h)).min(two_lines_top) - 10 - need - 14 - top) / row).max(least) as usize).min(rows().len());
        let first = super::window_start(page.sel, visible, rows().len());
        if rows().len() > visible {
            let track = visible as i32 * row;
            pocket_ui::kit::scrollbar(c, top, track, first, visible, rows().len());
        }
        for (i, r) in rows().iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            // The label leaves the value its room: a long name next to a long value ("GameCube- & Wii-Spielspeicher" and
            // "Wird fortgesetzt", German at 1024x768 in Large text) is cut with "…" before it runs into it.
            // The selected switch between its ‹ › (Left/Right switch it, 0.5.1), Versions' angle drawn (`kit::row_value`).
            let value = page.value(*r);
            let value = if i == page.sel && page.switch_is(*r).is_some() { format!("‹ {value} ›") } else { value };
            let value_w = self.text.width(Face::Body, font, &value);
            let name = &self.text.fit(Face::Body, font, r.label(), right - pad - 2 * NU_BTN_PAD - value_w - 24);
            if i == page.sel {
                let w = self.text.width(Face::Body, font, name) + 2 * NU_BTN_PAD;
                // On a 480-line screen the rows are 24 px apart: the pill keeps 2 px above and below, not 4.
                let m = if row < 40 { 2 } else { 4 };
                pocket_ui::retro::pill(c, pad, y + m, right - pad, row - 2 * m, (row - 2 * m) / 2, pal().band);
                pocket_ui::retro::select(c, pad, y + m, w, row - 2 * m, (row - 2 * m) / 2, pal().select);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            // The switch row is the status of the service; the recommended shares are marked.
            pocket_ui::kit::row_value_in(c, &mut self.text, font, right - NU_BTN_PAD, base, &value, (pal().text, pal().text));
        }
        self.hits.list(page.sel, rows().len(), 0.0, row as f32);

        // "Two versions" opens only when something waits for a choice; with nothing waiting A does nothing, and says nothing.
        // The foot first: where its explanation starts is where the details must end (two lines of it on a 1024-wide screen, the
        // Brick: "Connect to Wi-Fi first" ran into them).
        let hints: &[(&str, &str)] = match page.row() {
            pocket_ui::sync_page::Row::Versions if page.waiting() == 0 => &[("B", "Back")],
            pocket_ui::sync_page::Row::Versions => &[("B", "Back"), ("A", "Open")],
            // A paused share row: A still shares or stops sharing, X resumes (docs/SYNC-OWNERSHIP.md).
            _ if page.can_resume() => &[("B", "Back"), ("A", "Change"), ("X", "Resume")],
            _ => &[("B", "Back"), ("A", "Change")],
        };
        let y0 = top + visible as i32 * row + 14;
        let pill_x = c.w - NU_PAD - pocket_ui::kit::pill_width(&mut self.text, (c.w, c.h), hints);
        // The explanation under the details is one line where a second one would stand over the login line (1280x720 in
        // Large text, whatever the language): the login is what the page is for, the explanation is cut with "…".
        let g = |px: u32| pocket_ui::type_scale::grow(px) * 7 / 10;
        let d6 = g(44) + g(24) + g(37) + pocket_ui::type_scale::grow(37) + g(24) + g(37) + g(28);
        // (Its login line is 47 px higher on such a screen, `paint_sync_details`.)
        let lines = if page.on() && c.h < 768 && y0 + 314 + d6 - 47 + 6 > two_lines_top { 1 } else { 2 };
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, page.describe(page.row()), lines, pal().text);
        let foot = pocket_ui::kit::footer_reserved_top(c.h, lines);
        self.paint_sync_details(c, &page, y0, foot, pill_x);
        self.sync.get_mut().page = Some(page);
    }

    /// Below the list: the status, then (when it is on) the device ID with its QR code and the web interface.
    fn paint_sync_details(&mut self, c: &mut Canvas, page: &SyncPage, y0: i32, foot: i32, pill_x: i32) {
        // Each line a little lower than the one before with larger text: by the part of its type's growth above the
        // baseline (`d1` .. `d6`, all 0 in Normal).
        let g = |px: u32| pocket_ui::type_scale::grow(px) * 7 / 10;
        let d1 = g(44);
        let d2 = d1 + g(24);
        let d3 = d2 + g(37);
        let id_step = pocket_ui::type_scale::line(37, 5);
        let d4 = d3 + pocket_ui::type_scale::grow(37) + g(24);
        let d5 = d4 + g(37);
        let d6 = d5 + g(28);
        let left = NU_PAD + NU_BTN_PAD;
        let right = c.w - NU_PAD - NU_BTN_PAD;
        let label = |app: &mut App, c: &mut Canvas, y: i32, s: &str| {
            app.text.draw(c, Face::Body, 24, left, y, pal().dust, s);
        };
        // Status. Off, under 768 lines (the Smart Pro's 720), without its label and 24 higher: the third paragraph kept its end.
        // On, the same: without its label, 24 higher, and the lines under it a little closer (`tight`), so the explanation at
        // the foot keeps its two lines over 720 lines in Large text.
        let lift = if c.h < 768 { 24 } else { 0 };
        let tight = c.h < 768;
        let (id_step, up_id, up_web, up_url, up_login) = if tight { (id_step - 5, lift + 6, lift + 11, lift + 17, lift + 23) } else { (id_step, 0, 0, 0, 0) };
        if lift == 0 {
            label(self, c, y0 + 20, "Status");
        }
        let busy = page.busy.or(page.resuming.map(|_| "Resuming"));
        // An error is cut to the room it has: left of the QR code while Syncthing is on, and at the size it is drawn at.
        let room = right - left - if page.on() { 260 + 16 } else { 0 };
        let (px, status, color) = match (&page.error, busy) {
            (Some(e), _) => {
                let (px, line) = self.text.fit_sizes(Face::Title, &[44, 37, 30], e, room);
                (px, line, pal().alert)
            }
            (None, Some(b)) => (44, format!("{b}{}", ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize)), pal().dust),
            (None, None) => (44, sync::status_line(page.on(), page.snap.as_ref()), if page.on() { pal().chalk } else { pal().dust }),
        };
        // Where the label's reach below its line and the state's above it would meet (the 720x720 square's page: "Trạng
        // thái" over "Tắt"), the state and everything under it go down by the difference (`Text::step_under`; 0 where the
        // ink already clears, the Latin layouts don't move).
        let lower = if lift == 0 {
            let (label, shown) = (self.text.translated("Status").to_string(), self.text.translated(&status).to_string());
            // This page draws the state without `cjk_rise`: the step asked for is the design's own.
            let (design, rise) = (44 + d1, self.text.cjk_rise(Face::Title, px, &shown));
            self.text.step_under((Face::Body, 24, &label), (Face::Title, px, &shown), design - rise, 6) - design
        } else {
            0
        };
        let (d1, d2, d3, d4, d5, d6) = (d1 + lower, d2 + lower, d3 + lower, d4 + lower, d5 + lower, d6 + lower);
        self.text.draw(c, Face::Title, px, left, y0 + 64 + d1 - lift, color, &status);

        if !page.on() {
            let lines = [
                "Syncthing keeps your saves and save states the same on your computer, phone and other handhelds.",
                "Turn it on, then add this Pocket in Syncthing on your other device: scan the QR code or type the device ID.",
                "Nothing leaves the Pocket until you pair a device. BIOS stays home unless you share it.",
            ];
            let mut y = y0 + 110 + d1 + g(26) - lift;
            // Above the hints' line (and the Wi-Fi line under them when there is one); with larger text the last
            // paragraph that reaches it is shortened with "…".
            // Under 768 lines (the Smart Pro's 720) the lines and paragraphs closer, so the last one keeps its end.
            let tight = c.h < 768;
            let step = pocket_ui::type_scale::line(26, if tight { 4 } else { 8 });
            let gap = if tight { 0 } else { 10 };
            let bottom = (pocket_ui::kit::hint_bar_top(c.h)).min(foot) - 10 - if page.ip.is_none() { step + 10 + step / 2 } else { 0 };
            for l in lines {
                let room = if y > bottom { 0 } else { ((bottom - y) / step + 1) as usize };
                for line in self.text.wrap_prose_at_most(Face::Body, 26, l, right - left, room) {
                    self.text.draw(c, Face::Body, 26, left, y, pal().dust, &line);
                    y += step;
                }
                y += gap;
            }
            if page.ip.is_none() {
                // Smaller, or without the way there, where it would run off the screen (German at 1024 wide, the Brick).
                let full = "Connect to Wi-Fi first (Settings › Connections › Wi-Fi).";
                let line = if pocket_ui::device::no_wifi_chip() { pocket_ui::device::NEEDS_NETWORK }
                    else if self.text.width(Face::Body, 25, full) <= right - left { full } else { "Connect to Wi-Fi first." };
                let (px, line) = self.text.fit_sizes(Face::Body, &[28, 25], line, right - left);
                self.text.draw(c, Face::Body, px, left, y + 10, pal().alert, &line);
            }
            return;
        }

        // Device ID: two lines of four groups, with the QR code at the right.
        let qr = 260;
        let qx = right - qr;
        label(self, c, y0 + 104 + d2 - lift, "Device ID");
        match page.cfg.as_ref() {
            Some(cfg) if !cfg.device_id.is_empty() => {
                let groups: Vec<&str> = cfg.device_id.split('-').collect();
                // Left of the QR code, whatever the screen's width and the text's size (1024x768 in Large text: the end of
                // each line ran under the code).
                let id_room = qx - 16 - left;
                for (i, line) in groups.chunks(4).enumerate() {
                    let (px, line) = self.text.fit_sizes(Face::Title, &[37, 34, 31, 28], &line.join("-"), id_room);
                    self.text.draw(c, Face::Title, px, left, y0 + 146 + d3 - up_id + i as i32 * id_step, pal().chalk, &line);
                }
                paint_qr(c, qx, y0 + 4, qr, &cfg.device_id);
            }
            _ => {
                self.text.draw(c, Face::Title, 37, left, y0 + 146 + d3 - up_id, pal().dust, "Waiting for Syncthing");
            }
        }
        // Web interface
        label(self, c, y0 + 232 + d4 - up_web, "Web interface (to pair from a computer)");
        let url = page.cfg.as_ref().map_or_else(
            || format!("https://{}:{}", page.ip.as_deref().unwrap_or("<device address>"), sync::GUI_PORT),
            |cfg| cfg.gui_url(page.ip.as_deref()),
        );
        self.text.draw(c, Face::Title, 37, left, y0 + 274 + d5 - up_url, pal().chalk, &url);
        // The login is what the config says; the password is ours only when the user is (ROCKNIX's script logs in as root).
        let user = page.cfg.as_ref().map_or(sync::GUI_USER, |cfg| cfg.gui_user.as_str());
        let password = if user == sync::GUI_USER {
            page.password.as_deref().unwrap_or("(not set yet)")
        } else {
            "root's password"
        };
        let login = format!("User {user}   Password {password}");
        let problems = page.problems();
        // With larger text (Settings → Text size) the last line can run into the hints: a problem then takes the
        // login's line, and the note about the certificate is left out.
        let (login_y, note_y) = (y0 + 314 + d6 - up_login, y0 + 352 + d6 + g(24) - up_login);
        // The foot's explanation counts too: two lines of it stand higher than the hints.
        let last = if note_y > (pocket_ui::kit::hint_bar_top(c.h)).min(foot) - 10 { login_y } else { note_y };
        if last == note_y || problems.is_empty() {
            // Where it stands in the hint bar's band (1280x720 in Large text), it ends left of the bar, smaller as far as
            // 24 px, whole where it can be (the password is what it is for); else it is cut with "…" where it is wider than
            // the page (a long password).
            let room = if login_y + 8 > pocket_ui::kit::hint_bar_top(c.h) {
                pill_x - 24 - left
            } else {
                right - left
            };
            let (px, login) = self.text.fit_sizes(Face::Body, &[28, 26, 24], &login, room);
            self.text.draw(c, Face::Body, px, left, login_y, pal().chalk, &login);
        }
        if let Some(p) = problems.first() {
            let msg = match p {
                Problem::NoPassword => "The web interface has no password. Turn Syncthing off and on again.",
                Problem::RocknixLogin => "The web interface uses ROCKNIX's login (root). Turn Syncthing off and on again to secure it.",
                Problem::ClearText => "The web interface is not encrypted. Turn Syncthing off and on again.",
            };
            // Left of the hint bar where it stands in the bar's band (as the login line does).
            let room = if last + 8 > pocket_ui::kit::hint_bar_top(c.h) { pill_x - 24 - left } else { right - left };
            // A step smaller before it is cut, and then at a word (never "…to sec…").
            let (px, msg) = self.text.fit_sizes(Face::Body, &[24, 22, 20], msg, room);
            self.text.draw(c, Face::Body, px, left, last, pal().alert, &msg);
        } else if last == note_y {
            // Within the page, a step smaller before it is cut at a word (the flat hint bar left it room more often and the
            // German line in Retro Pixelify ran off the right edge, 18.11.2026).
            let note = "Your browser will warn about the certificate: that is Syncthing's own, accept it once.";
            let (px, note) = self.text.fit_sizes(Face::Body, &[24, 22, 20], note, right - left);
            self.text.draw(c, Face::Body, px, left, note_y, pal().dust, &note);
        }
    }
}

/// The details under the Sync list, from the list's end to the baseline of the login line (Normal sizes).
const DETAILS_H: i32 = 314;

/// A QR code of `data`, `size` pixels square including a white margin; dark modules in black (`kit::qr`).
pub(crate) fn paint_qr(c: &mut Canvas, x: i32, y: i32, size: i32, data: &str) {
    pocket_ui::kit::qr(c, x, y, size, data, 2, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the watcher knows at the end: the answer of `begin`, then what the channel brings.
    fn known(begin: Option<bool>, rx: &mpsc::Receiver<bool>) -> bool {
        rx.try_iter().last().unwrap_or(begin.expect("the first to begin"))
    }

    /// A game may start before the watcher is there (On start), after it, or be over again: the watcher always knows.
    #[test]
    fn a_watcher_begins_with_the_game_of_now() {
        // (before the watcher, after it began)
        for (before, after) in [
            (&[][..], &[][..]),
            (&[true], &[]),
            (&[true, false], &[]),
            (&[], &[true]),
            (&[true], &[false]),
            (&[true, false, true], &[false, true]),
        ] {
            let watch: Watch<bool> = Watch::new();
            before.iter().for_each(|on| watch.playing(*on, *on));
            let (tx, rx) = mpsc::channel();
            let begin = watch.begin(tx);
            after.iter().for_each(|on| watch.playing(*on, *on));
            let runs = after.last().or(before.last()).copied().unwrap_or(false);
            assert_eq!(known(begin, &rx), runs, "{before:?} then {after:?}");

            // A second one is turned away and the first still hears.
            let (tx, second) = mpsc::channel();
            assert_eq!(watch.begin(tx), None);
            watch.playing(!runs, !runs);
            assert_eq!((rx.try_recv().ok(), second.try_recv().ok()), (Some(!runs), None));

            // Without its thread the next to begin still knows.
            watch.gone();
            watch.playing(runs, runs);
            let (tx, rx) = mpsc::channel();
            assert_eq!(known(watch.begin(tx), &rx), runs);
        }
    }

    /// A look for changes in the middle of a game (another Pocket's news) sets no watcher going.
    #[test]
    fn a_look_in_the_middle_of_a_game_ends_no_game() {
        for (after_game, running, over) in [(false, true, false), (false, false, true), (true, false, true), (true, true, true)] {
            assert_eq!(game_over(after_game, running), over, "after a game {after_game}, one runs {running}");
        }
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use pocket_ui::sync::Share;
    use pocket_ui::sync_page::Row;

    fn at(ui: &mut SyncUi, row: Row) {
        ui.page.as_mut().unwrap().sel = rows().iter().position(|r| *r == row).unwrap();
    }

    /// The work under way took the choices along when it began: a share changed meanwhile would only look changed.
    #[test]
    fn closing_the_page_does_not_end_the_wait_for_syncthing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ui = SyncUi::load(dir.path());
        ui.prefs = Prefs::default();
        let states = Row::Share(Share::States);
        for closed_at_the_answer in [false, true] {
            ui.prefs.enabled = false;
            ui.page = Some(ui.new_page(None));
            assert_eq!(ui.press(CONFIRM), Some(Action::SetEnabled(true)));
            assert_eq!((ui.press(CANCEL), ui.page.is_none()), (Some(Action::Close), true));

            ui.page = Some(ui.new_page(None));
            assert_eq!(ui.page.as_ref().unwrap().busy, Some("Turning Syncthing on"), "the page says so again");
            for row in [Row::Switch, states] {
                at(&mut ui, row);
                assert_eq!(ui.press(CONFIRM), Some(Action::Nothing), "{row:?}");
            }
            assert_eq!(ui.page.as_ref().unwrap().value(states), "Shared");

            if closed_at_the_answer {
                ui.press(CANCEL);
            }
            ui.prefs = ui.answer(Event::Switched { on: true, result: Ok(None) });
            assert!(ui.prefs.enabled && ui.prefs.shared(Share::States));
            ui.page = Some(ui.new_page(None));
            at(&mut ui, states);
            assert_eq!(ui.press(CONFIRM), Some(Action::SetShare(Share::States, false)), "free again");
            // The same for a share on its way.
            ui.press(CANCEL);
            ui.page = Some(ui.new_page(None));
            at(&mut ui, states);
            assert_eq!((ui.press(CONFIRM), ui.page.as_ref().unwrap().value(states).as_str()), (Some(Action::Nothing), "..."));
            ui.prefs = ui.answer(Event::ShareApplied(Share::States, false, Err("no".into())));
            assert_eq!((ui.page.as_ref().unwrap().value(states).as_str(), ui.prefs.shared(Share::States)), ("Shared", true));
        }
    }
}
