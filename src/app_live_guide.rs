//! Binary side of the Linux dual-screen live map and strategy guide reader (`pocket_ui::live_guide`,
//! `pocket_ui::live_guide_view`).
//!
//! Runs inside the `pocket-ui-second` Wayland window (`no_focus` untouched) on dual-screen Linux handhelds
//! such as the RG DS Plus while a one-screen game plays on the upper screen:
//! - Background worker thread (`live-guide-decode`) at idle priority with a strict 2-image [`ImageLruCache`]
//!   (24 MiB ceiling on 1 GB devices) so decoding maps or walkthroughs never stalls the UI or OOMs an emulator.
//! - Schema-v2 bookmark persistence with 1.5 s touch-idle debounce (`DIRTY_DEBOUNCE_MS`) plus immediate flush
//!   on tab/map/page switch, pause menu open, Screen Off, and game exit.
//! - True 0 Hz idle when no touch drag, fling decay, or async decode is active.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use pocket_ui::game_table::{self, GuideKind, ManualSource, Tab};
use pocket_ui::gfx::Canvas;
use pocket_ui::image::Image;
use pocket_ui::live_guide::{DecodeTier, ImageDecodeError, ImageLruCache, WalkthroughDoc, DIRTY_DEBOUNCE_MS};
use pocket_ui::live_guide_view::{LiveGuideView, TouchOutcome};
use pocket_ui::lower_deck::LowerPlayMode;
use pocket_ui::screenscraper::manual::Kept;
use pocket_ui::touch::TouchEvent;

use super::{App, UserEvent};

static LIVE_GUIDE_GEN: AtomicU64 = AtomicU64::new(1);

/// Async worker events delivered to the main event loop for the lower-screen live reader.
pub(crate) enum LiveGuideEvent {
    Discovered {
        generation: u64,
        system: String,
        rom: PathBuf,
        title: String,
        bundle: Box<game_table::TableBundle>,
        manual_pages: Vec<PathBuf>,
    },
    MapDecoded {
        generation: u64,
        path: PathBuf,
        tier: DecodeTier,
        result: Result<Arc<Image>, ImageDecodeError>,
    },
    ManualDecoded {
        generation: u64,
        page: usize,
        tier: DecodeTier,
        result: Result<Arc<Image>, ImageDecodeError>,
    },
    GuideLoaded {
        generation: u64,
        path: PathBuf,
        result: Result<WalkthroughDoc, bool>,
    },
}

impl std::fmt::Debug for LiveGuideEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LiveGuideEvent::Discovered { generation, system, rom, .. } => {
                f.debug_struct("LiveGuideDiscovered").field("generation", generation).field("system", system).field("rom", rom).finish()
            }
            LiveGuideEvent::MapDecoded { generation, path, tier, .. } => {
                f.debug_struct("MapDecoded").field("generation", generation).field("path", path).field("tier", tier).finish()
            }
            LiveGuideEvent::ManualDecoded { generation, page, tier, .. } => {
                f.debug_struct("ManualDecoded").field("generation", generation).field("page", page).field("tier", tier).finish()
            }
            LiveGuideEvent::GuideLoaded { generation, path, .. } => {
                f.debug_struct("GuideLoaded").field("generation", generation).field("path", path).finish()
            }
        }
    }
}

/// Cached lower-screen live guide state for the currently running game.
/// Caching `Empty` and `Discovering` per `(system, rom)` guarantees that games without guides or maps
/// never trigger repeated synchronous ROM-directory scans on the UI thread across event-loop ticks.
#[derive(Default)]
pub(crate) enum LiveGuideSlot {
    #[default]
    Idle,
    /// Discovery is running off the UI thread for `(system, rom)` under `generation`.
    Discovering { system: String, rom: PathBuf, generation: u64 },
    /// `(system, rom)` has already been probed and has no guides, maps, manual pages, or notes.
    Empty { system: String, rom: PathBuf },
    /// Active live guide reader session with its decode worker.
    Active(Box<LiveGuideSession>),
}

