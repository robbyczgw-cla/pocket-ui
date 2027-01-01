//! Part of the pocket-ui binary: the game list from the cache at start and the scan after the first frame
//! (`pocket_ui::library_cache`, docs/ARCHITECTURE.md "Start"). The first frame shows the list the last scan found;
//! once it is on screen, a thread reads the folders again and sends a list back only when it differs. That list is
//! swapped in the way Add games does it (`finish_setup`), at a moment when nothing on screen holds a game or system
//! by its place in the list (no game, no game card or console page, no menu, no search, no Curator page; the other
//! Settings pages count from the list as they open or paint, so a list read again after "Show again" is in them at
//! once, `settings_page_holds_games`), with the selection kept on the same game or system. Nothing of this runs on the UI thread but the comparison of the selection.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use pocket_ui::library::{self, System};
use pocket_ui::library_cache::{self, Key, Rescan, Start};
use pocket_ui::shelf::Item;

use super::{App, Screen, SettingsPage, UserEvent};

/// What happens with the list after the first frame.
#[derive(Debug, Default)]
pub(crate) enum AfterStart {
    /// Nothing (the cache is off, or the list couldn't be read).
    #[default]
    Nothing,
    /// The list came from the cache: read the folders again.
    Rescan,
    /// The list was read from the folders: write the cache (key as it was before the read).
    Store(Key),
}

/// Counts what the shelf leaves unread (`library::unread_count`) and tells the app (`LibraryUnread`, no rise): Home's empty
/// page says it. Reads every ROM folder: on a thread only.
fn say_unread(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, es_systems: &std::path::Path) {
    let count = pocket_ui::background_io::job(|| pocket_ui::library::all_systems(es_systems).map_or(0, |c| pocket_ui::library::unread_count(&c)));
    let _ = proxy.send_event(match count {
        Some(count) => UserEvent::LibraryUnread { count, rose: false },
        None => UserEvent::LibraryScanDeferred,
    });
}

/// The file in the data folder with the count of unread things the last look counted, so a new start tells only a rise.
pub(crate) const UNREAD_KNOWN: &str = "library-unread-known";

/// The count the last run left in [`UNREAD_KNOWN`], if any.
pub(crate) fn known_unread(data_dir: &std::path::Path) -> Option<usize> {
    std::fs::read_to_string(data_dir.join(UNREAD_KNOWN)).ok()?.trim().parse().ok()
}

/// Whether a look that counts `n` unread things is worth a word: more than were known (`before` is that count plus one, 0 for
/// nothing known), and no game arrived with it (a copy that is still coming in is not a fault).
pub(crate) fn unread_rose(before: usize, n: usize, added: usize) -> bool {
    added == 0 && n > 0 && before < n + 1
}

#[derive(Default)]
pub(crate) struct LibraryUi {
    pub after_start: AfterStart,
    pub system_list_check_due: bool,
    /// The cache key most recently read or written.
    pub key: Option<Key>,
    /// A rescan runs (on its thread).
    rescanning: Arc<AtomicBool>,
    /// A changed list that waits for a moment it can be swapped in (`library_apply_pending`).
    pub(crate) pending: Option<Vec<System>>,
    /// Unread things (disc games missing a file, folders no system reads) the last look counted; None until one ran.
    pub unread: Option<usize>,
    /// The same count as the rescan thread saw it last, plus one (0: not yet), to tell a rise from what was known.
    unread_seen: Arc<AtomicUsize>,
    /// True when startup scanned folders before `library::names_ready` was enabled, so the first completed
    /// `identify` pass should refresh the shelf if any cached title differs from the raw filename.
    pub scanned_without_known_names: bool,
}

impl LibraryUi {
    /// From what the start's library thread read.
    pub fn from_start(start: &Start, enabled: bool) -> LibraryUi {
        let (after_start, key) = match start {
            Start::Cached { key, .. } => (AfterStart::Rescan, Some(key.clone())),
            Start::Scanned { key: Some(k), .. } if enabled => (AfterStart::Store(k.clone()), None),
            Start::Scanned { .. } => (AfterStart::Nothing, None),
        };
        let scanned_without_known_names = matches!(start, Start::Scanned { .. }) && !library::names_are_ready();
        LibraryUi { after_start, key, scanned_without_known_names, ..Default::default() }
    }
}

