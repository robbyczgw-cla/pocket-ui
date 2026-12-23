//! Binary side of the in-game table reader (`pocket_ui::game_table`, `pocket_ui::game_table_view`).
//!
//! Opens from the pause menu's "Manual & notes" row (when the game has a manual, guide or note) or from
//! Pause -> Options -> "Manual & notes" (always available so a player can start a note at any time).
//! Local PDF extraction, ScreenScraper fetches, text guide reads, and manual JPEG decodes all run on
//! background threads so the pause menu never freezes. Bookmarks and handheld note edits merge atomically
//! with disk state on save/close so notes written on the phone over `/table` are never overwritten.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use pocket_ui::game_table::{self, ManualSource, Tab};
use pocket_ui::game_table_view::{Action, GuideLoadError, ManualInitial, TableView};
use pocket_ui::gfx::Canvas;
use pocket_ui::image::Image;
use pocket_ui::pad::Button;
use pocket_ui::screenscraper::manual::{self as manual, Fetched};

use super::{App, MainItem, Page, Running, UserEvent, CANCEL, CONFIRM};

/// Where B in the table reader returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Back {
    Main,
    Options { sel: usize },
}

/// Async updates from manual fetching, local PDF extraction, guide loading, or page decoding.
#[derive(Debug)]
pub(crate) enum TableEvent {
    ManualOpened { generation: u64, result: manual::Opened },
    ManualProgress { generation: u64, bytes: u64 },
    ManualPage { generation: u64, index: usize, img: Option<Arc<Image>> },
    GuideLoaded { generation: u64, request: u64, index: usize, result: Result<Vec<String>, GuideLoadError> },
}

/// Live state held inside `QuickMenu` while `Page::Table` is open.
pub(crate) struct TableSession {
    pub view: TableView,
    pub system: String,
    pub rom: PathBuf,
    saved_manual_page: usize,
    cancel: Arc<AtomicBool>,
    decoding: HashSet<usize>,
    generation: u64,
    back: Back,
}

static TABLE_DECODING: AtomicUsize = AtomicUsize::new(0);
static TABLE_GEN: AtomicUsize = AtomicUsize::new(1);

fn lang() -> String {
    format!("{:?}", pocket_ui::i18n::current()).to_lowercase()
}

impl App {
    /// Checks whether the running game already has a manual, guide or note for the pause menu's main page.
    pub(crate) fn table_row_at_open(&self, run: &Running) -> (bool, &'static str) {
        let listed = self.game_manual_listed_for(&run.system, &run.path);
        let bundle = game_table::discover(&self.data_dir, &run.system, &run.path, &lang(), listed);
        (bundle.has_content(), bundle.summary())
    }