impl LiveGuideSlot {
    /// True when this slot already covers `(system, rom)` (either discovering, cached empty, or active).
    pub(crate) fn matches_game(&self, system: &str, rom: &Path) -> bool {
        match self {
            LiveGuideSlot::Idle => false,
            LiveGuideSlot::Discovering { system: s, rom: r, .. }
            | LiveGuideSlot::Empty { system: s, rom: r } => s == system && r == rom,
            LiveGuideSlot::Active(sess) => sess.system == system && sess.rom == rom,
        }
    }

    pub(crate) fn active(&self) -> Option<&LiveGuideSession> {
        match self {
            LiveGuideSlot::Active(sess) => Some(sess),
            _ => None,
        }
    }

    pub(crate) fn active_mut(&mut self) -> Option<&mut LiveGuideSession> {
        match self {
            LiveGuideSlot::Active(sess) => Some(sess),
            _ => None,
        }
    }

    pub(crate) fn has_live_content(&self) -> bool {
        self.active().is_some_and(|s| s.view.state.has_live_content())
    }

    pub(crate) fn take_active(&mut self) -> Option<Box<LiveGuideSession>> {
        match std::mem::replace(self, LiveGuideSlot::Idle) {
            LiveGuideSlot::Active(sess) => Some(sess),
            _ => None,
        }
    }

    /// Synchronizes cache state for `(system, rom)` invoking `start_probe` only on a cache miss.
    pub(crate) fn sync_for_game<F>(&mut self, system: &str, rom: &Path, start_probe: F) -> bool
    where
        F: FnOnce(&mut LiveGuideSlot),
    {
        if !self.matches_game(system, rom) {
            start_probe(self);
        }
        self.has_live_content()
    }
}

enum DecodeRequest {
    Map { path: PathBuf, tier: DecodeTier },
    Manual { page: usize, path: PathBuf, tier: DecodeTier },
    Guide { path: PathBuf, kind: GuideKind },
}

/// Active lower-screen live guide session for one running one-screen game on Linux dual-screen.
pub(crate) struct LiveGuideSession {
    pub system: String,
    pub rom: PathBuf,
    pub view: LiveGuideView,
    pub opened_at: Instant,
    last_fling_tick: Option<Instant>,
    generation: u64,
    tx: Option<mpsc::Sender<DecodeRequest>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Path/tier currently requested on the worker so duplicate requests are suppressed.
    inflight_map: Option<(PathBuf, DecodeTier)>,
    inflight_manual: Option<(usize, DecodeTier)>,
    inflight_guide: Option<PathBuf>,
    small_memory: bool,
}

impl LiveGuideSession {
    fn now_ms(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.opened_at).as_millis() as u64
    }

    fn request_missing(&mut self) {
        let Some(tx) = self.tx.as_ref() else { return };
        if let Some((path, tier)) = self.view.needed_map_decode() {
            let key = (path.clone(), tier);
            if self.inflight_map.as_ref() != Some(&key) {
                self.inflight_map = Some(key);
                self.view.state.pending_decode = true;
                let _ = tx.send(DecodeRequest::Map { path, tier });
            }
        }
        if let Some((page, path, tier)) = self.view.needed_manual_decode() {
            let key = (page, tier);
            if self.inflight_manual != Some(key) {
                self.inflight_manual = Some(key);
                self.view.state.pending_decode = true;
                let _ = tx.send(DecodeRequest::Manual { page, path, tier });
            }
        }
        if let Some((path, kind)) = self.view.needed_guide_load() {
            if self.inflight_guide.as_ref() != Some(&path) {
                self.inflight_guide = Some(path.clone());
                self.view.state.pending_decode = true;
                let _ = tx.send(DecodeRequest::Guide { path, kind });
            }
        }
    }

    fn flush_bookmarks(&mut self, data_dir: &Path) {
        if !self.view.state.is_dirty() {
            return;
        }
        let update = self.view.state.session_update();
        if update.is_empty() {
            self.view.state.mark_flushed();
            return;
        }
        if let Err(err) = game_table::apply_session_update(data_dir, &self.system, &self.rom, &update) {
            eprintln!("live guide: could not save bookmark: {err}");
        } else {
            self.view.state.mark_flushed();
        }
    }
}

