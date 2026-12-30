//! Part of the pocket-ui binary: the App's side of `pocket_ui::storage`, `pocket_ui::storage_page` and
//! `pocket_ui::game_files`.
//!
//! * Settings → System → **Storage**: the card measured on a thread (`storage::measure`, kept for the next visit, done
//!   again after a game, a delete and each time the page opens, `storage::measure_on_open`: the old numbers show at
//!   once with a quiet "Updating…" until the new ones are in), the clean-ups on a thread, the hidden games shown again.
//! * The **low-space notice**: a statvfs on a thread after the first frame and after every game; under 1 GB a notice on
//!   the shelf once (`storage::check`, remembered in `storage.json`).
//! * The game card's last two rows, **Delete from the card** (`game_card::RowKind::Delete`) and **Hide from the shelf**
//!   (`RowKind::Hide`): Hide sets the flag in library.json and takes the game out of the list on screen (the cache
//!   follows); Delete works out what goes on a thread (`game_files::plan`), shows it, and deletes on a thread after the
//!   second A. The web companion's Delete goes the same way (`App::delete_game`). Delete is only offered where the
//!   game's folder can be written (`game_files::can_delete`), never while a game runs and never in Kids Mode.
//!
//! A game hidden or deleted leaves every list at once: the shelf's game list is made without it (`library::load_shown`,
//! and here the list on screen minus the game), and the search, Curator and the web companion are made from that list.
//! The recent games, the switcher and On start skip it (`App::recent_visible`).

use std::path::{Path, PathBuf};
use std::time::Instant;

use pocket_ui::card_health::{self, Health};
use pocket_ui::game_card::{CuratorRow, DeleteInfo, Mode, RowKind};
use pocket_ui::game_files::{self, Places, Plan};
use pocket_ui::gfx::Canvas;
use pocket_ui::notice::Notice;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::storage::{self, Check, Cleanup, Kind, Played, Roots, SystemDir, Usage, Warned};
use pocket_ui::storage_page::{Action, Event as PageEvent, HiddenGame, Row, StoragePage, View};
use pocket_ui::text::Face;
use pocket_ui::type_scale;
use pocket_ui::touch::Area;

use super::{system_short, App, Item, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Storage";
/// Android's direct Settings row in Games (`Opens::HiddenGames`), so hidden games are never tucked behind Storage.
pub(crate) const HIDDEN_GAMES_NAME: &str = "Hidden games";
/// The line under Settings › Games › Hidden games on Android.
pub(crate) const HIDDEN_GAMES_LINE: &str = "Games you hid from your shelf, and how to bring them back.";

/// Which Settings row `B` returns to from `SettingsPage::Storage`: `Hidden games` on Android, `Storage` on Linux.
pub(crate) fn storage_back_name(android: bool) -> &'static str {
    if android { HIDDEN_GAMES_NAME } else { SETTINGS_NAME }
}
/// Below the list: what the selected row holds, or what goes.
const DETAILS_H: i32 = 260;
/// A row of the lists.
const ROW_H: i32 = 52;

/// News from the threads.
#[derive(Debug)]
pub(crate) enum Event {
    Page(PageEvent),
    /// A measurement, and which hidden games are no longer on the card.
    Measured(Box<Usage>, Vec<PathBuf>),
    /// The free space was looked at (`storage::check`), and whether the card turned read-only (`card_health::read_only_now`).
    Free(Check, Option<u64>, bool),
    /// What deleting the game would take.
    Planned(PathBuf, Result<Plan, String>),
    /// The game was deleted (bytes freed) or not.
    Deleted(PathBuf, Result<u64, String>),
}

/// What the App keeps.
#[derive(Default)]
pub(crate) struct StorageUi {
    page: Option<StoragePage>,
    /// The last measurement and when it came in.
    usage: Option<(Usage, Instant)>,
    /// Something changed on the card since (a game, a delete): measure again at the next visit.
    stale: bool,
    measuring: bool,
    /// The free space last read, for the Settings row.
    pub free: Option<u64>,
    /// What the card check found last (`card_health`), shown at once on the next visit while it is read again.
    health: Option<Health>,
    /// The card turned read-only and the shelf said so this run (`storage_read_only_checked`).
    told_read_only: bool,
    /// The last look found it read-only and the shelf hasn't said so yet (`storage_read_only_say`).
    read_only_due: bool,
    /// What deleting the open card's game takes.
    plan: Option<(PathBuf, Plan)>,
}

impl StorageUi {
    /// The card changed (a game wrote states, something was deleted): the page measures again when it opens.
    pub fn changed(&mut self) {
        self.stale = true;
    }
}

/// The line under "Hide from the shelf": Android has no card of its own and lists Hidden games directly under Games.
fn hide_line(android: bool) -> &'static str {
    if android {
        "Stays in its folder. Hidden games brings it back"
    } else {
        "Stays on the card. Storage brings it back"
    }
}

/// Toast after hiding a game from a game card or Game check.
pub(crate) fn hidden_toast(name: Option<&str>, android: bool) -> String {
    match (name, android) {
        (Some(name), true) => format!("Hidden: {name}. Settings › Games › Hidden games brings it back."),
        (Some(name), false) => format!("Hidden: {name}. Settings › System › Storage brings it back."),
        (None, true) => "Hidden. Settings › Games › Hidden games brings it back.".into(),
        (None, false) => "Hidden. Settings › System › Storage brings it back.".into(),
    }
}