/// Whether `old` and `fresh` contain the exact same systems, display names, and game paths in order:
/// metadata-only updates (emulator choices or regional parts across an app version jump) still update
/// `App::systems`, without forcing Curator and Search to rebuild their full catalog indexes.
pub(crate) fn catalog_content_same(old: &[System], fresh: &[System]) -> bool {
    old.len() == fresh.len()
        && old.iter().zip(fresh).all(|(a, b)| {
            a.name == b.name
                && a.fullname == b.fullname
                && a.games.len() == b.games.len()
                && a.games.iter().zip(&b.games).all(|(ga, gb)| ga.path == gb.path && ga.name == gb.name)
        })
}

/// Whether a Settings page keeps a game or a system by its place in the list (an index): then the list waits until it
/// is left. The pages count and list from `App::systems` when they open or paint, or keep games by path or name, so
/// none does but Curator's (its own pages also block, `Curator::page`). A new page is decided here: the `match` has
/// no `_`.
pub(crate) fn settings_page_holds_games(page: &SettingsPage) -> bool {
    match page {
        SettingsPage::Curator => true,
        SettingsPage::List(_)
        | SettingsPage::Tabs(_)
        | SettingsPage::Advanced(_)
        | SettingsPage::Starter
        | SettingsPage::Media
        | SettingsPage::Updates
        | SettingsPage::Battery(_)
        | SettingsPage::Shortcuts(_)
        | SettingsPage::Community
        | SettingsPage::Manual
        | SettingsPage::About
        | SettingsPage::Sync
        | SettingsPage::Leds(_)
        | SettingsPage::NightLight(_)
        | SettingsPage::DockMode(_)
        | SettingsPage::CozyExtras(_)
        | SettingsPage::PocketTv(_)
        | SettingsPage::Buttons(_)
        | SettingsPage::Controllers(_)
        | SettingsPage::Tailscale
        | SettingsPage::Romm
        | SettingsPage::Bluetooth
        | SettingsPage::Web
        | SettingsPage::Pockets
        | SettingsPage::PerfFan
        | SettingsPage::Achievements
        | SettingsPage::Tools
        | SettingsPage::MultiDisc
        | SettingsPage::TestButtons
        | SettingsPage::GameCheck
        | SettingsPage::PcStreaming
        | SettingsPage::Backup
        | SettingsPage::Storage
        | SettingsPage::Gamelist
        | SettingsPage::Screenshots
        | SettingsPage::AndroidGames
        | SettingsPage::AndroidApps
        | SettingsPage::Emulators
        | SettingsPage::AndroidExtras
        | SettingsPage::SaveBackup
        | SettingsPage::MediaPlace
        | SettingsPage::MediaSetup
        | SettingsPage::Addons
        | SettingsPage::CardImport
        | SettingsPage::Migrate
        | SettingsPage::SleepPower => false,
    }
}

/// The selected entry by what it is rather than where it is: found again in the new list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Picked {
    System(String),
    Game(PathBuf),
    Other(Item),
}

/// `picked` in `items` of the new list `systems`. A Lens that is no row any more is in the Curator row, which took its place on
/// Home with the first smart shelf.
pub(crate) fn find_picked(picked: &Picked, items: &[Item], systems: &[System]) -> Option<usize> {
    let lens_gone = matches!(picked, Picked::Other(Item::Lens)) && !items.contains(&Item::Lens);
    items.iter().position(|i| match (picked, i) {
        (_, Item::Curator) if lens_gone => true,
        (Picked::System(name), Item::System(s)) => systems.get(*s).is_some_and(|s| pocket_ui::region_pairs::same_shelf(&s.name, name)),
        (Picked::Game(path), Item::Game(s, g)) => systems.get(*s).and_then(|s| s.games.get(*g)).is_some_and(|g| &g.path == path),
        (Picked::Other(a), b) => a == b,
        _ => false,
    })
}

/// `item` of the list `systems` as a `Picked`.
pub(crate) fn picked(item: Item, systems: &[System]) -> Picked {
    match item {
        Item::System(s) => systems.get(s).map_or(Picked::Other(item), |s| Picked::System(s.name.clone())),
        Item::Game(s, g) => systems.get(s).and_then(|s| s.games.get(g)).map_or(Picked::Other(item), |g| Picked::Game(g.path.clone())),
        other => Picked::Other(other),
    }
}