impl Drop for LiveGuideSession {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn live_lang() -> String {
    format!("{:?}", pocket_ui::i18n::current()).to_lowercase()
}

fn cached_manual_paths(data_dir: &Path, system: &str, rom: &Path, src: Option<&ManualSource>) -> Vec<PathBuf> {
    let Some(src) = src else { return Vec::new() };
    let Some(pages) = game_table::resolve_cached_manual_pages(data_dir, system, rom, src) else {
        return Vec::new();
    };
    pages
        .into_iter()
        .filter_map(|k| match k {
            Kept::Jpeg(p, _, _) => Some(p),
            Kept::Other => None,
        })
        .collect()
}

impl App {
    /// True when the lower screen should stay `Power::Lit` while a one-screen game runs on Linux dual-screen.
    /// Synchronizes (`open` / `close`) `self.live_guide` with the currently running game and `self.lower_play`.
    pub(crate) fn live_guide_sync(&mut self, now: Instant) -> bool {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            let _ = now;
            return false;
        }
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        {
            let Some(run) = self.running.as_ref().filter(|r| !r.is_app()) else {
                self.live_guide_close();
                return false;
            };
            let key = pocket_ui::second_screen::running_key(&run.system, run.hosted());
            if pocket_ui::second_screen::emulator_owns_both(key) || !self.second_screen_chosen() || self.kids_live() {
                self.live_guide_close();
                return false;
            }
            match self.lower_play {
                LowerPlayMode::Off => {
                    self.live_guide_close();
                    false
                }
                LowerPlayMode::ConsoleDesk => {
                    self.live_guide_close();
                    true
                }
                LowerPlayMode::ManualNotes => {
                    if !self.live_guide.matches_game(&run.system, &run.path) {
                        let (sys, rom, title) = (run.system.clone(), run.path.clone(), run.name.clone());
                        self.live_guide_open(&sys, &rom, &title, now);
                    }
                    self.live_guide.has_live_content()
                }
            }
        }
    }