impl App {
    /// Settings → System → Storage.
    pub(crate) fn open_storage(&mut self) -> Option<SettingsPage> {
        let played: Vec<Played> = self
            .recents
            .list
            .iter()
            .map(|r| Played {
                system: r.system.clone(),
                stem: r.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                file: r.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                last: r.last_played,
            })
            .collect();
        let hidden = self.hidden_games();
        let mut page = StoragePage::new(Roots::device(&self.data_dir), played, hidden, storage::now());
        if let Some((u, _)) = &self.storage.usage {
            page.event(PageEvent::Measured(Box::new(u.clone())));
        }
        page.health = self.storage.health;
        self.storage.page = Some(page);
        self.storage_health_read();
        if storage::measure_on_open(self.storage.usage.as_ref().map(|(_, at)| at.elapsed()), self.storage.stale) {
            self.storage_measure();
        } else if self.storage.measuring {
            // A walk is out already (a clean-up's): the page shows the old numbers as updating until it is in.
            if let Some(p) = self.storage.page.as_mut() {
                p.measuring = true;
            }
        }
        Some(SettingsPage::Storage)
    }

    /// Reads the Card check on a thread (a few small files and `dmesg`): every visit, it is cheap and a card can fail
    /// between two visits.
    fn storage_health_read(&self) {
        let (proxy, roms) = (self.proxy.clone(), Roots::device(&self.data_dir).roms);
        std::thread::spawn(move || {
            let health = card_health::read(&roms);
            println!("storage: card check: {health:?}");
            let _ = proxy.send_event(UserEvent::Storage(Event::Page(PageEvent::Health(health))));
        });
    }

    /// The hidden games for the page: name and system from the path (the list on screen no longer has them), the name
    /// as the shelf gave it (`storage_page::hidden_name`).
    fn hidden_games(&self) -> Vec<HiddenGame> {
        self.library
            .hidden()
            .into_iter()
            .map(|path| {
                let folder = path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let name = pocket_ui::storage_page::hidden_name(&path, self.gamelist.index.get(&folder, &path).map(|e| e.name.as_str()));
                HiddenGame { name, system: system_short(&self.systems, &folder), there: true, path }
            })
            .collect()
    }

    /// Measures the card on a thread; one at a time.
    fn storage_measure(&mut self) {
        if let Some(p) = self.storage.page.as_mut() {
            p.measuring = true;
        }
        if self.storage.measuring {
            return;
        }
        self.storage.measuring = true;
        self.storage.stale = false;
        let (proxy, es, data) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        let hidden = self.library.hidden();
        std::thread::spawn(move || {
            let systems: Vec<SystemDir> = pocket_ui::library::all_systems(&es)
                .unwrap_or_default()
                .into_iter()
                .map(|s| SystemDir { name: s.name, path: s.path })
                .collect();
            let u = storage::measure(&Roots::device(&data), &systems);
            println!(
                "storage: measured in {:?}: games {}, states {}, {} automatic, {} folders unreadable",
                u.took,
                storage::size(u.bytes(Kind::Games)),
                storage::size(u.bytes(Kind::States)),
                u.auto_states.len(),
                u.unreadable
            );
            let gone = hidden.into_iter().filter(|p| !p.exists()).collect();
            let _ = proxy.send_event(UserEvent::Storage(Event::Measured(Box::new(u), gone)));
        });
    }