/// The selected row, noted before a new list goes in and put back on the same game or system after `rebuild`
/// (the new list's numbers may mean another one). Shared by `library_apply_pending` and an upload's new list.
pub(crate) struct KeepSelection(Option<Picked>);

impl KeepSelection {
    pub(crate) fn note(items: &[Item], sel: usize, systems: &[System]) -> Self {
        Self(items.get(sel).map(|i| picked(*i, systems)))
    }

    /// The smart shelves changed place (`prefs::shelves_moved`): a selected one is looked for where it is now. One that is
    /// gone is not found, and the selection stays where it stood.
    pub(crate) fn follow_shelves(mut self, moved: &[Option<usize>]) -> Self {
        if let Some(Picked::Other(Item::SmartShelf(i))) = self.0 {
            self.0 = moved.get(i).copied().flatten().map(|i| Picked::Other(Item::SmartShelf(i)));
        }
        self
    }

    pub(crate) fn restore(self, items: &[Item], systems: &[System], sel: &mut usize, prev_sel: &mut usize) {
        if let Some(at) = self.0.and_then(|p| find_picked(&p, items, systems)) {
            *sel = at;
            *prev_sel = at;
        }
    }
}

/// Re-applies the current hidden game set to a scanned library list (for example when an in-flight rescan completes
/// after bulk-hide or single-hide). Returns how many hidden games were stripped so callers can refresh the cache.
pub(crate) fn reapply_hidden(systems: &mut Vec<System>, hidden: &std::collections::HashSet<PathBuf>) -> usize {
    if hidden.is_empty() {
        return 0;
    }
    let before: usize = systems.iter().map(|s| s.games.len()).sum();
    pocket_ui::library::without_hidden(systems, hidden);
    let after: usize = systems.iter().map(|s| s.games.len()).sum();
    before.saturating_sub(after)
}

impl App {
    /// The Japanese (CJK) letters of the games' names, drawn ahead on a thread from the system's font
    /// (`Text::prewarm_names`): once the first frame is on screen and whenever the list changes
    /// (`find_library_changed`). A list of plain ASCII names starts nothing.
    pub(crate) fn library_prewarm_names(&mut self) {
        self.text.prewarm_names(self.systems.iter().flat_map(|s| s.games.iter().map(|g| g.name.as_str())));
    }

    /// Read-only diagnosis, also used by the headless driver which leaves device startup jobs off.
    pub(crate) fn library_system_list_check(&mut self) {
        self.library_ui.system_list_check_due = pocket_ui::background_io::paused();
        if self.library_ui.system_list_check_due { return; }
        // Also for cached lists and for Home with Continue: the empty-page error would be hidden there.
        let (proxy, es_systems) = (self.proxy.clone(), self.es_systems.clone());
        let _ = std::thread::Builder::new().name("system-list-check".into()).spawn(move || {
            let Some(status) = pocket_ui::background_io::job(|| library::system_list_status(&es_systems)) else {
                let _ = proxy.send_event(UserEvent::SystemListCheckDeferred);
                return;
            };
            if !status.is_clean() {
                let _ = proxy.send_event(UserEvent::SystemListUnread { fallback: status.fallback.is_some() });
            }
        });
    }