    /// Opens the in-game table reader for the currently running game without blocking on PDF extraction or guide reads.
    pub(crate) fn open_table(&mut self, back: Back) {
        let Some(run) = self.running.as_ref() else { return };
        let (system, rom, title) = (run.system.clone(), run.path.clone(), run.name.clone());
        let listed = self.game_manual_listed_for(&system, &rom);
        let bundle = game_table::discover(&self.data_dir, &system, &rom, &lang(), listed);
        let saved_manual_page = bundle.state.manual_page;

        // Only read already-cached pages synchronously; uncached local PDFs and ScreenScraper downloads run on a worker.
        let cached_pages = bundle
            .manual
            .as_ref()
            .and_then(|src| game_table::resolve_cached_manual_pages(&self.data_dir, &system, &rom, src));
        let manual_source = bundle.manual.clone();
        let manual_init = if let Some(pages) = cached_pages {
            ManualInitial::Pages(pages)
        } else {
            match manual_source.as_ref() {
                Some(ManualSource::LocalPdf(_)) => ManualInitial::PreparingLocalPdf,
                Some(ManualSource::ScreenScraperListed) => ManualInitial::FetchingScreenScraper,
                Some(ManualSource::TooLarge) => ManualInitial::TooLarge,
                Some(ManualSource::Cached(_)) | None => ManualInitial::None,
            }
        };
        let phone_url = self.web_table_url();

        let generation = TABLE_GEN.fetch_add(1, Ordering::Relaxed) as u64;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut view = TableView::open(&title, bundle, manual_init.clone(), phone_url);

        match (&manual_init, manual_source) {
            (ManualInitial::PreparingLocalPdf, Some(ManualSource::LocalPdf(pdf_path))) => {
                if self.pictures.sync {
                    let opened = game_table::open_local_pdf(&self.data_dir, &system, &rom, &pdf_path, &|| false);
                    Self::table_manual_opened(&mut view, opened, saved_manual_page);
                } else {
                    let (proxy, data_dir, sys, rom_path, cancel_flag) = (self.proxy.clone(), self.data_dir.clone(), system.clone(), rom.clone(), cancel.clone());
                    std::thread::spawn(move || {
                        pocket_ui::web::lower_priority();
                        // Continue (or Close) sets `cancel`: the extraction and its memory end with the reader.
                        let stop = || cancel_flag.load(Ordering::Relaxed) || pocket_ui::background_io::cancelled();
                        let result = game_table::open_local_pdf(&data_dir, &sys, &rom_path, &pdf_path, &stop);
                        let _ = proxy.send_event(UserEvent::Table(TableEvent::ManualOpened { generation, result }));
                    });
                }
            }
            (ManualInitial::FetchingScreenScraper, Some(ManualSource::ScreenScraperListed)) => {
                if self.pictures.sync {
                    let net = pocket_ui::romm_net::system();
                    let opened = manual::open(net.as_ref(), &self.data_dir, &system, &rom, &lang(), false, &|| false, &|_| {});
                    Self::table_manual_opened(&mut view, opened, saved_manual_page);
                } else {
                    let (proxy, data_dir, sys, rom_path, cancel_flag) = (self.proxy.clone(), self.data_dir.clone(), system.clone(), rom.clone(), cancel.clone());
                    let l = lang();
                    std::thread::spawn(move || {
                        pocket_ui::web::lower_priority();
                        let net = pocket_ui::romm_net::system();
                        let stop = || cancel_flag.load(Ordering::Relaxed) || pocket_ui::background_io::cancelled();
                        let last = std::sync::Mutex::new(None::<std::time::Instant>);
                        let progress_proxy = proxy.clone();
                        let progress = move |bytes: u64| {
                            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
                            if last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(150)) {
                                *last = Some(std::time::Instant::now());
                                let _ = progress_proxy.send_event(UserEvent::Table(TableEvent::ManualProgress { generation, bytes }));
                            }
                        };
                        let online = pocket_ui::wifi::ip().is_some();
                        let result = manual::open(net.as_ref(), &data_dir, &sys, &rom_path, &l, online, &stop, &progress);
                        let _ = proxy.send_event(UserEvent::Table(TableEvent::ManualOpened { generation, result }));
                    });
                }
            }
            _ => {}
        }