    pub(crate) fn storage_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(storage_back_name(pocket_ui::device::android_profile()))));
        let Some(page) = self.storage.page.as_mut() else { return back };
        match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => {
                self.storage.page = None;
                return back;
            }
            Action::Clean(cleanup, sel) => {
                let (proxy, roots) = (self.proxy.clone(), Roots::device(&self.data_dir));
                std::thread::spawn(move || {
                    let result = storage::clean(cleanup, &sel, &roots);
                    match &result {
                        Ok(n) => println!("storage: {cleanup:?}: {} paths, {} freed", sel.paths.len(), storage::size(*n)),
                        Err(e) => eprintln!("storage: {cleanup:?}: {e}"),
                    }
                    let _ = proxy.send_event(UserEvent::Storage(Event::Page(PageEvent::Cleaned(cleanup, result))));
                });
            }
            Action::Unhide(path) => self.show_game_again(&path),
        }
        Some(SettingsPage::Storage)
    }

    pub(crate) fn storage_event(&mut self, e: Event) {
        match e {
            Event::Page(pe) => {
                if let PageEvent::Health(h) = &pe {
                    self.storage.health = Some(*h);
                }
                let cleaned = match &pe {
                    PageEvent::Cleaned(c, _) => Some(*c),
                    _ => None,
                };
                if let Some(p) = self.storage.page.as_mut() {
                    p.event(pe);
                }
                if let Some(c) = cleaned {
                    // Pictures gone: none of them may stay on screen from memory, and the download may fetch them again.
                    if c == Cleanup::Pictures {
                        self.pictures_cleared();
                    }
                    self.storage.stale = true;
                    self.storage_measure();
                }
            }
            Event::Measured(u, gone) => {
                self.storage.measuring = false;
                self.storage.free = u.free.map(|f| f.0);
                if let Some(p) = self.storage.page.as_mut() {
                    for g in p.hidden.iter_mut() {
                        g.there = !gone.contains(&g.path);
                    }
                    p.event(PageEvent::Measured(u.clone()));
                }
                self.storage.usage = Some((*u, Instant::now()));
            }
            Event::Free(check, free, read_only) => {
                self.storage.free = free;
                self.storage_read_only_checked(read_only);
                self.storage_free_checked(check);
            }
            Event::Planned(path, plan) => self.card_delete_planned(path, plan),
            Event::Deleted(path, result) => self.card_deleted(path, result),
        }
    }

    /// Where the page's selection stands: a change is what the menu sounds and haptics answer.
    pub(crate) fn storage_row(&self) -> Option<(usize, usize, bool, bool, u32)> {
        self.storage.page.as_ref().map(|p| (p.sel, p.sub_sel, p.confirm.is_some(), p.busy.is_some(), p.months))
    }

    /// The value of the Settings row: the free space when it is known.
    pub(crate) fn storage_list_value(&self) -> String {
        // Android: the page has only Hidden games, no free space of a card of ours to name.
        if pocket_ui::device::android_profile() {
            return pocket_ui::settings_values::page("");
        }
        pocket_ui::settings_values::page(&self.storage.free.map(|f| format!("{} free", storage::size_localized(f))).unwrap_or_default())
    }

    // ---- the low-space notice -------------------------------------------------------------------------------------

    /// Looks at the free space on a thread (a statvfs can wait for the card); `storage_free_checked` gets the answer.
    pub(crate) fn storage_check(&mut self, why: &'static str) {
        let (proxy, data) = (self.proxy.clone(), self.data_dir.clone());
        self.storage.stale = true;
        std::thread::spawn(move || {
            // Under POCKETUI_MOCK (tests, monkey, desktop preview) the free space of the computer says nothing about the
            // Pocket's card: no warning, unless POCKETUI_FREE_BYTES makes one. A notice stays until it is closed, so a
            // build machine with a nearly full /tmp would otherwise cover the top of every journey's shelf.
            let free = if std::env::var_os("POCKETUI_MOCK").is_some() {
                std::env::var("POCKETUI_FREE_BYTES").ok().and_then(|v| v.trim().parse().ok())
            } else {
                storage::free_space(&Roots::device(&data).roms).or_else(|| storage::free_space(&data)).map(|f| f.0)
            };
            let check = storage::check(free, Warned::load(&data));
            if check != Check::Fine {
                println!("storage: {check:?} ({why})");
            }
            // The folders saves go to, on a card that turned read-only: one read of /proc/mounts (POCKETUI_CARD_READ_ONLY=1
            // under POCKETUI_MOCK). Not on Android (its storage is Android's) nor on dArkOS (its games are a read-only view).
            let read_only = if std::env::var_os("POCKETUI_MOCK").is_some() {
                std::env::var_os("POCKETUI_CARD_READ_ONLY").is_some()
            } else if pocket_ui::device::android_profile() || pocket_ui::device::darkos_port() {
                false
            } else {
                let roms = Roots::device(&data).roms;
                let paths: Vec<&Path> = std::iter::once(data.as_path()).chain(Some(roms.as_path()).filter(|r| r.exists())).collect();
                std::fs::read_to_string("/proc/mounts").is_ok_and(|m| pocket_ui::card_health::read_only_now(&m, &paths))
            };
            if read_only {
                println!("storage: the card is read-only ({why})");
            }
            let _ = proxy.send_event(UserEvent::Storage(Event::Free(check, free, read_only)));
        });
    }

    /// A notice put on the shelf now would be seen: Home or a list, nothing over it and no notice up (`app_clock` asks
    /// the same).
    pub(crate) fn shelf_notice_free(&self) -> bool {
        // The shelf itself with nothing over it (`app_where`): not a console page, the quick settings or
        // another notice.
        self.shelf_alone()
    }

    /// A card that turned read-only, said once a run on the shelf, with the way to copy the saves off first (0.9 #9). A
    /// game in the way: the next look (after it) says it.
    fn storage_read_only_checked(&mut self, read_only: bool) {
        // The newest look decides: a card writable again is not said any more.
        self.storage.read_only_due = read_only && !self.storage.told_read_only;
        self.storage_read_only_say();
    }

    /// The read-only card's notice, as soon as the shelf is free for it (after each event, `games_card_say`'s turn): a
    /// look that came while a page or another notice was up is not lost.
    pub(crate) fn storage_read_only_say(&mut self) {
        if self.storage.read_only_due && self.shelf_notice_free() {
            self.storage.read_only_due = false;
            self.storage.told_read_only = true;
            self.notice = Some(Notice::new(pocket_ui::card_health::READ_ONLY_NOTICE).go(pocket_ui::notice::Go::Web).more(pocket_ui::notice::more::CARD_CHECK));
            self.request_redraw();
        }
    }

    /// Nearly full and not said yet: a notice on the shelf, once (remembered only when it was shown: a game that had
    /// started in between hears it after the game). Room again: the next time it runs low it is said again.
    fn storage_free_checked(&mut self, check: Check) {
        let file = self.data_dir.join(storage::STATE_FILE);
        match check {
            Check::Fine => {}
            Check::Warn(free) => {
                if self.shelf_notice_free() {
                    self.notice = Some(storage::low_notice_leading(free, pocket_ui::device::android_profile()));
                    pocket_ui::fsutil::write_json_soon(&file, &Warned { low_space: true });
                    self.request_redraw();
                }
            }
            Check::Recovered => pocket_ui::fsutil::write_json_soon(&file, &Warned { low_space: false }),
        }
    }

    // ---- hide and delete from the card ------------------------------------------------------------------------------

    /// The card's last rows: "Delete from the card" (where the game's folder can be written: not dArkOS's read-only
    /// view of the games, not Android's shared folders, `game_files::can_delete`) and "Hide from the shelf".
    pub(crate) fn card_manage_rows(&self, path: &Path) -> Vec<CuratorRow> {
        let mut rows = Vec::with_capacity(2);
        if game_files::can_delete(path) {
            rows.push(CuratorRow { kind: RowKind::Delete, title: "Delete from the card".into(), line: "Frees its space. Asks twice, saves stay".into() });
        }
        rows.push(CuratorRow { kind: RowKind::Hide, title: "Hide from the shelf".into(), line: hide_line(pocket_ui::device::android_profile()).into() });
        rows
    }

    /// "Hide from the shelf": the flag in library.json, the game out of every list. The card closes.
    pub(crate) fn card_hide(&mut self) {
        let Some(open) = self.card.take() else { return };
        let saved = self.library.set_hidden(&open.path, true);
        if let Err(e) = &saved {
            eprintln!("library: hidden flag not saved: {e}");
            self.warn(pocket_ui::storage_page::save_failed(pocket_ui::device::android_profile()));
            self.card = Some(open);
            return;
        }
        println!("library: {} hidden", open.path.display());
        self.game_left_the_list(&open.path);
        // A confirmation with a way back: a toast, which stays for as long as its length asks (`toast_len`).
        self.toast = Some((hidden_toast(Some(&open.name), pocket_ui::device::android_profile()), Instant::now()));
        self.history_card_closed(&open.path);
    }

    /// Hidden games: A on one shows it again. The list on screen is read again on a thread (it is not in memory).
    fn show_game_again(&mut self, path: &Path) {
        if let Err(e) = self.library.set_hidden(path, false) {
            eprintln!("library: hidden flag not saved: {e}");
            self.warn(pocket_ui::storage_page::save_failed(pocket_ui::device::android_profile()));
            return;
        }
        println!("library: {} shown again", path.display());
        self.library_read_shown_again();
        self.web_library_changed();
    }

    /// The game list read again on a thread without the hidden games, and swapped in when it may (a game shown again
    /// here, or hidden or shown on another device, `app_library_sync`).
    pub(crate) fn library_read_shown_again(&self) {
        let (proxy, es, data, key) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone(), self.library_ui.key.clone());
        std::thread::spawn(move || {
            // The journey tests hold the read back, as a slow card does.
            while super::test_driver_dir().is_some_and(|d| d.join("hold-library-read").exists()) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            match pocket_ui::library::load_shown(&es, &data) {
                Ok(systems) => {
                    pocket_ui::library_cache::store_soon(&data, &es, systems.clone());
                    let _ = proxy.send_event(UserEvent::LibraryRescanned(systems, key));
                }
                Err(e) => eprintln!("library: not read again: {e}"),
            }
        });
    }

    /// A game left the list (hidden or deleted): the list on screen without it goes in at once (or as soon as nothing
    /// holds a game by its place, `library_apply_pending`), the cache follows, the web companion reads its list again.
    pub(crate) fn game_left_the_list(&mut self, path: &Path) {
        self.games_left_the_list(&std::iter::once(path.to_path_buf()).collect());
    }

    /// `game_left_the_list` for several games at once (hidden together, `app_pick`): one new list, one cache write.
    pub(crate) fn games_left_the_list(&mut self, paths: &std::collections::HashSet<PathBuf>) {
        let mut fresh = self.library_ui_pending_or_shown();
        pocket_ui::library::without_hidden(&mut fresh, paths);
        pocket_ui::library_cache::store_soon(&self.data_dir, &self.es_systems, fresh.clone());
        let key = self.library_ui.key.clone();
        self.library_rescanned(fresh, key);
        self.web_library_changed();
    }

    /// Whether another installed game of this system (shown or hidden) shares `path`'s battery save:
    /// any same-stem twin when saves are flattened under `saves_dir`, or any same-stem twin in the
    /// same folder when saves live beside the ROM (respecting case-insensitivity on FAT32/exFAT).
    fn shares_battery_save(&self, system: &str, path: &Path, saves_dir: Option<&Path>) -> bool {
        let save_ci = saves_dir
            .map(pocket_ui::save_history::path_may_be_case_insensitive)
            .unwrap_or_else(|| path.parent().is_some_and(pocket_ui::save_history::path_may_be_case_insensitive));
        let twins = self.same_name_games_with_case(system, path, save_ci);
        if saves_dir.is_some() {
            return !twins.is_empty();
        }
        let Some(dir) = path.parent() else { return false };
        twins
            .iter()
            .any(|other| other.parent().is_some_and(|od| pocket_ui::save_history::same_dir_following_links(od, dir)))
    }

    /// "Delete from the card…": what it takes is worked out on a thread.
    pub(crate) fn card_plan_delete(&mut self) {
        if let Some(why) = self.delete_refused() {
            if let Some(open) = self.card.as_mut() {
                open.card.delete_info(Err(why.into()), false);
            }
            return;
        }
        let Some(open) = self.card.as_ref() else { return };
        let (proxy, es, data) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        let (system, path) = (open.system.clone(), open.path.clone());
        let saves_dir = own_saves_dir(&path);
        let shared = !self.same_name_games(&system, &path).is_empty();
        let shared_saves = self.shares_battery_save(&system, &path, saves_dir.as_deref());
        self.storage.plan = None;
        std::thread::spawn(move || {
            let protected = protected_folders(&es, &data);
            let states = pocket_ui::slots::states_dir();
            let history = Some((pocket_ui::save_history::default_root(), pocket_ui::save_history::default_save_root()));
            let plan = game_files::plan(&system, &path, &Places { states: &states, data: &data, protected: &protected, shared, shared_saves, saves_dir, history });
            let _ = proxy.send_event(UserEvent::Storage(Event::Planned(path, plan)));
        });
    }

    fn card_delete_planned(&mut self, path: PathBuf, plan: Result<Plan, String>) {
        let synced = self.sync.get().prefs.enabled && (self.sync.get().prefs.saves || self.sync.get().prefs.states);
        let Some(open) = self.card.as_mut().filter(|o| o.path == path) else { return };
        let info = plan.as_ref().map(|p| DeleteInfo {
            game_bytes: p.game_bytes(),
            files: p.game.len(),
            names: p.game.iter().take(2).map(|i| i.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect(),
            kept_files: p.saves.len() + p.states.len() + p.history.len(),
            kept_bytes: p.kept_bytes(),
        });
        open.card.delete_info(info.map_err(|e| e.clone()), synced);
        if let Ok(p) = plan {
            self.storage.plan = Some((path, p));
        }
    }

    /// Why no game may be deleted now: one runs or is starting (its files are open), or Kids Mode is on.
    pub(crate) fn delete_refused(&self) -> Option<&'static str> {
        if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
            Some("A game is running. Quit the game before deleting one.")
        } else if self.kids_live() {
            Some("Games can't be deleted in Kids mode.")
        } else {
            None
        }
    }

    /// The second A on Delete: on a thread.
    pub(crate) fn card_delete(&mut self, with_saves: bool) {
        if let Some(why) = self.delete_refused() {
            if let Some(open) = self.card.as_mut() {
                open.card.delete_failed(why.into());
            }
            return;
        }
        let Some(open) = self.card.as_ref() else { return };
        let Some((path, plan)) = self.storage.plan.take().filter(|(p, _)| *p == open.path) else { return };
        self.delete_planned(path, plan, with_saves);
    }

    /// Delete the game `path` of `system` from the web companion: worked out and deleted on a thread, as the card does;
    /// the result comes back as the card's (`card_deleted`), so every list forgets it the same way.
    pub(crate) fn delete_game(&mut self, system: String, path: PathBuf, with_saves: bool) -> Result<(), String> {
        if let Some(why) = self.delete_refused() {
            return Err(why.into());
        }
        if !self.systems.iter().any(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system) && s.games.iter().any(|g| g.path == path)) || std::fs::symlink_metadata(&path).is_err() {
            return Err("That game is not on the Pocket any more.".into());
        }
        if !game_files::can_delete(&path) {
            return Err("Games can't be deleted on this device: their folder is read only.".into());
        }
        let (proxy, es, data) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        let saves_dir = own_saves_dir(&path);
        let shared = !self.same_name_games(&system, &path).is_empty();
        let shared_saves = self.shares_battery_save(&system, &path, saves_dir.as_deref());
        println!("library: deleting {} from the web companion{}", path.display(), if with_saves { ", with saves and states" } else { "" });
        std::thread::spawn(move || {
            let protected = protected_folders(&es, &data);
            let states = pocket_ui::slots::states_dir();
            let history = Some((pocket_ui::save_history::default_root(), pocket_ui::save_history::default_save_root()));
            let result = game_files::plan(&system, &path, &Places { states: &states, data: &data, protected: &protected, shared, shared_saves, saves_dir, history }).and_then(|plan| game_files::delete(&plan, with_saves, &protected));
            let _ = proxy.send_event(UserEvent::Storage(Event::Deleted(path, result)));
        });
        Ok(())
    }

    fn delete_planned(&mut self, path: PathBuf, plan: Plan, with_saves: bool) {
        println!("library: deleting {} ({} files{})", path.display(), plan.files(with_saves), if with_saves { ", with saves and states" } else { "" });
        let (proxy, es, data) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        std::thread::spawn(move || {
            let protected = protected_folders(&es, &data);
            let result = game_files::delete(&plan, with_saves, &protected);
            let _ = proxy.send_event(UserEvent::Storage(Event::Deleted(path, result)));
        });
    }

    fn card_deleted(&mut self, path: PathBuf, result: Result<u64, String>) {
        match result {
            Err(e) => {
                eprintln!("library: {} not deleted: {e}", path.display());
                if let Some(open) = self.card.as_mut().filter(|o| o.path == path) {
                    open.card.delete_failed(e);
                }
            }
            Ok(freed) => {
                println!("library: {} deleted, {} freed", path.display(), storage::size(freed));
                let name = self.card.as_ref().filter(|o| o.path == path).map(|o| o.name.clone());
                if name.is_some() {
                    self.card = None;
                }
                self.game_left_the_list(&path);
                if self.recents.remove(&path) {
                    self.rebuild();
                }
                self.favorites.remove(&path);
                // Shelf space: its place on the shelf is free, no empty case stands for it.
                if self.shelf_space.put_away(&path) {
                    // Not written, the file names a game the card no longer has: it is left out wherever the shelf is shown.
                    if let Err(e) = self.shelf_space.save(&self.data_dir) {
                        eprintln!("shelf space: not saved: {e}");
                    }
                    self.rebuild();
                }
                if self.library.is_hidden(&path) {
                    let _ = self.library.set_hidden(&path, false);
                }
                self.storage.changed();
                let name = name.unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                self.toast = Some((format!("Deleted {name}: {} freed.", storage::size_localized(freed)), Instant::now()));
                self.history_card_closed(&path);
            }
        }
    }

    /// The picture cache was cleared: nothing of it stays on screen from memory, and the automatic download may look
    /// for every game again (unless one runs: it ends first).
    fn pictures_cleared(&mut self) {
        self.covers.clear();
        self.pictures_changed();
        if !self.cover_run.running() {
            self.cover_run = Default::default();
        }
        self.auto_covers("picture cache cleared");
    }

    /// The list from the last rescan still waiting to go in, else the list on screen.
    fn library_ui_pending_or_shown(&self) -> Vec<pocket_ui::library::System> {
        self.library_pending().cloned().unwrap_or_else(|| self.systems.clone())
    }

    // ---- painting -------------------------------------------------------------------------------------------------

    pub(crate) fn paint_storage(&mut self, c: &mut Canvas) {
        let Some(page) = self.storage.page.take() else { return };
        self.paint_storage_page(c, &page);
        self.storage.page = Some(page);
    }

    fn paint_storage_page(&mut self, c: &mut Canvas, page: &StoragePage) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, type_scale::row(ROW_H, 34), 34u32);
        self.status_pill(c);
        let title = match page.view {
            View::Main => SETTINGS_NAME,
            View::Systems => "Games by system",
            View::Hidden => "Hidden games",
        };
        let title_w = self.text.draw(c, Face::Title, 50, pad + NU_BTN_PAD, pad + 58, pal().chalk, title);
        if page.measuring && page.usage.is_some() {
            // The numbers below are from an earlier visit; the new ones are being counted.
            self.text.draw(c, Face::Body, NU_SMALL, pad + NU_BTN_PAD + title_w + 24, pad + 58, pal().quiet, "Updating…");
        }
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let list_bottom = pocket_ui::kit::hint_bar_top(c.h) - 16 - DETAILS_H;
        let visible = (((list_bottom - top) / row) as usize).max(3);
        // (name, value, value in the alert colour)
        let rows: Vec<(String, String, bool)> = match page.view {
            View::Main => page
                .rows()
                .iter()
                .map(|r| {
                    let name = match r {
                        Row::Free => "Free on the SD card".to_string(),
                        Row::Kind(k) => k.label().to_string(),
                        Row::Earlier => "Earlier states".to_string(),
                        Row::SaveHistory => "Older saves".to_string(),
                        Row::Hidden => "Hidden games".to_string(),
                        Row::Health => "SD card check".to_string(),
                    };
                    let alert = (*r == Row::Free && page.low()) || (*r == Row::Health && matches!(page.health, Some(Health::Errors | Health::ReadOnly)));
                    (name, page.value(*r), alert)
                })
                .collect(),
            View::Systems => page.usage.as_ref().map_or_else(Vec::new, |u| u.systems.iter().map(|(n, b)| (n.clone(), storage::size_localized(*b), false)).collect()),
            View::Hidden => page
                .hidden
                .iter()
                .map(|g| (g.name.clone(), pocket_ui::storage_page::hidden_value(&g.system, g.there, pocket_ui::device::android_profile()), false))
                .collect(),
        };
        let sel = if page.view == View::Main { page.sel } else { page.sub_sel };
        let first = super::window_start(sel, visible, rows.len());
        if rows.len() > visible {
            let track = visible as i32 * row;
            pocket_ui::kit::scrollbar(c, top, track, first, visible, rows.len());
        }
        if rows.is_empty() {
            // Never an empty list: what it would hold, in words.
            let (head, line) = match page.view {
                View::Hidden => ("No hidden games", "Hide one from its card: X on a game, then Hide from the shelf."),
                _ if pocket_ui::wifi::has_file_sharing() => ("No games on the SD card", "Add games over file sharing: Settings › Games › Add games."),
                _ => ("No games on the SD card", "Add some in Settings › Games › Add games."),
            };
            self.text.draw(c, Face::Title, 37, pad + NU_BTN_PAD, top + 60 + type_scale::grow(37), pal().text, head);
            let mut y = top + 110 + type_scale::grow(37) + type_scale::grow(NU_SMALL);
            for line in self.text.wrap_prose(Face::Body, NU_SMALL, line, right - pad - 2 * NU_BTN_PAD).into_iter().take(2) {
                self.text.draw(c, Face::Body, NU_SMALL, pad + NU_BTN_PAD, y, pal().quiet, &line);
                y += type_scale::line(NU_SMALL, 12);
            }
        }
        for (i, (name, value, alert)) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + type_scale::mid(font);
            let value_w = if value.is_empty() { 0 } else { self.text.width(Face::Body, font, value) + 40 };
            let name = self.text.fit(Face::Body, font, name, right - pad - 2 * NU_BTN_PAD - value_w);
            let selected = i == sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, &name);
            let color = match (alert, selected) {
                (true, false) => pal().alert,
                (_, true) => pal().ink,
                _ => pal().dust,
            };
            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, color, value);
        }
        self.hits.list(sel, rows.len(), 0.0, row as f32);

        let left = pad + NU_BTN_PAD;
        let width = c.w - pad - NU_BTN_PAD - left;
        let y0 = list_bottom + 14;
        c.rect(left, y0, width, 2, pal().spine);
        let (head, lines, warn) = match page.view {
            View::Main => page.details(),
            View::Systems => ("Games by system".into(), vec!["Largest first. To delete a game, open its card (X on the game), then Delete from the card.".into()], false),
            View::Hidden if page.hidden.is_empty() => ("Hidden games".into(), vec!["Hidden games vanish from the shelf, lists, search, Curator and web companion.".into()], false),
            View::Hidden => match &page.message {
                Some((m, _)) => ("Done".into(), vec![m.clone()], false),
                None => ("Hidden games".into(), vec!["Press A to restore it to the shelf, lists, search, Curator and web companion.".into()], false),
            },
        };
        let head = self.text.fit(Face::Title, 44, &head, width);
        let color = if warn { pal().alert } else { pal().chalk };
        self.text.draw(c, Face::Title, 44, left, y0 + 58 + type_scale::grow(44) / 2, color, &head);
        let mut y = y0 + 108 + type_scale::grow(44) + type_scale::grow(NU_SMALL) / 2;
        for text in lines {
            for line in self.text.wrap_prose(Face::Body, NU_SMALL, &text, width).into_iter().take(3) {
                if y > y0 + DETAILS_H - 10 {
                    break;
                }
                self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().text, &line);
                y += type_scale::line(NU_SMALL, 12);
            }
        }
        let mut hints: Vec<(&str, &str)> = vec![("B", "Back")];
        match page.view {
            View::Main => {
                if let Some(a) = page.a_hint() {
                    hints.push(("A", a));
                }
                if page.row() == Row::Kind(Kind::States) && page.busy.is_none() && page.confirm.is_none() {
                    hints.push(("< >", "Months"));
                }
            }
            View::Hidden if !page.hidden.is_empty() => hints.push(("A", "Show again")),
            _ => {}
        }
        self.nu_hints(c, &hints);
    }

    // ---- snapshots ------------------------------------------------------------------------------------------------

    /// `--snapshot storage[:<row>][:confirm|:health-wait|:health-errors|:health-readonly|:health-unknown|:low|:counting|:updating|:systems|:systems-empty|:hidden|:hidden-empty|:done|:unreadable]`: the page
    /// with a made-up card (64 GB, 812 MB free with `low`), that row selected (0 = Free on the card), the second-A
    /// question, a list, or the line after a clean-up.
    pub(crate) fn storage_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("storage") else { return false };
        if !(rest.is_empty() || rest.starts_with(':')) {
            return false;
        }
        let mut parts = rest.trim_start_matches(':').split(':');
        let first = parts.next().unwrap_or("");
        let (row, mode) = match first.parse::<usize>() {
            Ok(r) => (r, parts.next().unwrap_or("")),
            Err(_) => (0, first),
        };
        let roots = Roots::device(&self.data_dir);
        let hidden = match mode {
            "hidden-empty" => Vec::new(),
            _ => vec![
                HiddenGame { path: "/storage/roms/gba/BIOS Test (Demo).gba".into(), name: "BIOS Test".into(), system: "GBA".into(), there: true },
                HiddenGame { path: "/storage/roms/psx/Racer (Disc 2).chd".into(), name: "Racer (Disc 2)".into(), system: "PS1".into(), there: true },
                HiddenGame { path: "/storage/roms/snes/Old Hack.sfc".into(), name: "Old Hack".into(), system: "SNES".into(), there: false },
            ],
        };
        let mut page = StoragePage::new(roots.clone(), Vec::new(), hidden, storage::now());
        if mode != "counting" {
            let mut usage = demo_usage(&roots, mode == "low", mode == "unreadable");
            if mode == "systems-empty" {
                usage.systems.clear();
            }
            page.event(PageEvent::Measured(Box::new(usage)));
        }
        page.sel = row.min(page.rows().len() - 1);
        match mode {
            "confirm" => {
                page.press(CONFIRM, CONFIRM, CANCEL);
            }
            "systems" => {
                page.view = View::Systems;
                page.sub_sel = 1;
            }
            "systems-empty" => page.view = View::Systems,
            "hidden" | "hidden-empty" => page.view = View::Hidden,
            "done" => page.event(PageEvent::Cleaned(Cleanup::OldStates(6), Ok(2_140_000_000))),
            // The numbers of an earlier visit, a new walk out.
            "updating" => page.measuring = true,
            _ => {}
        }
        // The card check of a made-up card: no errors, unless the state says otherwise; "health-wait": not in yet.
        page.health = match mode {
            "health-wait" => None,
            "health-errors" => Some(Health::Errors),
            "health-readonly" => Some(Health::ReadOnly),
            "health-unknown" => Some(Health::Unknown),
            _ => Some(Health::Fine),
        };
        self.storage.page = Some(page);
        self.settings_page = Some(SettingsPage::Storage);
        true
    }

    /// `--snapshot card-manage:<system>:<name>[:row|:hide|:delete|:delete-one|:armed|:saves|:working|:error]` (the card of that
    /// game with Delete from the card selected, Hide from the shelf selected, the delete sheet with made-up sizes,
    /// armed, with saves and states and Sync on, before the sizes are in, a game no longer there), and
    /// `storage-notice` (Home with the low-space notice).
    pub(crate) fn storage_shelf_snapshot(&mut self, state: &str) -> bool {
        if state == "storage-notice" {
            self.notice = Some(storage::low_notice_leading(812_000_000, pocket_ui::device::android_profile()));
            return true;
        }
        let Some(rest) = state.strip_prefix("card-manage:") else { return false };
        let parts: Vec<&str> = rest.split(':').collect();
        let (sys, name, mode) = (parts.first().copied().unwrap_or(""), parts.get(1).copied().unwrap_or(""), parts.get(2).copied().unwrap_or("row"));
        let found = self.systems.iter().position(|s| pocket_ui::region_pairs::same_shelf(&s.name, &sys)).and_then(|s| {
            let g = self.systems[s].games.iter().position(|g| g.name.to_lowercase().contains(&name.to_lowercase()))?;
            Some((s, g))
        });
        let Some((s, g)) = found else {
            eprintln!("card-manage:{rest}: no such game");
            return true;
        };
        let (system, gname, path) = (self.systems[s].name.clone(), self.systems[s].games[g].name.clone(), self.systems[s].games[g].path.clone());
        self.show_card(Item::Game(s, g), system, gname, path);
        let Some(open) = self.card.as_mut() else { return true };
        open.card.show_record();
        let info = || DeleteInfo { game_bytes: 2_310_000_000, files: 3, names: vec!["Racer.cue".into(), "Racer (Track 1).bin".into()], kept_files: 4, kept_bytes: 41_200_000 };
        if matches!(mode, "delete" | "delete-one" | "armed" | "saves" | "working" | "error") {
            open.card.mode = Mode::Delete(pocket_ui::game_card::DeleteSheet { info: None, with_saves: false, sel: 1, armed: false, synced: false, busy: false, a_ready_at: None });
            match mode {
                "working" => {}
                "error" => open.card.delete_info(Err("The game's file is no longer on the SD card.".into()), false),
                "delete-one" => open.card.delete_info(Ok(DeleteInfo { game_bytes: 4_000_000, files: 1, names: vec!["Advance Wars.gba".into()], kept_files: 0, kept_bytes: 0 }), false),
                _ => open.card.delete_info(Ok(info()), mode == "saves"),
            }
            if mode == "armed" {
                open.card.press(CONFIRM);
            }
            if mode == "saves" {
                open.card.press(Button::Up);
                open.card.press(CONFIRM);
            }
        }
        true
    }

    /// After the first paint (which places the card's rows): Down onto Delete from the card (`:row`) or Hide from the
    /// shelf (`:hide`).
    pub(crate) fn storage_shelf_snapshot_after(&mut self, state: &str) {
        let Some(rest) = state.strip_prefix("card-manage:") else { return };
        let mode = rest.split(':').nth(2).unwrap_or("row");
        let want = match mode {
            "row" => RowKind::Delete,
            "hide" => RowKind::Hide,
            _ => return,
        };
        if let Some(open) = self.card.as_mut() {
            if let Some(i) = open.card.data.rows.iter().position(|r| r.kind == want) {
                open.card.focus_row(i);
            }
        }
    }
}