    /// The first frame is on screen (or the start took too long for it): the scan or the cache write the start put
    /// off. Once.
    pub(crate) fn library_after_first_frame(&mut self) {
        self.library_system_list_check();
        // The player's EmulationStation gamelists, on a thread of their own (`app_gamelist`).
        self.gamelist_refresh("after the start");
        // Android's handheld view: the Android games' shelf from the marks and Android's list (`app_android_games`).
        self.android_games_refresh("after the start");
        // And the screenshots folder, for the card's row and Settings (`app_gallery`).
        self.gallery_refresh("after the start");
        match std::mem::take(&mut self.library_ui.after_start) {
            AfterStart::Nothing => {}
            // A game started at once (On start, a resume after power off): its start has the card to itself; the
            // folders are read when it has ended (`library_apply_pending`).
            AfterStart::Rescan if self.running.is_some() => self.library_ui.after_start = AfterStart::Rescan,
            AfterStart::Rescan => {
                self.library_rescan("after the start");
            }
            AfterStart::Store(key) => {
                let (data_dir, systems) = (self.data_dir.clone(), self.systems.clone());
                self.library_ui.key = Some(key.clone());
                // An empty shelf: Home says whether games are there that can't be read, so count them (on this thread).
                let ask = systems.is_empty().then(|| (self.proxy.clone(), self.es_systems.clone()));
                // The start's list takes its place in `first_seen`'s order here, before any rescan can start.
                let first_seen = pocket_ui::first_seen::reserve(&self.data_dir);
                let _ = std::thread::Builder::new().name("library-cache".into()).spawn(move || {
                    if let Some(day) = pocket_ui::first_seen::today() {
                        first_seen.fill(pocket_ui::first_seen::paths(&systems), day);
                    }
                    let t0 = Instant::now();
                    match library_cache::write(&data_dir, &key, &systems) {
                        Ok(()) => println!("library: cache written in {:?}", t0.elapsed()),
                        Err(e) => eprintln!("library: cache not written: {e}"),
                    }
                    // The day each game first appeared (`first_seen`): written only when one is new; after a game.
                    pocket_ui::first_seen::write_waiting(&data_dir);
                    if let Some((proxy, es_systems)) = ask {
                        say_unread(&proxy, &es_systems);
                    }
                });
            }
        }
    }

    /// An empty shelf at the start of the headless test driver, which skips the device's start jobs: the same count of
    /// what can't be read as the start's (`library_after_first_frame`), so a journey sees Home's line (beginner journeys
    /// 05.12.2026: no journey reached it before).
    pub(crate) fn library_unread_for_empty_home(&self) {
        if !self.systems.is_empty() {
            return;
        }
        let (proxy, es_systems) = (self.proxy.clone(), self.es_systems.clone());
        let _ = std::thread::Builder::new().name("library-unread".into()).spawn(move || say_unread(&proxy, &es_systems));
    }