        let Some(menu) = self.menu.as_mut() else { return };
        menu.table = Some(TableSession {
            view,
            system,
            rom,
            saved_manual_page,
            cancel,
            decoding: HashSet::new(),
            generation,
            back,
        });
        menu.page = Page::Table;
        self.table_load_active_guide();
        self.table_manual_decode();
        self.request_redraw();
    }

    /// Loads the active text guide on a background thread (or synchronously for snapshot renders).
    fn table_load_active_guide(&mut self) {
        let Some((generation, request, index, path)) = self
            .menu
            .as_ref()
            .and_then(|m| m.table.as_ref())
            .and_then(|s| s.view.active_guide_to_load().map(|(req, idx, p)| (s.generation, req, idx, p)))
        else {
            return;
        };
        if self.pictures.sync {
            if let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()) {
                session.view.load_active_guide_sync();
            }
            return;
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            pocket_ui::web::lower_priority();
            let result = match game_table::read_guide_text(&path) {
                Ok(text) => Ok(text.split('\n').map(str::to_string).collect()),
                Err(e) if e.to_string().contains("too large") => Err(GuideLoadError::TooLarge),
                Err(_) => Err(GuideLoadError::Failed),
            };
            let _ = proxy.send_event(UserEvent::Table(TableEvent::GuideLoaded { generation, request, index, result }));
        });
    }

    fn table_manual_opened(view: &mut TableView, result: manual::Opened, saved_page: usize) {
        match result {
            manual::Opened::Pages(pages) => view.set_manual_pages(pages, saved_page),
            manual::Opened::Offline => view.manual_failed("Needs Wi-Fi: the manual comes from ScreenScraper"),
            manual::Opened::Ended(Ok(Fetched::Nothing | Fetched::Saved(_))) => view.manual_failed("ScreenScraper has no manual for this game after all"),
            manual::Opened::Ended(Ok(Fetched::Unreadable)) => view.manual_failed("This manual can't be read here"),
            manual::Opened::Ended(Ok(Fetched::NoAnswer)) => view.manual_failed("No answer from ScreenScraper. Try again later"),
            manual::Opened::Ended(Ok(Fetched::Stopped)) => {}
            manual::Opened::Ended(Err(why)) => view.manual_failed(why.message()),
        }
    }

    /// Starts decoding the manual pages wanted by the table reader's manual view.
    pub(crate) fn table_manual_decode(&mut self) {
        let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()) else { return };
        for (index, path) in session.view.manual_wanted() {
            if session.decoding.len() >= pocket_ui::manual_view::KEEP || TABLE_DECODING.load(Ordering::Acquire) >= pocket_ui::manual_view::KEEP {
                break;
            }
            if !session.decoding.insert(index) {
                continue;
            }
            if self.pictures.sync {
                let img = pocket_ui::manual_view::decode(&path).map(Arc::new);
                session.decoding.remove(&index);
                match img {
                    Some(img) => session.view.manual_decoded(index, img),
                    None => session.view.manual_broken_page(index),
                }
                continue;
            }
            let (proxy, generation) = (self.proxy.clone(), session.generation);
            TABLE_DECODING.fetch_add(1, Ordering::AcqRel);
            std::thread::spawn(move || {
                pocket_ui::web::lower_priority();
                let img = pocket_ui::manual_view::decode(&path).map(Arc::new);
                TABLE_DECODING.fetch_sub(1, Ordering::AcqRel);
                let _ = proxy.send_event(UserEvent::Table(TableEvent::ManualPage { generation, index, img }));
            });
        }
    }

    /// Merges only changed session fields with the latest disk state so notes edited on `/table` are preserved.
    fn save_table_session(&self, session: &mut TableSession) {
        let update = session.view.session_update();
        if update.is_empty() {
            return;
        }
        match game_table::apply_session_update(&self.data_dir, &session.system, &session.rom, &update) {
            Ok(merged) => session.view.mark_saved(&merged),
            Err(e) => eprintln!("game_table: failed to save state: {e}"),
        }
    }

    pub(crate) fn table_input(&mut self, b: Button) {
        let action = {
            let Some(menu) = self.menu.as_mut() else { return };
            let Some(session) = menu.table.as_mut() else {
                menu.page = Page::Main;
                return;
            };
            session.view.press(b, CONFIRM, CANCEL)
        };
        match action {
            Action::Nothing => {}
            Action::Changed => {
                self.table_manual_decode();
                self.request_redraw();
            }
            Action::LoadGuide(_) => {
                self.table_load_active_guide();
                self.request_redraw();
            }
            Action::NoteSaved => {
                if let Some(mut session) = self.menu.as_mut().and_then(|m| m.table.take()) {
                    self.save_table_session(&mut session);
                    if let Some(menu) = self.menu.as_mut() {
                        menu.table = Some(session);
                    }
                }
                self.live_guide_invalidate();
                self.refresh_table_menu_row();
                self.request_redraw();
            }
            Action::Close => {
                let back = if let Some(mut session) = self.menu.as_mut().and_then(|m| m.table.take()) {
                    session.cancel.store(true, Ordering::Relaxed);
                    if session.view.dirty {
                        self.save_table_session(&mut session);
                    }
                    session.back
                } else {
                    Back::Main
                };
                self.refresh_table_menu_row();
                if let Some(menu) = self.menu.as_mut() {
                    match back {
                        Back::Main => {
                            menu.page = Page::Main;
                            menu.sel = menu.items().iter().position(|i| *i == MainItem::Table).unwrap_or(0);
                        }
                        Back::Options { sel } => menu.page = Page::Options { sel },
                    }
                }
                self.request_redraw();
            }
        }
    }

    fn refresh_table_menu_row(&mut self) {
        let Some(run) = self.running.as_ref() else { return };
        let (has, summary) = self.table_row_at_open(run);
        if let Some(menu) = self.menu.as_mut() {
            menu.table_row = has;
            menu.table_summary = summary;
        }
    }

    pub(crate) fn table_event(&mut self, e: TableEvent) {
        match e {
            TableEvent::ManualOpened { generation, result } => {
                let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()).filter(|s| s.generation == generation) else { return };
                let saved_page = session.saved_manual_page;
                Self::table_manual_opened(&mut session.view, result, saved_page);
                self.table_manual_decode();
                self.request_redraw();
            }
            TableEvent::ManualProgress { generation, bytes } => {
                if let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()).filter(|s| s.generation == generation) {
                    if let Some(m) = session.view.manual.as_mut() {
                        m.loaded = bytes;
                    }
                    self.request_redraw();
                }
            }
            TableEvent::ManualPage { generation, index, img } => {
                let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()).filter(|s| s.generation == generation) else {
                    self.table_manual_decode();
                    return;
                };
                session.decoding.remove(&index);
                match img {
                    Some(img) => session.view.manual_decoded(index, img),
                    None => session.view.manual_broken_page(index),
                }
                self.table_manual_decode();
                self.request_redraw();
            }
            TableEvent::GuideLoaded { generation, request, index, result } => {
                let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()).filter(|s| s.generation == generation) else { return };
                session.view.set_guide_loaded(request, index, result);
                self.request_redraw();
            }
        }
    }

    pub(crate) fn paint_table(&mut self, c: &mut Canvas) {
        let Some(menu) = self.menu.as_mut() else { return };
        let Some(session) = menu.table.as_mut() else {
            c.clear(0x101010);
            return;
        };
        session.view.paint(c, &mut self.text, &mut self.hits);
    }

    /// `--snapshot table-menu` or `--snapshot table:<manual|guide|notes|phone>[:edit|:<downs>]` for visual verification.
    pub(crate) fn table_snapshot(&mut self, state: &str) {
        let Some(run) = self.running.as_ref() else { return };
        let (_has, summary) = self.table_row_at_open(run);
        if state == "table-menu" {
            if let Some(m) = self.menu.as_mut() {
                m.table_row = true;
                m.table_summary = summary;
                m.saved = None;
                m.sel = m.items().iter().position(|i| *i == MainItem::Table).unwrap_or(0);
            }
            return;
        }
        self.open_table(Back::Main);
        let mut parts = state.split(':').skip(1);
        let tab_name = parts.next().unwrap_or("");
        let extra = parts.next().unwrap_or("");
        if let Some(session) = self.menu.as_mut().and_then(|m| m.table.as_mut()) {
            match tab_name {
                "manual" => {
                    session.view.select_tab(Tab::Manual);
                }
                "guide" => {
                    session.view.select_tab(Tab::Guide);
                }
                "notes" => {
                    session.view.select_tab(Tab::Notes);
                    if extra == "edit" {
                        session.view.start_note_edit();
                    }
                }
                "phone" => {
                    if session.view.phone_url.is_none() {
                        session.view.phone_url = Some("http://192.0.2.42/table".into());
                        if !session.view.tabs.contains(&Tab::Phone) {
                            session.view.tabs.push(Tab::Phone);
                        }
                    }
                    session.view.select_tab(Tab::Phone);
                }
                _ => {}
            }
        }
        if tab_name == "manual" {
            self.table_manual_decode();
        }
        if let Ok(downs) = extra.parse::<usize>() {
            for _ in 0..downs {
                self.table_input(Button::Down);
            }
        }
    }
}