/// Where the game's saves are when not beside it (the Brick's and dArkOS's `POCKET_CORE_SAVE_DIR`), by the rule the web
/// companion's saves and Pocket Sync use (`web::saves::save_dir`).
fn own_saves_dir(game: &Path) -> Option<PathBuf> {
    let roots = pocket_ui::web::files::Roots::default();
    roots.saves.as_ref()?;
    pocket_ui::web::saves::save_dir(&roots, game)
}

/// The folders "Delete from the card" never takes: the games folder, every system's ROM folder, BIOS, states,
/// screenshots and backups, pocket-ui's data folder.
fn protected_folders(es: &Path, data: &Path) -> Vec<PathBuf> {
    let roms = PathBuf::from("/storage/roms");
    let mut out: Vec<PathBuf> = pocket_ui::library::all_systems(es).unwrap_or_default().into_iter().map(|s| s.path).collect();
    out.extend([roms.join("bios"), roms.join("savestates"), roms.join("screenshots"), roms.join("backup"), roms, PathBuf::from("/storage"), data.to_path_buf()]);
    out
}

/// A card for the snapshots: 64 GB with 41 GB free (812 MB with `low`), a PS2-heavy library.
fn demo_usage(roots: &Roots, low: bool, unreadable: bool) -> Usage {
    let mut u = Usage::default();
    for (k, n) in [
        (Kind::Games, 38_400_000_000),
        (Kind::States, 3_120_000_000),
        (Kind::Saves, 46_000_000),
        (Kind::Screenshots, 212_000_000),
        (Kind::Pictures, 341_000_000),
        (Kind::Logs, 31_000_000),
        (Kind::Backups, 1_200_000),
        (Kind::Other, 2_900_000_000),
    ] {
        u.set_bytes(k, n);
    }
    u.systems = vec![
        ("PlayStation 2".into(), 24_100_000_000),
        ("GameCube".into(), 8_300_000_000),
        ("PlayStation".into(), 4_900_000_000),
        ("Super Nintendo".into(), 610_000_000),
        ("Game Boy Advance".into(), 402_000_000),
        ("Game Boy".into(), 88_000_000),
    ];
    let old = storage::now() - 300 * 24 * 3600;
    u.auto_states = (0..14)
        .map(|i| storage::AutoState { path: roots.roms.join(format!("savestates/ps2/Game {i}.99.p2s")), system: "ps2".into(), base: format!("Game {i}"), bytes: 150_000_000, modified: old })
        .collect();
    u.earlier = 84_000_000;
    u.old_logs = vec![storage::Folder { path: roots.data.join("logs/boot-0007"), bytes: 18_000_000 }, storage::Folder { path: roots.data.join("logs/boot-0008"), bytes: 9_000_000 }];
    u.backups = (0..3).map(|i| storage::Folder { path: roots.backups.join(format!("b{i}")), bytes: 400_000 }).collect();
    u.free = Some((if low { 812_000_000 } else { 41_200_000_000 }, 63_900_000_000));
    u.unreadable = usize::from(unreadable) * 2;
    u
}

#[cfg(test)]
mod hide_line_tests {
    /// Android has no card of its own: its Hide row names the game's folder (RG Rotate on Android, 05.12.2026).
    #[test]
    fn android_hide_names_no_card() {
        assert!(!super::hide_line(true).contains("card"));
        assert!(super::hide_line(false).contains("card"));
    }
}