    /// Reads the folders again on a thread; a different list comes back as `UserEvent::LibraryRescanned`. One at a
    /// time; nothing while the cache is off. Returns whether the worker started, so a deferred request can retry.
    pub(crate) fn library_rescan(&mut self, why: &'static str) -> bool {
        if pocket_ui::background_io::paused() {
            self.library_ui_rescan_after_game();
            return false;
        }
        if !library_cache::enabled() || self.library_ui.rescanning.swap(true, Ordering::SeqCst) {
            return false;
        }
        // A gamelist may have come with the games that were added.
        self.gamelist_refresh(why);
        let busy = self.library_ui.rescanning.clone();
        let (proxy, data_dir, es_systems, key) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone(), self.library_ui.key.clone());
        // What is on screen, or about to be (a list still waiting to be swapped in).
        let shown = self.library_ui.pending.clone().unwrap_or_else(|| self.systems.clone());
        // Games the player copied, or an empty shelf: count what the shelf leaves unread (never the plain start read).
        let look_for_unread = shown.is_empty() || !matches!(why, "after the start" | "after the game the start began" | "games recognised");
        let seen = self.library_ui.unread_seen.clone();
        // This scan's place in `first_seen`'s order (scans are written in the order they started); a scan without a
        // result frees it.
        let first_seen = pocket_ui::first_seen::reserve(&self.data_dir);
        let spawned = std::thread::Builder::new().name("library-scan".into()).spawn(move || {
            let t0 = Instant::now();
            let Some((result, unread)) = pocket_ui::background_io::job(|| {
                let result = library_cache::rescan(&data_dir, &es_systems, &shown, key.as_ref());
                // The shelf this scan found, in its place for `first_seen` at once, with the day the result was there,
                // before the count of unread files: a game that stops the count can't take it back.
                let found = match &result {
                    Rescan::Changed { systems: fresh, .. } => Some(fresh.as_slice()),
                    Rescan::Same | Rescan::KeyChanged(_) => Some(shown.as_slice()),
                    Rescan::Failed(_) => None,
                };
                if let (Some(found), Some(day)) = (found, pocket_ui::first_seen::today()) {
                    first_seen.fill(pocket_ui::first_seen::paths(found), day);
                }
                let unread = look_for_unread.then(|| library::all_systems(&es_systems).map_or(0, |c| library::unread_count(&c)));
                (result, unread)
            }) else {
                busy.store(false, Ordering::SeqCst);
                let _ = proxy.send_event(UserEvent::LibraryScanDeferred);
                return;
            };
            let took = t0.elapsed();
            match &result {
                Rescan::Same | Rescan::KeyChanged(_) => println!("library: read again ({why}) in {took:?}, nothing changed"),
                Rescan::Changed { systems: fresh, .. } => println!("library: read again ({why}) in {took:?}: {}", library_cache::difference(&shown, fresh)),
                Rescan::Failed(e) => {
                    eprintln!("library: reading again ({why}) failed after {took:?}: {e}");
                    // The shelf keeps what it shows; Game check says what is wrong with the list.
                    let _ = proxy.send_event(UserEvent::SystemListUnread { fallback: false });
                }
            }
            if let Some(n) = unread {
                let added = if let Rescan::Changed { systems: fresh, .. } = &result { library_cache::games_added(&shown, fresh) } else { 0 };
                // A rise (or the first look finding some) while nothing arrived: the copy that vanished without a word.
                // The first look of this run compares with the count the last run knew (`UNREAD_KNOWN`): Android starts the
                // handheld view's process at every launch, and a folder with 56 strays said "can't be read" every time (13.11.).
                let before = match seen.swap(n + 1, Ordering::SeqCst) {
                    0 => known_unread(&data_dir).map_or(0, |k| k + 1),
                    b => b,
                };
                let rose = unread_rose(before, n, added);
                if before != n + 1 {
                    let _ = std::fs::write(data_dir.join(UNREAD_KNOWN), n.to_string());
                }
                let _ = proxy.send_event(UserEvent::LibraryUnread { count: n, rose });
            }
            busy.store(false, Ordering::SeqCst);
            match result {
                Rescan::Changed { systems, key } => { let _ = proxy.send_event(UserEvent::LibraryRescanned(systems, key)); }
                Rescan::KeyChanged(key) => { let _ = proxy.send_event(UserEvent::LibraryCacheStored(key)); }
                _ => {}
            }
            // RomM's shelf choices wait for a read's end (`app_romm`: a Show games change during it, art for downloaded games).
            let _ = proxy.send_event(UserEvent::Romm(super::app_romm::RommNews::ScanDone));
            // The day each game first appeared (`first_seen`): written only when one is new; with a game running, after
            // it (`library_apply_pending`).
            pocket_ui::first_seen::write_waiting(&data_dir);
        });
        if spawned.is_err() {
            self.library_ui.rescanning.store(false, Ordering::SeqCst);
        }
        spawned.is_ok()
    }

    /// The count of unread things came in (`library::unread_count`): Home's empty page says it, and a rise with no game
    /// arrived is told once, where the check is.
    pub(crate) fn library_unread(&mut self, count: usize, rose: bool) {
        self.library_ui.unread = Some(count);
        println!("library: {count} unread, rose {rose}");
        if rose && self.settings_page.is_none() && self.onboarded {
            let line = if count == 1 { "1 game file can't be read. Settings › Games › Game check says why." } else { "Some game files can't be read. Settings › Games › Game check says why." };
            self.warn(line);
        }
    }

    /// A list that waits to be swapped in (`library_rescanned`), if any.
    pub(crate) fn library_pending(&self) -> Option<&Vec<System>> {
        self.library_ui.pending.as_ref()
    }

    /// A rescan found another list: it goes in now or at the next moment it can (`library_apply_pending`).
    pub(crate) fn library_rescanned(&mut self, mut fresh: Vec<System>, key: Option<Key>) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        super::app_android::forget_keys();
        self.library_ui.key = key;
        // An in-flight scan started before a bulk-hide or single-hide must never resurrect hidden games.
        let hidden: std::collections::HashSet<PathBuf> = self.library.hidden().into_iter().collect();
        if reapply_hidden(&mut fresh, &hidden) > 0 {
            pocket_ui::library_cache::store_soon(&self.data_dir, &self.es_systems, fresh.clone());
        }
        // Pictures may have come with the games: the covers' folder lists are checked again (`dir_index`).
        pocket_ui::dir_index::changed();
        let added = pocket_ui::library_cache::games_added(self.library_ui.pending.as_deref().unwrap_or(&self.systems), &fresh);
        self.game_check_games_added(added);
        self.library_ui.pending = Some(fresh);
        self.game_check_list_changed();
        if self.setup.is_some() {
            self.start_first_start_migration_scan();
        }
        if !self.library_swap_allowed() {
            println!("library: the list read again waits for what is open");
        }
        self.library_apply_pending();
    }

    /// Whether the list may be swapped now: nothing on screen keeps a game or a system by its place in the list. A
    /// Settings page does not (`settings_page_holds_games`): a game shown again in Storage is in Games' counts and
    /// From EmulationStation's offers at once, not when Settings is left.
    pub(crate) fn library_swap_allowed(&self) -> bool {
        self.running.is_none()
            && self.pending_launch.is_none()
            && self.card.is_none()
            && self.console.is_none()
            && self.curator.page.is_none()
            && self.port_files.is_none()
            && !self.emu_choice_on_shelf()
            && self.leave.is_none()
            && self.menu.is_none()
            && self.switcher.is_none()
            && self.setup.is_none()
            && !self.settings_page.as_ref().is_some_and(settings_page_holds_games)
            && !self.find.is_open()
            && !self.cabinet.insert_playing(std::time::Instant::now())
    }

    /// The folders are read again once the running game, or the read that runs now, has ended (`library_apply_pending`).
    pub(crate) fn library_ui_rescan_after_game(&mut self) {
        self.library_ui.after_start = AfterStart::Rescan;
    }

    /// The positional state of the old library is reconciled at every live replacement.
    pub(crate) fn library_replace_systems(&mut self, fresh: Vec<System>) {
        let same_catalog = catalog_content_same(&self.systems, &fresh);
        let home_item = self.home_item.map(|i| picked(i, &self.systems));
        let screen_system = match self.screen {
            Screen::Games(s) => Some(self.systems.get(s).map(|s| s.name.clone())),
            _ => None,
        };
        self.curator_follow_library(&fresh);
        self.connections_follow_library(&fresh);
        self.series_follow_library(&fresh);
        self.cabinet_library_changed();
        self.held = None;
        self.systems = fresh;
        if let Some(name) = screen_system {
            match name.and_then(|n| self.systems.iter().position(|s| s.name == n)) {
                Some(s) => self.screen = Screen::Games(s),
                // The system has no games any more: back to Home, on its place if it is still there.
                None => self.screen = Screen::Home,
            }
        }
        self.home_item = home_item.and_then(|p| match p {
            Picked::System(name) => self.systems.iter().position(|s| pocket_ui::region_pairs::same_shelf(&s.name, &name)).map(Item::System),
            Picked::Other(i) => Some(i),
            Picked::Game(_) => None,
        });
        self.recents.follow_library(&self.systems);
        if !same_catalog {
            self.curator.library_changed();
            self.find_library_changed();
        }
        // A Settings page open under the swap counts from the list: what it worked out is made again (the offers of
        // From EmulationStation for a game shown again in Storage).
        self.gamelist_library_changed();
    }

    /// Swaps a waiting list in when it may (called after each event, `about_to_wait`). Cheap when nothing waits.
    pub(crate) fn library_apply_pending(&mut self) {
        // Scans that a game held back from `first_seen`'s file: written on a thread once it ended (an atomic load).
        if pocket_ui::first_seen::any_waiting() && !pocket_ui::background_io::paused() {
            pocket_ui::first_seen::write_later();
        }
        if self.library_ui.system_list_check_due && !pocket_ui::background_io::paused() {
            self.library_system_list_check();
        }
        self.identify_names_rescan();
        if matches!(self.library_ui.after_start, AfterStart::Rescan) && self.start_work.jobs_done()
            && !pocket_ui::background_io::paused() && !self.library_ui.rescanning.load(Ordering::SeqCst)
        {
            self.library_ui.after_start = AfterStart::Nothing;
            self.library_rescan("after the game the start began");
        }
        if self.library_ui.pending.is_none() || !self.library_swap_allowed() {
            return;
        }
        let Some(mut fresh) = self.library_ui.pending.take() else { return };
        let hidden: std::collections::HashSet<PathBuf> = self.library.hidden().into_iter().collect();
        if reapply_hidden(&mut fresh, &hidden) > 0 {
            pocket_ui::library_cache::store_soon(&self.data_dir, &self.es_systems, fresh.clone());
        }
        let was = KeepSelection::note(&self.items, self.sel, &self.systems);
        let in_front = self.big_in_front();
        self.library_replace_systems(fresh);
        self.rebuild();
        was.restore(&self.items, &self.systems, &mut self.sel, &mut self.prev_sel);
        self.big_keep_part(in_front);
        println!("library: the list read again is on the shelf");
        self.request_redraw();
        // New games get their box art the way Add games does.
        self.auto_covers("library read again");
    }
}