    /// True when the live reader should paint into the second window instead of the console deck.
    pub(crate) fn live_guide_active(&self) -> bool {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return false;
        }
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        {
            self.running.is_some()
                && self.lower_play == LowerPlayMode::ManualNotes
                && self.live_guide.has_live_content()
        }
    }

    /// True when the live reader is running for the current game but the player tapped `Off`
    /// (lower panel dark; a touch wakes it right back to the saved spot).
    pub(crate) fn live_guide_is_screen_off(&self) -> bool {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return false;
        }
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        {
            self.running.is_some()
                && self.lower_play == LowerPlayMode::ManualNotes
                && self.live_guide.active().is_some_and(|s| s.view.state.screen_off && !s.view.state.tabs.is_empty())
        }
    }

    /// Starts asynchronous guide/map discovery off the UI thread for `(system, rom)`.
    /// Empty results are cached per game in [`LiveGuideSlot::Empty`] so subsequent event-loop ticks
    /// perform zero filesystem scans until the game changes or guide/note content is updated.
    pub(crate) fn live_guide_open(&mut self, system: &str, rom: &Path, title: &str, _now: Instant) {
        self.live_guide_close();
        let listed = self.game_manual_listed_for(system, rom);
        let generation = LIVE_GUIDE_GEN.fetch_add(1, Ordering::Relaxed);
        self.live_guide = LiveGuideSlot::Discovering {
            system: system.to_string(),
            rom: rom.to_path_buf(),
            generation,
        };
        let data_dir = self.data_dir.clone();
        let lang = live_lang();
        let sys = system.to_string();
        let rom_buf = rom.to_path_buf();
        let title_buf = title.to_string();
        let proxy = self.proxy.clone();
        let spawn = std::thread::Builder::new()
            .name("live-guide-discover".into())
            .spawn(move || {
                pocket_ui::web::lower_priority();
                let bundle = game_table::discover(&data_dir, &sys, &rom_buf, &lang, listed);
                let manual_pages = cached_manual_paths(&data_dir, &sys, &rom_buf, bundle.manual.as_ref());
                let _ = proxy.send_event(UserEvent::LiveGuide(LiveGuideEvent::Discovered {
                    generation,
                    system: sys,
                    rom: rom_buf,
                    title: title_buf,
                    bundle: Box::new(bundle),
                    manual_pages,
                }));
            });
        if spawn.is_err() {
            // Fall back to empty cache rather than spinning on every tick if thread spawn failed.
            self.live_guide = LiveGuideSlot::Empty {
                system: system.to_string(),
                rom: rom.to_path_buf(),
            };
        }
    }

    /// Installs a discovered live-guide bundle (caching `Empty` when the game has no reading content,
    /// or launching the bounded 2-image LRU decode worker when content exists).
    fn live_guide_install_discovered(
        &mut self,
        generation: u64,
        system: String,
        rom: PathBuf,
        title: String,
        bundle: game_table::TableBundle,
        manual_pages: Vec<PathBuf>,
        now: Instant,
    ) {
        let matches = matches!(
            &self.live_guide,
            LiveGuideSlot::Discovering { system: s, rom: r, generation: g }
                if *g == generation && *s == system && *r == rom
        );
        if !matches {
            return;
        }
        let still_running = self
            .running
            .as_ref()
            .is_some_and(|r| !r.is_app() && r.system == system && r.path == rom)
            && self.lower_play == LowerPlayMode::ManualNotes;
        if !still_running {
            self.live_guide = LiveGuideSlot::Idle;
            return;
        }
        let view = LiveGuideView::open(&title, &bundle, manual_pages);
        if view.state.tabs.is_empty() {
            self.live_guide = LiveGuideSlot::Empty { system, rom };
            return;
        }
        // Protect 1 GB Linux handhelds (RG DS Plus) with a strict 2-image / 24 MiB decoded cache ceiling.
        let small_memory = pocket_ui::device::current().model == Some(pocket_ui::device::Model::RgDsPlus)
            || pocket_ui::second_screen::Panels::current().is_some();
        let (tx, rx) = mpsc::channel::<DecodeRequest>();
        let proxy = self.proxy.clone();
        let worker = std::thread::Builder::new()
            .name("live-guide-decode".into())
            .spawn(move || {
                pocket_ui::web::lower_priority();
                let mut cache = if small_memory {
                    ImageLruCache::new_small_memory()
                } else {
                    ImageLruCache::default()
                };
                while let Ok(req) = rx.recv() {
                    match req {
                        DecodeRequest::Map { path, tier } => {
                            let result = cache.get_or_load(&path, tier, small_memory);
                            if proxy
                                .send_event(UserEvent::LiveGuide(LiveGuideEvent::MapDecoded {
                                    generation,
                                    path,
                                    tier,
                                    result,
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                        DecodeRequest::Manual { page, path, tier } => {
                            let result = cache.get_or_load(&path, tier, small_memory);
                            if proxy
                                .send_event(UserEvent::LiveGuide(LiveGuideEvent::ManualDecoded {
                                    generation,
                                    page,
                                    tier,
                                    result,
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                        DecodeRequest::Guide { path, kind } => {
                            let result = match game_table::read_guide_text(&path) {
                                Ok(text) => Ok(WalkthroughDoc::from_guide_file(kind, &text)),
                                Err(err) if err.kind() == std::io::ErrorKind::FileTooLarge => Err(true),
                                Err(_) => Err(false),
                            };
                            if proxy
                                .send_event(UserEvent::LiveGuide(LiveGuideEvent::GuideLoaded {
                                    generation,
                                    path,
                                    result,
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })
            .ok();
        let mut session = LiveGuideSession {
            system,
            rom,
            view,
            opened_at: now,
            last_fling_tick: None,
            generation,
            tx: worker.as_ref().map(|_| tx),
            worker,
            inflight_map: None,
            inflight_manual: None,
            inflight_guide: None,
            small_memory,
        };
        session.request_missing();
        self.live_guide = LiveGuideSlot::Active(Box::new(session));
        self.second_screen_tick(now);
        self.second_redraw();
    }

    /// Flushes dirty bookmarks, tears down any active worker, and clears any cached empty discovery result.
    pub(crate) fn live_guide_close(&mut self) {
        if let Some(mut session) = self.live_guide.take_active() {
            session.flush_bookmarks(&self.data_dir);
        }
    }

    /// Invalidates cached guide/map discovery (including cached empty results) after guide/note edits.
    pub(crate) fn live_guide_invalidate(&mut self) {
        self.live_guide_close();
    }

    /// Flushes dirty bookmarks immediately (called when opening the pause menu or turning the screen off).
    pub(crate) fn live_guide_flush_now(&mut self) {
        let data_dir = self.data_dir.clone();
        if let Some(session) = self.live_guide.active_mut() {
            session.flush_bookmarks(&data_dir);
        }
    }

    /// Handles an asynchronous discovery/decode/load event from the live-guide workers.
    pub(crate) fn live_guide_event(&mut self, ev: LiveGuideEvent) {
        if let LiveGuideEvent::Discovered { generation, system, rom, title, bundle, manual_pages } = ev {
            self.live_guide_install_discovered(generation, system, rom, title, *bundle, manual_pages, Instant::now());
            return;
        }
        let Some(session) = self.live_guide.active_mut() else { return };
        match ev {
            LiveGuideEvent::MapDecoded { generation, path, tier, result } if generation == session.generation => {
                if session.inflight_map.as_ref() == Some(&(path.clone(), tier)) {
                    session.inflight_map = None;
                }
                session.view.deliver_map_image(&path, tier, result);
                self.second_redraw();
            }
            LiveGuideEvent::ManualDecoded { generation, page, tier, result } if generation == session.generation => {
                if session.inflight_manual == Some((page, tier)) {
                    session.inflight_manual = None;
                }
                session.view.deliver_manual_image(page, tier, result);
                self.second_redraw();
            }
            LiveGuideEvent::GuideLoaded { generation, path, result } if generation == session.generation => {
                if session.inflight_guide.as_ref() == Some(&path) {
                    session.inflight_guide = None;
                }
                session.view.deliver_guide_doc(&path, result);
                self.second_redraw();
            }
            _ => {}
        }
    }

    /// Advances fling animation and debounced bookmark persistence. Returns `None` at 0 Hz idle!
    pub(crate) fn live_guide_tick(&mut self, now: Instant) -> Option<Instant> {
        let data_dir = self.data_dir.clone();
        let Some(session) = self.live_guide.active_mut() else { return None };
        let now_ms = session.now_ms(now);
        let mut wake: Option<Instant> = None;

        if session.view.state.scroll.is_animating() {
            let dt = session
                .last_fling_tick
                .map_or(0.016, |prev| now.saturating_duration_since(prev).as_secs_f32());
            session.last_fling_tick = Some(now);
            if session.view.tick_fling(dt, now_ms) {
                self.second_redraw();
            }
            if let Some(s) = self.live_guide.active() {
                if s.view.state.scroll.is_animating() {
                    wake = Some(now + Duration::from_millis(16));
                }
            }
        } else {
            session.last_fling_tick = None;
        }

        if let Some(session) = self.live_guide.active_mut() {
            if session.view.state.is_dirty() {
                if session.view.state.should_flush(now_ms) {
                    session.flush_bookmarks(&data_dir);
                } else {
                    let flush_at = now + Duration::from_millis(DIRTY_DEBOUNCE_MS);
                    wake = Some(wake.map_or(flush_at, |w| w.min(flush_at)));
                }
            }
        }
        wake
    }

    /// Handles a touch event on the lower panel while the live guide is active (or woken from `Off`).
    pub(crate) fn live_guide_touch(&mut self, ev: TouchEvent, x: f32, y: f32) -> bool {
        let now = Instant::now();
        // Tapping the dark lower panel wakes the reader right back at its saved position.
        if self.live_guide_is_screen_off() {
            if ev.phase == pocket_ui::touch::Phase::Up {
                if let Some(session) = self.live_guide.active_mut() {
                    session.view.state.set_screen_off(false);
                    session.request_missing();
                }
                self.second_screen_tick(now);
                self.second_redraw();
            }
            return true;
        }
        if !self.live_guide_active() {
            return false;
        }
        let data_dir = self.data_dir.clone();
        let outcome = {
            let Some(session) = self.live_guide.active_mut() else { return false };
            let now_ms = session.now_ms(now);
            let out = session.view.touch(ev.phase, x, y, now_ms);
            match out {
                TouchOutcome::NeedDecode => {
                    session.request_missing();
                    session.flush_bookmarks(&data_dir);
                }
                TouchOutcome::FlushNow | TouchOutcome::ScreenOff => {
                    session.flush_bookmarks(&data_dir);
                }
                _ => {}
            }
            out
        };
        match outcome {
            TouchOutcome::None => {}
            TouchOutcome::Redraw | TouchOutcome::FlushNow | TouchOutcome::NeedDecode => {
                self.second_redraw();
            }
            TouchOutcome::ScreenOff => {
                self.second_screen_tick(now);
            }
            TouchOutcome::ResumeGame => {
                if self.menu.is_some() && self.second_pause_in_front() {
                    self.resume_game(None);
                }
            }
        }
        true
    }

    /// Paints the active live guide into the lower screen's canvas.
    pub(crate) fn paint_live_guide(&mut self, c: &mut Canvas, panel: (u32, u32), paused: bool) {
        let Some(session) = self.live_guide.active_mut() else { return };
        let logical = (c.w.max(1) as u32, c.h.max(1) as u32);
        let text = &mut self.text;
        pocket_ui::type_scale::on_second_display(logical, panel, || {
            session.view.paint(c, text, paused);
        });
        let _ = session.small_memory;
    }

    /// `--snapshot second:live:<system>:<name>[:tab=<map|guide|manual|notes>][:zoom=<1.0..4.0>][:paused]`:
    /// renders the lower-screen live reader synchronously for visual QA and regression tests.
    pub(crate) fn live_guide_snapshot(&mut self, parts: &[&str], c: &mut Canvas) {
        let system = parts.get(1).copied().unwrap_or_default();
        let name_q = parts.get(2).map(|n| n.to_lowercase()).unwrap_or_default();
        let found = self.systems.iter().position(|s| s.name == system).and_then(|s| {
            let g = self.systems[s]
                .games
                .iter()
                .position(|g| g.name.to_lowercase().contains(&name_q))?;
            self.card_game(super::Item::Game(s, g))
        });
        let (title, rom) = found
            .map(|(_, t, p)| (t, p))
            .unwrap_or_else(|| (name_q.clone(), self.data_dir.join(format!("{name_q}.sfc"))));

        let bundle = game_table::discover(&self.data_dir, system, &rom, &live_lang(), false);
        let manual_pages = cached_manual_paths(&self.data_dir, system, &rom, bundle.manual.as_ref());
        let mut view = LiveGuideView::open(&title, &bundle, manual_pages);

        let mut paused = false;
        for opt in parts.iter().skip(3) {
            if *opt == "paused" {
                paused = true;
            } else if let Some(t) = opt.strip_prefix("tab=") {
                let want = match t {
                    "map" => Some(Tab::Map),
                    "guide" => Some(Tab::Guide),
                    "manual" => Some(Tab::Manual),
                    "notes" => Some(Tab::Notes),
                    _ => None,
                };
                if let Some(tab) = want {
                    view.state.select_tab(tab, 0);
                }
            } else if let Some(z) = opt.strip_prefix("zoom=") {
                if let Ok(val) = z.parse::<f32>() {
                    view.state.map_viewport.zoom = val.clamp(1.0, 4.0);
                    view.state.manual_viewport.zoom = val.clamp(1.0, 4.0);
                }
            }
        }

        // Synchronously load the active asset using the bounded 2-image LRU cache.
        let mut cache = ImageLruCache::new_small_memory();
        if let Some((path, tier)) = view.needed_map_decode() {
            let res = cache.get_or_load(&path, tier, true);
            view.deliver_map_image(&path, tier, res);
        }
        if let Some((page, path, tier)) = view.needed_manual_decode() {
            let res = cache.get_or_load(&path, tier, true);
            view.deliver_manual_image(page, tier, res);
        }
        if let Some((path, kind)) = view.needed_guide_load() {
            let res = match game_table::read_guide_text(&path) {
                Ok(txt) => Ok(WalkthroughDoc::from_guide_file(kind, &txt)),
                Err(err) if err.kind() == std::io::ErrorKind::FileTooLarge => Err(true),
                Err(_) => Err(false),
            };
            view.deliver_guide_doc(&path, res);
        }

        let panel = (c.w.max(1) as u32, c.h.max(1) as u32);
        let text = &mut self.text;
        pocket_ui::type_scale::on_second_display(panel, panel, || {
            view.paint(c, text, paused);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_guide_discovery_is_cached_per_game_and_invalidated_on_change() {
        let mut slot = LiveGuideSlot::default();
        let rom_a = PathBuf::from("/roms/snes/NoGuidesA.sfc");
        let rom_b = PathBuf::from("/roms/snes/NoGuidesB.sfc");
        let mut probes = 0usize;

        // 50 consecutive event-loop ticks on a game with no guides must probe only ONCE.
        for _ in 0..50 {
            let live = slot.sync_for_game("snes", &rom_a, |s| {
                probes += 1;
                *s = LiveGuideSlot::Empty { system: "snes".into(), rom: rom_a.clone() };
            });
            assert!(!live);
        }
        assert_eq!(probes, 1, "empty discovery result must be cached across ticks");

        // Switching to a different game invalidates the cache and probes once for game B.
        for _ in 0..50 {
            let live = slot.sync_for_game("snes", &rom_b, |s| {
                probes += 1;
                *s = LiveGuideSlot::Empty { system: "snes".into(), rom: rom_b.clone() };
            });
            assert!(!live);
        }
        assert_eq!(probes, 2, "switching games must probe once for the new game and cache it");

        // An in-flight async discovery for game B must also suppress duplicate probes across ticks.
        slot = LiveGuideSlot::Discovering { system: "snes".into(), rom: rom_b.clone(), generation: 7 };
        for _ in 0..20 {
            slot.sync_for_game("snes", &rom_b, |_| {
                probes += 1;
            });
        }
        assert_eq!(probes, 2, "in-flight discovery must not spawn duplicate scans on subsequent ticks");

        // Explicit invalidation (e.g. player saved a note or edited content) triggers a fresh probe.
        slot.take_active(); // transitions to Idle
        let _ = slot.sync_for_game("snes", &rom_b, |s| {
            probes += 1;
            *s = LiveGuideSlot::Empty { system: "snes".into(), rom: rom_b.clone() };
        });
        assert_eq!(probes, 3, "invalidation must trigger a fresh probe on the next tick");
    }
}