#[cfg(test)]
mod tests {
    /// "Some game files can't be read" came at every start of the Odin 2 Mini's handheld view (13.11.): the count it had told
    /// was only in memory. A new run tells only a rise over what the last run counted; a first count, or a rise, is told once.
    #[test]
    fn the_unread_notice_comes_only_for_new_finds_across_starts() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(super::known_unread(dir.path()), None);
        assert!(super::unread_rose(0, 56, 0), "the first count ever is told");
        std::fs::write(dir.path().join(super::UNREAD_KNOWN), "56").unwrap();
        let before = super::known_unread(dir.path()).map_or(0, |k| k + 1);
        assert!(!super::unread_rose(before, 56, 0), "the same 56 at the next start: no word");
        assert!(!super::unread_rose(before, 40, 0), "fewer: no word");
        assert!(super::unread_rose(before, 57, 0), "one more: told");
        assert!(!super::unread_rose(before, 57, 3), "games arriving: a copy under way, no word");
    }

    use super::*;
    use pocket_ui::library::Game;

    fn sys(name: &str, games: &[&str]) -> System {
        System {
            name: name.into(),
            fullname: name.into(),
            emulator: None,
            core: None,
            emulators: vec![],
            games: games.iter().map(|g| Game { name: g.to_string(), path: format!("/roms/{name}/{g}").into() }).collect(),
            parts: Vec::new(),
        }
    }

    #[test]
    fn the_selection_stays_on_the_same_game_or_system_when_the_list_moves() {
        let old = vec![sys("gb", &["a", "b"]), sys("gba", &["c", "d", "e"])];
        // A system before gba appeared, and a game before d.
        let new = vec![sys("gb", &["a", "b"]), sys("gbc", &["x"]), sys("gba", &["c", "cc", "d", "e"])];
        let home_new = [Item::Search, Item::Recent(0), Item::System(0), Item::System(1), Item::System(2)];
        assert_eq!(find_picked(&picked(Item::System(1), &old), &home_new, &new), Some(4), "gba moved one down");
        assert_eq!(find_picked(&picked(Item::Recent(0), &old), &home_new, &new), Some(1));
        // The Lens by itself: on its own row, and on the Curator row, wherever that stands, once that took its place.
        let lens = Picked::Other(Item::Lens);
        assert_eq!(find_picked(&lens, &[Item::Search, Item::Lens, Item::JustPlay], &new), Some(1));
        assert_eq!(find_picked(&lens, &[Item::Search, Item::Curator, Item::JustPlay], &new), Some(1));
        assert_eq!(find_picked(&lens, &[Item::Search, Item::JustPlay], &new), None, "switched off: no row to go to");
        let games_new: Vec<Item> = (0..4).map(|g| Item::Game(2, g)).collect();
        assert_eq!(find_picked(&picked(Item::Game(1, 1), &old), &games_new, &new), Some(2), "d is third now");
        // A game that was deleted is not found: the selection stays where it was (clamped by `rebuild`).
        let gone = vec![sys("gb", &["a", "b"]), sys("gba", &["c", "e"])];
        let games_gone: Vec<Item> = (0..2).map(|g| Item::Game(1, g)).collect();
        assert_eq!(find_picked(&picked(Item::Game(1, 1), &old), &games_gone, &gone), None);
    }

    /// An upload's new list: a game inserted before the selected one moves its number, the selection follows the game.
    #[test]
    fn keep_selection_follows_the_game_across_a_new_list() {
        let old = vec![sys("gb", &["a", "b", "c"])];
        let new = vec![sys("gb", &["a", "aa", "b", "c"])];
        let items_old: Vec<Item> = (0..3).map(|g| Item::Game(0, g)).collect();
        let items_new: Vec<Item> = (0..4).map(|g| Item::Game(0, g)).collect();
        let (mut sel, mut prev) = (1, 1); // "b"
        KeepSelection::note(&items_old, sel, &old).restore(&items_new, &new, &mut sel, &mut prev);
        assert_eq!((sel, prev), (2, 2), "still on b, not on the new aa at 1");
        // The game is gone: the selection stays where it was.
        let gone = vec![sys("gb", &["a", "c"])];
        let items_gone: Vec<Item> = (0..2).map(|g| Item::Game(0, g)).collect();
        let (mut sel, mut prev) = (1, 0);
        KeepSelection::note(&items_old, sel, &old).restore(&items_gone, &gone, &mut sel, &mut prev);
        assert_eq!((sel, prev), (1, 0));
    }

    #[test]
    fn only_a_cached_start_rescans_and_only_a_scanned_one_writes() {
        let key = Key { version: 1, app: "x".into(), es_systems: "/e".into(), sha256: "abc".into(), len: 3 };
        let cached = LibraryUi::from_start(&Start::Cached { systems: vec![], key: key.clone() }, true);
        assert!(matches!(cached.after_start, AfterStart::Rescan));
        assert_eq!(cached.key.as_ref(), Some(&key), "a rescan that finds the same list writes nothing");
        assert!(matches!(LibraryUi::from_start(&Start::Scanned { systems: vec![], key: Some(key.clone()) }, true).after_start, AfterStart::Store(_)));
        assert!(matches!(LibraryUi::from_start(&Start::Scanned { systems: vec![], key: Some(key) }, false).after_start, AfterStart::Nothing), "cache off");
        assert!(matches!(LibraryUi::from_start(&Start::Scanned { systems: vec![], key: None }, true).after_start, AfterStart::Nothing));
    }

    /// VDEV-ROUND-2026-10-25 #12: a game shown again in Storage was missing from Games' counts and From
    /// EmulationStation's offers until Settings was left, because any Settings page held the new list back.
    #[test]
    fn a_settings_page_does_not_hold_the_new_list_back_but_curators_does() {
        for page in [SettingsPage::List(0), SettingsPage::Storage, SettingsPage::Gamelist, SettingsPage::Screenshots, SettingsPage::Starter, SettingsPage::About] {
            assert!(!settings_page_holds_games(&page));
        }
        assert!(settings_page_holds_games(&SettingsPage::Curator));
    }

    #[test]
    fn metadata_only_library_replacement_keeps_curator_catalog_untouched() {
        let old = vec![sys("gb", &["a", "b"]), sys("gba", &["c", "d"])];
        let mut fresh = old.clone();
        fresh[0].emulator = Some("retroarch".into());
        fresh[0].core = Some("gambatte".into());
        assert_ne!(old, fresh, "system metadata changed across versions");
        assert!(catalog_content_same(&old, &fresh), "same systems and games keep Curator catalog valid");

        let mut renamed = old.clone();
        renamed[0].games[0].name = "Alleyway".into();
        assert!(!catalog_content_same(&old, &renamed), "a renamed game invalidates the catalog");

        let added = vec![sys("gb", &["a", "b", "e"]), sys("gba", &["c", "d"])];
        assert!(!catalog_content_same(&old, &added), "an added game invalidates the catalog");
    }

    #[test]
    fn in_flight_rescan_never_resurrects_bulk_hidden_games() {
        // Shelf after bulk-hiding gb/b, gb/c and gba/d while a background scan was already in flight.
        let shown = vec![sys("gb", &["a"])];
        let mut stale_rescan = vec![sys("gb", &["a", "b", "c"]), sys("gba", &["d"])];
        let hidden: std::collections::HashSet<PathBuf> = ["/roms/gb/b", "/roms/gb/c", "/roms/gba/d"].into_iter().map(PathBuf::from).collect();
        let removed = reapply_hidden(&mut stale_rescan, &hidden);
        assert_eq!(removed, 3, "every game hidden during the scan is stripped");
        assert_eq!(stale_rescan.len(), 1, "system whose games were all hidden is removed");
        assert_eq!(stale_rescan[0].games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), vec!["a"]);
        assert_eq!(pocket_ui::library_cache::games_added(&shown, &stale_rescan), 0, "stripped hidden games must not count as newly added");
    }
}

#[cfg(test)]
mod file_source_tests {
    use super::*;
    #[test]
    fn file_source_rule_library_unread_count() {
        let d = tempfile::tempdir().unwrap(); let file = d.path().join(UNREAD_KNOWN);
        for (label, bytes) in crate::file_faults::faults(b"42\n") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let count = known_unread(d.path());
            if label == "valid" { assert_eq!(count, Some(42)); }
            if label == "missing" { assert!(count.is_none()); }
        }
    }
}
