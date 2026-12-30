//! Part of the pocket-ui binary: the App's side of the game card (`pocket_ui::game_card`), the play
//! status and notes (`pocket_ui::library_meta`) and the offline game facts (`pocket_ui::gamedb`).
//! Kept out of main.rs so the shelf only carries small hooks.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pocket_ui::game_card::{self, Card, CardData, ChoiceRow, CuratorRow, Out, RelatedGame, RowKind, Summary};
use pocket_ui::gamedb::{self, Choice, GameInfo, Owned};
use pocket_ui::gfx::Canvas;
use pocket_ui::library_meta::Status;
use pocket_ui::pad::Button;

use super::{stripe, system_label, system_short, App, Item, UserEvent};

/// Games listed under "More by" and "Other games in".
const RELATED_MAX: usize = 5;
/// Entries offered by "Wrong game? Choose another", before "None of these".
const CHOICES: usize = 6;

/// The open card and the game it is about.
pub(crate) struct OpenCard {
    pub card: Card,
    /// Facts from the offline entry/starter pack, before gamelist and derived-series additions. A new Connections
    /// catalog can rebuild those additions without preserving a stale inferred Series (`app_connections`).
    pub source_facts: Vec<(&'static str, String)>,
    pub item: Item,
    pub system: String,
    pub name: String,
    pub path: PathBuf,
    /// The Wikipedia article whose lead is being loaded or shown.
    pub article: Option<String>,
    /// The keepsake card over it, after the game was set to Completed (`app_completed_card`).
    pub keepsake: Option<pocket_ui::completed_card::Keepsake>,
}

/// `App::infos_warm_tick`: how long after the last button the library's facts are looked up ahead, and for how long
/// at a time.
const INFOS_WARM_AFTER: Duration = Duration::from_millis(1500);
const INFOS_WARM_BUDGET: Duration = Duration::from_millis(3);
/// 1 GiB handhelds (RK3326, H700, TrimUI Brick) share RAM with the emulator. On a large library
/// this many games account for tens of MiB of decoded facts and indexes, even when the shelf is idle.
const LARGE_LIBRARY_GAMES: usize = 20_000;

fn large_library_on_low_ram(is_rk3326: bool, small_memory: bool, game_count: usize) -> bool {
    (is_rk3326 || small_memory) && game_count >= LARGE_LIBRARY_GAMES
}

impl App {
    pub(crate) fn large_game_library_on_small_memory(&self) -> bool {
        large_library_on_low_ram(
            pocket_ui::device::current().model.is_some_and(|m| m.is_rk3326()),
            pocket_ui::device::small_memory(),
            self.systems.iter().map(|s| s.games.len()).sum::<usize>(),
        )
    }

    /// The facts for a game of the library, looked up once per file: the entry the player chose on the
    /// card, else the automatic match by the name its checksum gave (`app_identify`), else by its file name.
    pub(crate) fn game_info(&mut self, system: &str, path: &Path) -> Option<GameInfo> {
        if let Some(hit) = self.game_infos.get(path) {
            return hit.as_deref().cloned();
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let choice = self.library.get(path).choice;
        let identified = self.identify.names.get(path).cloned();
        if self.large_game_library_on_small_memory() {
            self.gamedb.retain_for(system);
        }
        let hit = self.gamedb.resolve_rom(system, stem, identified.as_deref(), choice.as_ref());
        self.infos_resolved += 1;
        self.game_infos.insert(path.to_path_buf(), hit.clone().map(Box::new));
        hit
    }

    /// Looks up the facts of the library's games ahead (`game_info`), in idle moments: the first card of a process
    /// needs all of them for "More by" and "Other games in" (`related_games`), and on the RG35XX Plus that took 205 of
    /// the first box's 240 ms with 1200 games (PERF-FEEL.md). From `INFOS_WARM_AFTER` without input, with nothing open
    /// and no game running, for at most `INFOS_WARM_BUDGET` of the UI thread at a time (one lookup more at worst: the
    /// first of a system reads its part of the database, ~30 ms there); when to come back while some are left.
    pub(crate) fn infos_warm_tick(&mut self, now: Instant) -> Option<Instant> {
        let idle = self.window.is_some()
            && self.card.is_none()
            && self.running.is_none()
            && self.pending_launch.is_none()
            && self.menu.is_none()
            && self.switcher.is_none()
            && self.settings_page.is_none()
            && self.sleep.state() == pocket_ui::sleep::State::Awake;
        if !idle || self.infos_warm.0 >= self.systems.len() {
            return None;
        }
        let due = self.start_work.rest_from(self.last_input)? + INFOS_WARM_AFTER;
        if now < due {
            return Some(due);
        }
        pocket_ui::mark!("shelf-warm", "infos");
        self.infos_warm_some(INFOS_WARM_BUDGET);
        (self.infos_warm.0 < self.systems.len()).then(|| now + Duration::from_millis(16))
    }

    /// Looks up games not looked up yet, from where the last call stopped, until `budget` of wall time is used (at
    /// least one lookup).
    pub(crate) fn infos_warm_some(&mut self, budget: Duration) {
        let t0 = Instant::now();
        while let Some(system) = self.systems.get(self.infos_warm.0) {
            let Some(game) = system.games.get(self.infos_warm.1) else {
                self.infos_warm = (self.infos_warm.0 + 1, 0);
                if self.infos_warm.0 == self.systems.len() {
                    pocket_ui::trace::step("game facts looked up ahead");
                    println!("game facts: the library's looked up ahead ({} lookups since the start)", self.infos_resolved);
                }
                continue;
            };
            self.infos_warm.1 += 1;
            if self.game_infos.contains_key(&game.path) {
                continue;
            }
            let (name, path) = (system.name.clone(), game.path.clone());
            self.game_info(&name, &path);
            if t0.elapsed() >= budget {
                return;
            }
        }
    }

    /// `--snapshot infos-warm-check:<system>` (tests/card_infos_warm.rs): the lookups the first card of a game of
    /// `system` makes, cold and after the idle look-ahead. Prints `infos-warm games=<n> cold=<n> warmed=<n>`.
    pub(crate) fn infos_warm_check(&mut self, system: &str) {
        self.shelf_snapshot("");
        let Some(s) = self.systems.iter().position(|x| pocket_ui::region_pairs::same_shelf(&x.name, &system)) else {
            println!("infos-warm no system {system}");
            return;
        };
        let games = self.systems.iter().map(|x| x.games.len()).sum::<usize>();
        let game = self.systems[s].games[0].clone();
        let open = |app: &mut App| {
            let before = app.infos_resolved;
            let _ = app.build_card(Item::Game(s, 0), system.to_string(), game.name.clone(), game.path.clone());
            app.infos_resolved - before
        };
        let cold = open(self);
        self.game_infos.clear();
        self.infos_warm = (0, 0);
        while self.infos_warm.0 < self.systems.len() {
            self.infos_warm_some(INFOS_WARM_BUDGET);
        }
        let warmed = open(self);
        // The checksums gave new names (`names_changed`): the facts go, and the look-ahead starts again.
        self.names_changed();
        while self.infos_warm.0 < self.systems.len() {
            self.infos_warm_some(INFOS_WARM_BUDGET);
        }
        let renamed = open(self);
        println!("infos-warm games={games} cold={cold} warmed={warmed} renamed={renamed}");
    }

    /// Resolves whether a per-game performance/compatibility profile is genuinely active for this game on the
    /// current runner and platform. Returns `None` for external Android emulator apps.
    fn card_game_profile(&self, system: &str, path: &Path) -> Option<pocket_ui::game_card_model::GameProfileHint> {
        let subject = self.this_game_subject(system, "", path)?;
        let tier = pocket_ui::device_tier::here();
        let android_profile = pocket_ui::device::android_profile();
        let profile = pocket_ui::this_game_page::resolve_subject_profile(&subject, &self.data_dir, tier, android_profile)?;
        let customised = if profile.standalone_armsx2 {
            pocket_ui::standalone_profiles::has_custom_overrides(&self.data_dir, path)
        } else {
            let s = pocket_ui::options::GameSettings::load(&self.data_dir, &subject.system, path);
            s.level == pocket_ui::options::Level::Game
                || profile.game_options.iter().any(|(k, v)| {
                    s.values
                        .get(&format!("{}{k}", pocket_ui::core_options::KEY_PREFIX))
                        .is_some_and(|sv| sv != v)
                })
        };
        Some(pocket_ui::game_card_model::GameProfileHint {
            summary: profile.summary,
            customised,
        })
    }

    /// X on a game: its card.
    pub(crate) fn open_card(&mut self) {
        let Some(item) = self.items.get(self.sel).copied() else { return };
        let Some((system, name, path)) = self.card_game(item) else { return };
        self.show_card(item, system, name, path);
    }

    /// The 3D box of the game on the shelf straight away (X held, R3: `box_key`), with its opening sound; its details are
    /// behind it for SELECT, and B puts it back on the shelf. A game without a box opens on its details.
    pub(crate) fn open_card_boxed(&mut self) {
        let tip = self.shelf_tip();
        let Some(item) = self.items.get(self.sel).copied() else { return };
        let Some((system, name, path)) = self.card_game(item) else { return };
        self.show_card(item, system, name, path);
        if tip == Some(pocket_ui::shelf::FirstGameTip::Details) && self.card.is_some() {
            self.set_game_tip(Some(pocket_ui::shelf::FirstGameTip::Status));
        }
        if self.card.as_mut().is_some_and(|open| open.card.show_box()) {
            self.play_sound(pocket_ui::ui_sound::opening(self.medium(item)));
            pocket_ui::ui_sound::played();
        }
    }

    /// Identity of the game currently selected on an unobstructed shelf; None when a launch or overlay is active or the
    /// selection is not a game with a card (e.g. a console, series or shelf).
    fn box_game_target(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() || !self.shelf_alone() {
            return None;
        }
        let item = self.items.get(self.sel).copied()?;
        let (system, _, path) = self.card_game(item)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.screen, self.sel, system, path).hash(&mut h);
        Some(h.finish())
    }

    /// A press on the shelf for `box_key`: true when it was X on a game (its release or hold decides) or R3 on a game (the
    /// box is open).
    pub(crate) fn box_key_pressed(&mut self, b: Button) -> bool {
        use pocket_ui::box_key::{Open, Press};
        match self.box_key.pressed(b, self.box_game_target(), Instant::now()) {
            Press::Pass => false,
            Press::Wait => true,
            Press::Now(Open::Box) => {
                self.open_card_boxed();
                true
            }
            Press::Now(Open::Details) => {
                self.open_details();
                true
            }
        }
    }

    /// A button let go on the shelf: X on a game opens its details (before `box_key::HOLD`) or its box (after it).
    pub(crate) fn box_key_released(&mut self, b: Button) {
        let target = self.box_game_target();
        match self.box_key.released(b, target, Instant::now()) {
            Some(pocket_ui::box_key::Open::Details) => self.open_details(),
            Some(pocket_ui::box_key::Open::Box) => self.open_card_boxed(),
            None => {}
        }
    }

    /// X still held on a game for `box_key::HOLD`: its box opens while X is down. Only on the page and game X went down on.
    pub(crate) fn box_hold_tick(&mut self) {
        if self.box_key.wake().is_none() {
            return;
        }
        let target = self.box_game_target();
        if target.is_none() || !self.on_press_page(Button::North) {
            self.box_key.disarm();
            return;
        }
        if self.box_key.due(target, Instant::now()).is_some() {
            let before = self.feedback_view();
            self.open_card_boxed();
            self.sound_after(pocket_ui::ui_sound::Input::Release(Button::North), before);
            self.request_redraw();
        }
    }

    /// A key of a snapshot's walk on the shelf: its press and its release, as a quick press of the pad.
    pub(crate) fn press_tap(&mut self, b: Button) {
        self.press(b);
        self.box_key_released(b);
    }

    /// The system, name and file of a game on the shelf; None for anything that is not a game.
    pub(crate) fn card_game(&self, item: Item) -> Option<(String, String, PathBuf)> {
        match item {
            Item::Recent(i) => self.recents.list.get(i).map(|r| (r.system.clone(), r.name.clone(), r.path.clone())),
            Item::Game(s, g) => {
                let system = self.systems.get(s)?;
                let game = system.games.get(g)?;
                Some((system.name.clone(), game.name.clone(), game.path.clone()))
            },
            _ => None,
        }
    }

    /// Builds the card of a game and starts loading its description if it isn't on the card yet.
    pub(crate) fn show_card(&mut self, item: Item, system: String, name: String, path: PathBuf) {
        let facts_of = (system.clone(), path.clone());
        let mut open = self.build_card(item, system, name, path);
        open.card.data.pick_several = self.pick_offered(item);
        open.card.show_details();
        open.card.short_system(system_short(&self.systems, &open.system));
        self.card = Some(open);
        // What ScreenScraper says of the game, for what the card lacks: read on a thread (`app_screenscraper`).
        self.screenscraper_card_facts(&facts_of.0, &facts_of.1);
        // A RomM game not on the card while Box art is for downloaded games: its pictures now (`App::romm_card_art`).
        self.romm_card_art(&facts_of.0, &facts_of.1);
    }

    /// A game's card, not shown yet: `show_card`.
    pub(crate) fn build_card(&mut self, item: Item, system: String, name: String, path: PathBuf) -> OpenCard {
        pocket_ui::trace::step("card begin");
        let started = Instant::now();
        let info = self.game_info(&system, &path).map(|i| i.sayable());
        pocket_ui::trace::step("card info ready");
        let mut data = self.card_data(&system, &name, &path, info.as_ref());
        data.leave_out_unsayable();
        pocket_ui::trace::step("card data ready");
        let source_facts = data.facts.clone();
        let article = info.as_ref().and_then(|i| i.enwiki.clone());
        // Wikipedia's text, when it is on the card's disk already, comes before anything else.
        let cached = article.as_ref().and_then(|t| pocket_ui::wiki_text::cached(&self.data_dir, t));
        // What the player's EmulationStation gamelist knows, for what pocket-ui's own data lacks (`gamelist::fill_card`).
        if let Some(e) = self.gamelist.index.get(&system, &path) {
            pocket_ui::gamelist::fill_card(&mut data, e, cached.is_some());
            data.leave_out_unsayable();
        }
        // RomM's description of a game of the paired server, when the gamelist has none (`romm`).
        if matches!(data.summary, Summary::None) {
            if let Some(text) = self.romm_summary(&system, &path) {
                data.summary = Summary::Romm(text);
            }
        }
        // Connections: which facts lead to the player's other games (a few lookups in the index, `app_connections`).
        self.card_connections(&mut data, &path);
        println!(
            "card {}: {} in {:?}",
            path.display(),
            info.as_ref().map_or("no entry", |i| i.qid.as_str()),
            started.elapsed()
        );
        pocket_ui::trace::step("card connections ready");
        let mut open = OpenCard {
            card: Card::new(data),
            source_facts,
            item,
            system,
            name,
            path,
            article: article.clone(),
            keepsake: None,
        };
        if let Some(title) = article {
            open.card.data.summary = match cached {
                Some(text) => Summary::Wikipedia { text, title },
                // The gamelist's description is on the card: no wait for Wikipedia, no request for it.
                None if matches!(open.card.data.summary, Summary::Gamelist(_) | Summary::Romm(_)) => open.card.data.summary.clone(),
                None => {
                    // Mock snapshots stay offline so a background fetch can never populate `wikipedia/` between paired runs.
                    if !(super::snapshot_run() && std::env::var_os("POCKETUI_MOCK").is_some()) {
                        let (proxy, dir) = (self.proxy.clone(), self.data_dir.clone());
                        std::thread::spawn(move || {
                            let text = pocket_ui::wiki_text::fetch(&dir, &title);
                            let _ = proxy.send_event(UserEvent::CardText { title, text });
                        });
                    }
                    Summary::Loading
                }
            };
        }
        open
    }

    /// The Wikipedia lead arrived (or could not be loaded).
    pub(crate) fn card_text(&mut self, title: String, text: Result<String, String>) {
        let Some(open) = self.card.as_mut().filter(|o| o.article.as_deref() == Some(title.as_str())) else {
            return;
        };
        // ScreenScraper's text in the player's language came first (`screenscraper_facts::fill_card`), or RomM's
        // (`card_facts_came`): it stays.
        if matches!(open.card.data.summary, Summary::ScreenScraper(_) | Summary::Romm(_)) {
            return;
        }
        open.card.data.summary = match text {
            Ok(text) => Summary::Wikipedia { text, title },
            Err(why) => Summary::Unavailable(why),
        };
    }

    /// The open card's rows made again. The selection stays on its row, wherever that is now; when it is gone, on the
    /// last one there is.
    pub(crate) fn card_rows_again(&mut self) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else { return };
        let rows = self.card_rows(&system, &path);
        let Some(open) = self.card.as_mut() else { return };
        let on = open.card.focus.map(|i| (i, open.card.data.rows.get(i).map(|r| r.kind)));
        open.card.data.rows = rows;
        open.card.refresh_sheet();
        if let Some((i, kind)) = on {
            let rows = &open.card.data.rows;
            let same = kind.and_then(|k| if rows.get(i).is_some_and(|r| r.kind == k) { Some(i) } else { rows.iter().position(|r| r.kind == k) });
            open.card.focus = same.or(rows.len().checked_sub(1).map(|last| i.min(last)));
        }
    }

    /// What a card or a box shows of the achievements, RomM and the syncs is there now, or is another (`path`: of this
    /// game; None: of any). A card or a box made before that left it out.
    pub(crate) fn card_facts_came(&mut self, path: Option<&Path>) {
        self.box_facts_came(path);
        let Some((system, path)) = self.card.as_ref().filter(|o| path.is_none_or(|p| o.path == p)).map(|o| (o.system.clone(), o.path.clone())) else {
            return;
        };
        let achievements = self.card_achievements(&system, &path);
        let romm = self.romm_summary(&system, &path);
        self.card_rows_again();
        if let Some(open) = self.card.as_mut() {
            open.card.data.achievements = achievements;
            // As when RomM's list is there as the card opens: its description comes before Wikipedia's, after every other.
            if let (Some(text), Summary::None | Summary::Loading | Summary::Unavailable(_)) = (romm, &open.card.data.summary) {
                open.card.data.summary = Summary::Romm(text);
            }
        }
        self.card_synced_again();
        self.romm_card_art(&system, &path);
        self.request_redraw();
    }

    /// The open card's line about its save's sync, made again.
    pub(crate) fn card_synced_again(&mut self) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else { return };
        let line = self.card_synced_line(&system, &path);
        if let Some(open) = self.card.as_mut().filter(|o| o.card.data.synced != line) {
            open.card.data.synced = line;
            self.request_redraw();
        }
    }

    fn card_synced_line(&self, system: &str, path: &Path) -> Option<String> {
        self.romm_card_line(system, path).or_else(|| self.pocket_sync_card_line(system, path))
    }

    /// RomM's description of a game of the paired server, once its list was read.
    pub(crate) fn romm_summary(&self, system: &str, path: &Path) -> Option<String> {
        self.romm.shown()?.catalog.as_ref()?.find(system, path)?.summary.clone()
    }

    /// Shortcuts under Your game, followed by the full-width rows in reading order.
    pub(crate) fn card_rows(&self, system: &str, path: &Path) -> Vec<CuratorRow> {
        let options = if system == pocket_ui::port_perf::SYSTEM ||
            (system == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile()) {
            None
        } else {
            self.this_game_subject(system, "", path).map(|subject| CuratorRow {
                kind: RowKind::GameOptions,
                title: "Game options".into(),
                line: subject.runner_label(),
            })
        };
        options.into_iter()
            .chain([CuratorRow { kind: RowKind::Artwork, title: "Artwork & match".into(), line: String::new() }])
            .chain(self.conflict_card_row(system, path))
            .chain(self.card_achievements_row(system, path))
            .chain(self.romm_download_card_row(system, path))
            .chain(self.curator_card_rows(path))
            .chain(self.card_screenshots_row(system, path))
            .chain(self.game_card_manual_row(system, path))
            .chain(self.romm_sync_card_row(system, path))
            .chain(self.card_save_history_row(system, path))
            .chain(self.card_crate_row(path))
            .chain(self.card_setup_row(system, path))
            .chain(self.card_manage_rows(path))
            .collect()
    }

    /// Whether on-the-fly soft patching applies to `(system, path)`: the game runs hosted in pocket-core and its
    /// file type is patchable (not a disc image, playlist, or folder).
    pub(crate) fn can_softpatch(&self, system: &str, path: &Path) -> bool {
        if path.as_os_str().is_empty() || !pocket_ui::softpatch::is_patchable(path, &[]) {
            return false;
        }
        let Some(sys) = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system)) else {
            return false;
        };
        let host = super::app_console::pocket_core_installed() || pocket_ui::play_route::phone().is_some();
        let (emulator, core) = self.route(sys, Some(path), host);
        super::Player::of(sys.own_id(path), &emulator, &core) == super::Player::Hosted
    }

    /// The edition shown in Game options, only for playable patches.
    pub(crate) fn patch_option(&self, system: &str, path: &Path) -> Option<String> {
        if !self.can_softpatch(system, path) {
            return None;
        }
        let all = pocket_ui::softpatch::find_all(path);
        let active = pocket_ui::softpatch::active_entry(&self.data_dir, path);
        // Also for a chosen patch that isn't there any more: here the player takes another one.
        if all.is_empty() && active.is_none() {
            return None;
        }
        let line = match active {
            Some(entry) if all.len() > 1 => format!("{} (+{})", entry.label, all.len() - 1),
            Some(entry) => entry.label,
            None => pocket_ui::i18n::tr("Original (unpatched)"),
        };
        Some(line)
    }

    /// Opens the soft-patch picker on the currently open game card.
    pub(crate) fn open_patch_picker_for_card(&mut self) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else { return };
        if !self.can_softpatch(&system, &path) {
            return;
        }
        let all = pocket_ui::softpatch::find_all(&path);
        let active = pocket_ui::softpatch::active_entry(&self.data_dir, &path);
        if all.is_empty() && active.is_none() {
            return;
        }
        let missing = active.clone().filter(|a| all.iter().all(|e| e.id != a.id));
        let mut rows = vec![pocket_ui::game_card::PatchRow {
            id: pocket_ui::softpatch::CHOICE_NONE.into(),
            title: "Original (unpatched)".into(),
            meta: "Separate saves".into(),
            current: active.is_none(),
            translate_title: true,
        }];
        for entry in all {
            let current = active.as_ref().is_some_and(|a| a.id == entry.id);
            let meta = match entry.format {
                pocket_ui::softpatch::Format::Ips => "IPS · Separate saves",
                pocket_ui::softpatch::Format::Bps => "BPS · Separate saves",
                pocket_ui::softpatch::Format::Ups => "UPS · Separate saves",
            };
            rows.push(pocket_ui::game_card::PatchRow {
                id: entry.id,
                title: entry.label,
                meta: meta.into(),
                current,
                translate_title: false,
            });
        }
        if let Some(entry) = missing {
            rows.push(pocket_ui::game_card::PatchRow { id: entry.id, title: entry.label, meta: "Not on the SD card any more".into(), current: true, translate_title: false });
        }
        if let Some(open) = self.card.as_mut() {
            open.card.open_patch_picker(rows);
        }
    }

    /// Persists a soft-patch choice from the card's picker and refreshes the card, saves view, Continue state, and
    /// Fan Edition badge live.
    fn apply_patch_choice(&mut self, choice: String) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else { return };
        let saved = pocket_ui::softpatch::set_selected_choice(&self.data_dir, &path, Some(&choice));
        let patchable = self.can_softpatch(&system, &path);
        let all = if patchable { pocket_ui::softpatch::find_all(&path) } else { Vec::new() };
        let active = if patchable { pocket_ui::softpatch::active_entry(&self.data_dir, &path) } else { None };
        let active_files = active.as_ref().map(|e| e.files.clone()).unwrap_or_default();
        let core = self.core_for_path(&system, &path);
        let patch_line = pocket_ui::softpatch::card_line(active.as_ref(), all.len());
        let fan_edition = patchable && pocket_ui::softpatch::show_fan_edition(&self.data_dir, &system, &path);
        let saves = game_card::CardSaves::of_core_patched(&system, &path, stripe(&system), &core, &active_files);
        let rows = self.card_rows(&system, &path);
        if let Some(open) = self.card.as_mut() {
            open.card.data.patch = patch_line;
            open.card.data.fan_edition = fan_edition;
            open.card.data.saves = saves;
            open.card.data.rows = rows;
            open.card.refresh_sheet();
        }
        let edition = self.patch_option(&system, &path);
        if let Some(page) = self.this_game.as_mut() {
            page.set_patch(edition);
        }
        self.cabinet.patch_changed(&path);
        self.big_patch_changed();
        self.frozen_refresh();
        let msg = match active {
            Some(entry) => format!("Patch: {}", entry.label),
            None => pocket_ui::i18n::tr("Original (unpatched)"),
        };
        if saved {
            self.toast = Some((msg, std::time::Instant::now()));
        } else {
            self.warn("Could not save the patch choice.");
        }
    }

    pub(crate) fn card_data(&mut self, system: &str, name: &str, path: &Path, info: Option<&GameInfo>) -> CardData {
        // Which games of the system have a real manual: read once on a thread, the row comes with it (`app_manual`).
        self.game_manual_listing(system);
        let meta = self.library.get(path);
        let played = self.recents.list.iter().find(|r| r.path == path).map(|r| (r.last_played, r.play_secs));
        let mut data = CardData {
            title: name.to_string(),
            system: system_label(&self.systems, system),
            stripe: stripe(system),
            matched: info.is_some(),
            listed_as: None,
            year: None,
            players: None,
            facts: Vec::new(),
            scores: None,
            sentence: None,
            summary: Summary::None,
            played,
            ever_played: self.play_evidence(path).ever_played(),
            sessions: meta.sessions,
            status: meta.status,
            suggestion: self.library.suggestion(path, played.map_or(0, |p| p.1)),
            rating: meta.rating,
            note: meta.note,
            more_by: None,
            series: None,
            rows: self.card_rows(system, path),
            achievements: None,
            // How long the charge lasts in this game, from memory (`battery_games`); "Measuring this game…" before,
            // "Loading…" in the moments before the sampler has read its files.
            synced: self.card_synced_line(system, path),
            battery: pocket_ui::battery_history::game_card(&pocket_ui::battery_games::Key::new(system, path, ""), &system_short(&self.systems, system)),
            // A port: its performance and fan, and the busy-core hint (`app_port_perf`).
            port: self.port_card_line(system, path),
            app_game: system == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile(),
            artwork: self.card_cover_rows(system, path),
            console_page: pocket_ui::consoles::for_system(system).is_some() && self.systems.iter().any(|s| pocket_ui::region_pairs::same_shelf(&s.name, system)),
            port_update: system == pocket_ui::port_perf::SYSTEM && path.file_name().and_then(|n| n.to_str()).is_some_and(pocket_ui::ports::update_waiting),
            // Just Play's card sets the reason after the card is made (`app_curator`).
            surprise: None,
            // `gamelist::fill_card` sets it (`show_card`).
            from_gamelist: false,
            from_screenscraper: false,
            // A phone game's keys are no console's: which button is OK and which are the soft keys.
            keys: (system == "j2me").then_some(pocket_ui::j2me_keys::CARD_LINE),
            // Active soft patch (a few file checks, no reading): pocket-core applies it at the start (`softpatch`).
            patch: if self.can_softpatch(system, path) {
                let all = pocket_ui::softpatch::find_all(path);
                let active = pocket_ui::softpatch::active_entry(&self.data_dir, path);
                pocket_ui::softpatch::card_line(active.as_ref(), all.len())
            } else {
                None
            },
            fan_edition: self.can_softpatch(system, path) && pocket_ui::softpatch::show_fan_edition(&self.data_dir, system, path),
            // The title is already on the card; reserve the problem's room for the cause and remedy. The start
            // notice still names the game in full (`library_cache::empty_game`).
            broken: (pocket_ui::library_cache::is_empty_file(path) && !pocket_ui::hostsys::is_installed_splore(path))
                .then(|| "File is empty (0 bytes). Recopy the ROM to your SD card.".into()),
            cover_note: self.card_cover_note(system, path),
            favorite: self.favorites.contains(path),
            // Its save slots on their medium (`save_media`): a few file checks, pocket-core's games only, isolated per patch.
            saves: {
                let core = self.core_for_path(system, path);
                let active_files = if self.can_softpatch(system, path) {
                    pocket_ui::softpatch::active_patches(&self.data_dir, path)
                } else {
                    Vec::new()
                };
                game_card::CardSaves::of_core_patched(system, path, stripe(system), &core, &active_files)
            },
            // Set when painted, from the shelf's latest read (`paint_card`).
            continue_at: None,
            hardcore: false,
            progress: None,
            progress_achievements: false,
            case_art: None,
            case_meter: None,
            progress_card: None,
            // The facts that lead to the player's other games (`show_card`, `app_connections`).
            links: Vec::new(),
            plain: false,
            // `show_card` says so for a game on a shelf list.
            pick_several: false,
            // The photos in its case (`app_album`): one small file read; none at all while Photos of big moments is off.
            album: self.moment_photos.then(|| self.card_album(system, path)),
            game_profile: self.card_game_profile(system, path),
        };
        pocket_ui::trace::step("card base ready");
        if data.play_evidence().files {
            self.remember_played_files(path);
            data.ever_played = true;
        }
        // RetroAchievements: what is known, and a lookup in the background when that is old (`app_achievements`).
        data.achievements = { self.card_achievements(system, path) };
        // Hardcore (`achievements::hardcore`): two small files, the account and the game's tally; pocket-core's games only.
        data.hardcore = data.saves.is_some() && pocket_ui::achievements::hardcore::at_start(&self.data_dir, system, path);
        // A game of the starter pack (docs/STARTER-PACK.md): whose it is and under what licence it may be shared.
        if let Some(g) = path.file_name().and_then(|n| n.to_str()).and_then(|n| pocket_ui::starter::find(system, n)) {
            data.facts.push(("By", g.author.clone()));
            data.facts.push(("Licence", g.license_short.clone()));
        }
        pocket_ui::trace::step("card extras ready");
        let Some(info) = info else { return data };
        data.year = info.year;
        data.players = gamedb::players_text(info);
        let join = |v: &[String], n: usize| (!v.is_empty()).then(|| v.iter().take(n).cloned().collect::<Vec<_>>().join(", "));
        for (label, value) in [
            ("Developer", join(&info.developers, 2)),
            ("Publisher", join(&info.publishers, 2)),
            ("Genre", join(&info.genres, 2).map(|g| capitalise(&g.replace(" video game", "")))),
            ("Series", join(&info.series, 1)),
        ] {
            if let Some(v) = value {
                data.facts.push((label, v));
            }
        }
        let scores = gamedb::top_scores(info, 2);
        if !scores.is_empty() {
            data.scores = Some(format!("{} · via Wikidata", scores.join(" · ")));
        }
        if words_key(&info.label) != words_key(name) {
            data.listed_as = Some(info.label.clone());
        }
        data.sentence = game_card::sentence(info);
        // Only an interactive card needs related-game lists: this clones/resolves the whole library.
        // Passive browsing on a 1 GB A55 must stay proportional to the selected game.
        pocket_ui::trace::step("card facts ready");
        {
            let related = self.related_games(info, path);
            data.more_by = related.0;
            data.series = related.1;
        }
        data
    }

    /// "More by" and "Other games in" from the player's own library.
    #[allow(clippy::type_complexity)]
    fn related_games(&mut self, info: &GameInfo, path: &Path) -> (Option<(String, Vec<RelatedGame>)>, Option<(String, Vec<RelatedGame>)>) {
        let missing: Vec<(String, PathBuf)> = self
            .systems
            .iter()
            .flat_map(|s| s.games.iter().map(move |g| (&s.name, &g.path)))
            .filter(|(_, p)| !self.game_infos.contains_key(*p))
            .map(|(s, p)| (s.clone(), p.clone()))
            .collect();
        for (system, path) in missing {
            self.game_info(&system, &path);
        }
        let infos = &self.game_infos;
        let library: Vec<Owned> = self.systems
            .iter()
            .flat_map(|s| s.games.iter().map(move |g| Owned {
                system: &s.name,
                path: &g.path,
                name: &g.name,
                info: infos.get(&g.path).and_then(|i| i.as_deref()),
            }))
            .collect();
        let r = gamedb::related(info, path, &library);
        let to_list = |(key, owned): (String, Vec<Owned>)| {
            let list = owned
                .iter()
                .take(RELATED_MAX)
                .map(|o| RelatedGame {
                    name: o.name.to_string(),
                    system: system_short(&self.systems, o.system),
                    stripe: stripe(o.system),
                    year: o.info.and_then(|i| i.year),
                })
                .collect();
            (key, list)
        };
        (r.by_developer.map(to_list), r.in_series.map(to_list))
    }

    pub(crate) fn card_input(&mut self, b: Button) {
        self.card_input_at(b, Instant::now());
    }

    /// A button let go on the card: Spin the box's held turn runs out, its held tilt comes back (`game_card::Inspect`).
    pub(crate) fn card_release(&mut self, b: Button, now: Instant) {
        if let Some(open) = self.card.as_mut() {
            open.card.release(b, now);
        }
    }

    /// `card_input` at `now` (the snapshots' simulated time for Spin the box).
    pub(crate) fn card_input_at(&mut self, b: Button, now: Instant) {
        // The keepsake over the card takes every button until A or B puts it away (`app_completed_card`).
        if self.keepsake_input(b) {
            return;
        }
        // SELECT over a notice with a page of the manual is the notice's (`close_notice_pad` opens that page when SELECT is
        // let go; the press itself goes on for the SELECT chords). The card must not also turn to the box or the page with
        // it: B from the manual found the box behind it (05.12.2026, the navigation explorer in Android's handheld view).
        if b == Button::Select && self.notice_can_close() && self.notice.as_ref().is_some_and(|n| n.more_at().is_some()) {
            return;
        }
        // Any button ends a sticker landing on the box's case or lifting off it: it sits (or is gone) at once.
        self.end_sticker_press();
        let tip = self.card_tip();
        let action_tip = self.card_tip_for_action();
        let Some(open) = self.card.as_mut() else { return };
        let out = open.card.press_at(b, now);
        if tip.is_some() && b == Button::South {
            self.skip_tips();
        } else if action_tip == Some(pocket_ui::shelf::FirstGameTip::Status)
            && matches!(open.card.mode, game_card::Mode::Status { .. }) {
            self.set_game_tip(Some(pocket_ui::shelf::FirstGameTip::Options));
        }
        let open = self.card.as_mut().unwrap();
        match out {
            Out::None => {
                self.flush_pending_sticker_press();
            }
            Out::Back => {
                let path = open.path.clone();
                self.card = None;
                self.cabinet.pending_press = None;
                // Opened from Curator → History or the review: back to it (`app_history`).
                self.history_card_closed(&path);
            }
            Out::Play => {
                let target = (open.system.clone(), open.name.clone(), open.path.clone());
                self.launch_from_overlay(target.0, target.1, target.2);
            }
            Out::SetStatus(status) => {
                let path = open.path.clone();
                let before = self.library.status(&path);
                let saved = self.library.set_status(&path, status);
                let keepsake = saved.is_ok() && pocket_ui::completed_card::opens_on(before, status);
                if saved.is_ok() {
                    // Play history: "Completed in 2026" needs the day (`play_log`).
                    pocket_ui::play_log::status(&open.system, &open.name, &path, status);
                }
                self.card_saved(saved, &format!("Status: {}", status.label()));
                self.curator.touch();
                // Just finished: the keepsake card comes up over the card (`app_completed_card`).
                if keepsake {
                    self.open_keepsake(true);
                }
            }
            Out::Keepsake => self.open_keepsake(false),
            // Cozy extras' "Pick several games": this game marked on the shelf, more to come (`app_pick`).
            Out::PickSeveral => self.pick_start(),
            Out::SetRating(rating) => {
                let path = open.path.clone();
                let saved = self.library.set_rating(&path, rating);
                let msg = match rating {
                    0 => "Rating removed".to_string(),
                    1 => "Rated 1 star".to_string(),
                    n => format!("Rated {n} stars"),
                };
                self.card_saved(saved, &msg);
                // The Lens's My rating, the shelves' order and the taste profile follow.
                self.curator.touch();
            }
            // Just Play's card: another pick, on its own card (`app_curator`).
            Out::Another => self.curator_just_play_card(false),
            Out::Row(RowKind::Crate) => self.card_crate_action(),
            Out::Row(kind) => self.curator_card_row(kind),
            Out::SetPatch(choice) => self.apply_patch_choice(choice),
            // A port has one emulator: START is its Performance & fan instead (`app_port_perf`).
            Out::Emulator if open.system == pocket_ui::port_perf::SYSTEM => self.open_port_perf_for_card(),
            Out::Emulator => {
                self.this_game_for_card();
                if action_tip == Some(pocket_ui::shelf::FirstGameTip::Options) && self.this_game.is_some() {
                    self.set_game_tip(None);
                    self.tip_check_until = Some(Instant::now() + Duration::from_millis(1600));
                }
            }
            Out::Details { boxed: true } => {
                let item = open.item;
                self.play_sound(pocket_ui::ui_sound::opening(self.medium(item)));
                pocket_ui::ui_sound::played();
            }
            Out::Details { boxed: false } => {}
            // Manual & media's Spin the box: the case comes out as the box does (`app_box_spin::paint_inspect`).
            Out::Inspect => {
                let item = open.item;
                println!("spin the box: {}", open.path.display());
                self.play_sound(pocket_ui::ui_sound::opening(self.medium(item)));
                pocket_ui::ui_sound::played();
            }
            Out::RunsOn => {
                let (system, name, path) = (open.system.clone(), open.name.clone(), open.path.clone());
                if !self.open_emu_choice(&system, Some((&name, &path)), super::app_emu_choice::Opener::Shelf) {
                    pocket_ui::ui_sound::refuse();
                }
            }
            Out::Favourite => {
                let (system, name, path) = (open.system.clone(), open.name.clone(), open.path.clone());
                let starred = self.toggle_game_favorite(&system, &name, &path);
                if let Some(open) = self.card.as_mut() { open.card.data.favorite = starred; }
            }
            // Delete from the card, Hide from the shelf (`app_storage`).
            Out::Hide => self.card_hide(),
            Out::Console => self.open_console_from_card(),
            Out::PlanDelete => self.card_plan_delete(),
            Out::Delete { with_saves } => self.card_delete(with_saves),
            Out::SetNote(note) => {
                let path = open.path.clone();
                let saved = self.library.set_note(&path, &note);
                self.card_saved(saved, if note.is_empty() { "Note removed" } else { "Note saved" });
            }
            // A on a developer, publisher, series or genre: the player's games with it (`app_connections`).
            Out::Connection(i) => self.open_connection(i),
            // The second A of a photo's delete in the open case (`app_album`).
            Out::DeletePhoto(file) => self.album_delete(&file),
            Out::AlbumOpened => self.album_opened(),
            Out::ChooseGame => {
                let (system, path) = (open.system.clone(), open.path.clone());
                let rows = self.choice_rows(&system, &path);
                if let Some(open) = self.card.as_mut() {
                    open.card.open_chooser(rows);
                }
            }
            Out::SetChoice(choice) => {
                let (item, system, name, path) = (open.item, open.system.clone(), open.name.clone(), open.path.clone());
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                // Picking what the name finds anyway is the automatic match again, not a pin.
                let identified = self.identify.names.get(&path).cloned();
                let automatic = self.gamedb.lookup_rom(&system, &stem, identified.as_deref()).map(|g| g.qid);
                let keep = match &choice {
                    Choice::Entry(q) if Some(q) == automatic.as_ref() => None,
                    other => Some(other.clone()),
                };
                let saved = self.library.set_choice(&path, keep);
                self.game_infos.remove(&path);
                let now = self.game_info(&system, &path).map(|g| g.label);
                self.show_card(item, system, name, path);
                self.card_saved(saved, &now.map_or("No facts for this game".to_string(), |l| format!("Now: {l}")));
            }
        }
    }

    /// The entries "Wrong game? Choose another" offers: the closest names of the system, the one shown now
    /// among them, then "None of these".
    fn choice_rows(&mut self, system: &str, path: &Path) -> Vec<ChoiceRow> {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let now = self.game_info(system, path);
        let mut games = self.gamedb.candidates(system, &stem, CHOICES);
        if let Some(now) = &now {
            if !games.iter().any(|g| g.qid == now.qid) {
                games.pop();
                games.insert(0, now.clone());
            }
        }
        let short = system_short(&self.systems, system);
        let mut rows: Vec<ChoiceRow> = games
            .into_iter()
            .map(|g| {
                let mut meta = vec![short.clone()];
                meta.extend(g.year.map(|y| y.to_string()));
                meta.extend(g.developers.first().cloned());
                ChoiceRow {
                    current: now.as_ref().is_some_and(|n| n.qid == g.qid),
                    title: g.label,
                    meta: meta.join(" · "),
                    choice: Choice::Entry(g.qid),
                }
            })
            .collect();
        rows.push(ChoiceRow {
            title: "None of these".into(),
            meta: "No facts for this game".into(),
            choice: Choice::NoEntry,
            current: now.is_none(),
        });
        rows
    }

    /// Starts loading the cards' descriptions in the background when it may run: the rules of the automatic
    /// covers (`BackgroundRun::decide`: online, no game, not running already). The worker matches the games
    /// itself, so the shelf doesn't wait for it.
    pub(crate) fn auto_texts(&mut self, why: &str) {
        // The web demo: nothing to load from Wikipedia, and no "Descriptions 13 of 14" in its corner.
        #[cfg(target_os = "emscripten")]
        {
            println!("descriptions ({why}): not in the web demo");
            return;
        }
        use pocket_ui::auto_covers::Decision;
        if pocket_ui::background_io::paused() || self.setup.as_ref().is_some_and(|s| !s.past_wifi()) {
            return;
        }
        let in_game = self.running.is_some();
        let online = !in_game && !self.text_run.running() && pocket_ui::wifi::ip().is_some();
        let games = if online { self.text_run.candidates(&self.all_games()) } else { Vec::new() };
        let decision = self.text_run.decide(online, in_game, games.len(), false);
        println!("descriptions ({why}): {decision:?}, {} games to look at", games.len());
        if decision != Decision::Start {
            return;
        }
        let games: Vec<(String, PathBuf, Option<Choice>)> = games
            .into_iter()
            .map(|(system, rom)| {
                let choice = self.library.get(&rom).choice;
                (system, rom, choice)
            })
            .collect();
        let stop = self.text_run.begin(0);
        let (proxy, data_dir) = (self.proxy.clone(), self.data_dir.clone());
        std::thread::spawn(move || {
            use pocket_ui::auto_texts::{self, Event};
            pocket_ui::web::lower_priority();
            let event = pocket_ui::background_io::job(|| {
                let mut db = gamedb::GameDb::embedded();
                let todo = auto_texts::todo(&data_dir, &mut db, &games);
                drop(db);
                // Games with nothing to load (no entry, no article, text cached) are done with as well.
                let to_load: std::collections::HashSet<&PathBuf> = todo.iter().map(|t| &t.0).collect();
                let mut looked_up: Vec<PathBuf> = games.iter().filter(|g| !to_load.contains(&g.1)).map(|g| g.1.clone()).collect();
                let _ = proxy.send_event(UserEvent::Texts(Event::Progress { done: 0, total: todo.len() }));
                let progress = |done, total| {
                    let _ = proxy.send_event(UserEvent::Texts(Event::Progress { done, total }));
                };
                let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed) || pocket_ui::background_io::cancelled();
                let run = auto_texts::fetch_until(
                    &todo,
                    progress,
                    stopped,
                    |title| pocket_ui::wiki_text::fetch(&data_dir, title),
                    auto_texts::DELAY,
                );
                looked_up.extend(run.looked_up);
                Event::Done { looked_up, fetched: run.fetched, stopped: run.stopped }
            }).unwrap_or(Event::Done { looked_up: Vec::new(), fetched: 0, stopped: true });
            let _ = proxy.send_event(UserEvent::Texts(event));
        });
    }

    pub(crate) fn texts_event(&mut self, e: pocket_ui::auto_texts::Event) {
        use pocket_ui::auto_texts::Event;
        match e {
            Event::Progress { done, total } => self.text_run.progress(done, total),
            Event::Done { looked_up, fetched, stopped } => {
                println!(
                    "descriptions: {fetched} loaded, {} games looked at{}",
                    looked_up.len(),
                    if stopped { ", stopped" } else { "" }
                );
                self.text_run.finish(looked_up, stopped);
                if stopped { self.resume_shelf_after_update(); }
            }
        }
    }

    fn card_saved(&mut self, saved: std::io::Result<()>, what: &str) {
        match saved {
            Ok(()) => self.toast = Some((what.to_string(), Instant::now())),
            Err(e) => {
                eprintln!("library: not saved: {e}");
                // The card showed the change already: it goes back to what is saved.
                if let Some(open) = self.card.as_mut() {
                    let kept = self.library.get(&open.path);
                    (open.card.data.status, open.card.data.rating, open.card.data.note) = (kept.status, kept.rating, kept.note);
                }
                self.warn("Could not save: is the SD card full?");
            }
        }
    }

    /// Build the preview after the selection has rested, then collect its cover.
    pub(crate) fn box_warm_tick(&mut self, now: Instant) -> Option<Instant> {
        const AFTER_MS: [u64; 3] = [300, 700, 1200];
        let idle = self.card.is_none() && self.running.is_none() && self.menu.is_none() && self.switcher.is_none() && self.settings_page.is_none();
        let item = self.items.get(self.sel).copied().filter(|i| idle && matches!(i, Item::Game(..) | Item::Recent(_)));
        let Some(item) = item.filter(|_| self.window.is_some()) else {
            self.box_warm = None;
            return None;
        };
        let tries = match self.box_warm {
            Some((i, n)) if i == item => n,
            _ => 0,
        };
        let Some(&after) = AFTER_MS.get(tries as usize) else { return None };
        let rest = self.start_work.rest_from(self.last_input)?;
        let due = rest + std::time::Duration::from_millis(after);
        if now < due {
            return Some(due);
        }
        pocket_ui::mark!("shelf-warm", "box");
        let (w, h) = self.screen_size();
        let (w, h) = (w as i32, h as i32);
        self.cabinet_poll();
        let case_h = game_card::detail_case_height(w, h, self.medium(item));
        self.box_front(item, case_h);
        self.box_warm = Some((item, tries + 1));
        AFTER_MS.get(tries as usize + 1).map(|a| rest + std::time::Duration::from_millis(*a))
    }

    pub(crate) fn paint_card(&mut self, c: &mut Canvas) {
        // The card's hint pills can be tapped like every other bar's (before 0.9: a wider bar showed more of them, and none
        // of the card's answered a finger): what its painter returned is kept here (`kit::record_painted_hints`).
        pocket_ui::kit::record_painted_hints();
        if let Some(tip) = self.card_tip() {
            {
                let _hidden = pocket_ui::kit::HintsHidden::new(true);
                self.paint_card_view(c);
            }
            let card = &self.card.as_ref().unwrap().card;
            let action = card.hints().into_iter().find(|h| h.0 == "A").map_or("Play", |h| h.1);
            pocket_ui::kit::first_game_hints(c, &mut self.text, tip, card.boxed.is_some(), action, None);
        } else {
            self.paint_card_view(c);
        }
        // The keepsake over it: the card's own keys and rows are under it, not to be tapped (`app_completed_card`).
        if self.keepsake_open() {
            let _ = pocket_ui::kit::take_painted_hints();
            self.paint_keepsake(c);
            return;
        }
        for (area, button) in pocket_ui::kit::take_painted_hints() {
            self.hits.button(area, button);
        }
    }

    fn paint_card_view(&mut self, c: &mut Canvas) {
        let Some(item) = self.card.as_ref().map(|o| o.item) else { return };
        // A separate insert needs only the validated save and its ROM art.
        // Leave the cached box intact and skip the full reader's picture requests.
        if let Some(open) = self.card.as_ref().filter(|o| o.card.inspect().is_some_and(game_card::Inspect::reading_save_card)) {
            self.box_inspect.retained_clean = false;
            let card = self.case_card(&open.system, &open.path).or_else(|| {
                self.case_progress(&open.system, &open.path).map(|p| pocket_ui::case_knows_card::ProgressCard::from_progress(p).into())
            });
            if let Some(card) = card {
                let art = self.case_art(&open.path);
                pocket_ui::case_knows_card_paint::paint_insert(c, &mut self.text, &card, art.as_deref(), &open.card.data.title);
                open.card.paint_inspect_hints(c, &mut self.text);
                self.paint_card_toast(c);
                return;
            }
            if let Some(insp) = self.card.as_mut().and_then(|o| o.card.inspect_mut()) {
                insp.offer_save_card(false);
            }
        }
        // Unified 3D Box (when not in fullscreen back reading mode): the rotatable box on the whole screen (`app_box_spin`).
        if self.card.as_ref().is_some_and(|o| o.card.inspect().is_some_and(|i| !i.reading())) {
            self.paint_inspect(c);
            self.paint_card_toast(c);
            return;
        }
        // "Continue" follows the shelf's reads while the card is open (`MomentReads`): nothing while a new read is out.
        let at = self.card.as_ref().and_then(|o| self.frozen_moment_time(&o.path));
        // Where the player is, from the game's own save, once the thread has read it (`app_case_knows`).
        // A save that says nothing: the RetroAchievements tally in its place (`case_or_achievements`).
        let line = self.card.as_ref().and_then(|o| self.case_or_achievements(&o.system, &o.path));
        let from_achievements = line.as_ref().is_some_and(|(_, ra)| *ra);
        let progress = line.map(|(l, _)| l);
        let meter = self.card.as_ref().and_then(|o| self.case_progress(&o.system, &o.path)).and_then(|p| p.meter());
        let art = self.card.as_ref().and_then(|o| self.case_art(&o.path));
        let progress_card = self.card.as_ref().and_then(|o| self.case_card(&o.system, &o.path));
        // The case's empty sentence follows the case-knows answer, which may come after the card opened.
        let reads = self.card.as_ref().is_some_and(|o| self.case_progress(&o.system, &o.path).is_some());
        if let Some(open) = self.card.as_mut() {
            if let Some(a) = open.card.data.album.as_mut() {
                a.reads_save = reads;
            }
            open.card.data.continue_at = at;
            // The game's own pictures (A Link to the Past's pendants) take the place of the plain marks.
            open.card.data.case_meter = progress.as_ref().and(meter).filter(|_| art.is_none());
            open.card.data.case_art = progress.as_ref().and(art);
            open.card.data.progress_card = progress_card;
            open.card.data.progress = progress;
            open.card.data.progress_achievements = from_achievements;
        }
        let known_save = self.card.as_ref().filter(|o| o.card.data.play_evidence().files).map(|o| o.path.clone());
        if let Some(path) = known_save { self.remember_played_files(&path); }
        let ever_played = self.card.as_ref().is_some_and(|o| self.play_evidence(&o.path).ever_played());
        if let Some(open) = self.card.as_mut() { open.card.data.ever_played = ever_played; }
        // The open case's photos, decoded off the UI thread (`app_album`).
        self.album_pictures();
        let pictures = self.card_pictures(item, c.w);
        let corner = self.status_corner();
        let corner = Some(&corner);
        let inspect_reading = self.card.as_ref().is_some_and(|o| o.card.inspect().is_some_and(game_card::Inspect::reading));
        if inspect_reading || self.card.as_ref().is_some_and(|o| o.card.boxed.is_some()) {
            if inspect_reading {
                self.box_inspect.retained_clean = false;
            }
            // The box: the case's front from the shelf's own machinery, at the box's height (`game_box`). Its cover is
            // read on the cabinet's thread: taken here, since the shelf that usually takes it is not painted under a card.
            self.cabinet_poll();
            let case_h = pocket_ui::game_box::case_height(c.w, c.h, self.medium(item));
            let (medium, look, front) = self.box_front(item, case_h);
            let game = front.as_ref().and_then(|f| self.box_game(item, f));
            // A sticker landing on the case or lifting off it (`sticker_press`): the front without it under it.
            let moving = front.as_ref().and_then(|f| self.sticker_moving(medium, f, case_h));
            let big = self.sealed_cover(item, c.w, c.h);
            // The box's real back, read on the picture thread at the screen's size (`game_box` fits it to its view once).
            let back = self.item_rom(item).and_then(|(system, rom)| self.real_back(&system, &rom, c.w, c.h));
            // `POCKETUI_SNAPSHOT_BACK_ZOOM=<x>,<y>`: a snapshot of the real back zoomed there (parts of its width and height).
            if back.is_some() {
                if let Some((x, y)) = std::env::var("POCKETUI_SNAPSHOT_BACK_ZOOM").ok().and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))) {
                    if let Some(b) = self.card.as_mut().and_then(|o| o.card.active_box_mut()).filter(|b| b.back) {
                        b.set_zoom((x, y));
                    }
                }
            }
            // Zoomed (R2 on it): the same back larger, read on the picture thread only now (`game_box::paint_zoom`).
            let zoomed = self.card.as_ref().and_then(|o| o.card.active_box()).is_some_and(|b| b.zoomed());
            let back_zoom = if zoomed && back.is_some() { self.item_rom(item).and_then(|(system, rom)| self.real_back(&system, &rom, 2 * c.w, 2 * c.h)) } else { None };
            let console = self.item_rom(item).and_then(|(system, _)| pocket_ui::system_art::get(&system));
            let kind = self.item_rom(item).map_or_else(
                || medium.game(),
                |(system, rom)| pocket_ui::media::Game::of(&system, &rom.to_string_lossy()),
            );
            // A sealed game's back is in its film as well (`app_shrink_wrap`).
            let sealed = self.item_rom(item).filter(|(_, rom)| self.sealed(rom)).map(|(_, rom)| super::app_case_stickers::seed(&rom));
            let Some(open) = self.card.as_mut() else { return };
            open.card.pictures = pictures;
            if let Some(b) = open.card.active_box_mut() {
                b.sealed = sealed;
            }
            let shown = moving.as_ref().map_or(front.as_deref(), |m| Some(&*m.base));
            let stickers: Vec<_> = moving.iter().flat_map(|m| m.stickers.iter()).map(|(pic, at, pose)| pocket_ui::sticker_press::Moving { pic, at: *at, pose: *pose }).collect();
            let inputs = pocket_ui::game_box::Inputs { medium, kind, look, front: shown, game: game.as_deref(), cover: big.as_deref(), console, back: back.as_deref(), back_zoom: back_zoom.as_deref(), moving: &stickers };
            if inspect_reading {
                open.card.paint_inspect_zoom(c, &mut self.text, &inputs, corner);
            } else {
                open.card.paint_box(c, &mut self.text, &inputs, corner);
            }
            open.card.sheet_targets(&mut self.hits);
            self.paint_card_toast(c);
            return;
        }
        if self.card.as_ref().is_some_and(|o| o.card.on_grid()) {
            self.cabinet_poll();
            let case_h = game_card::detail_case_height(c.w, c.h, self.medium(item));
            let (medium, look, front) = self.box_front(item, case_h);
            let moving = front.as_ref().and_then(|f| self.sticker_moving(medium, f, case_h));
            if let (Some(open), Some(front)) = (self.card.as_mut(), front) {
                let shown = moving.as_ref().map_or(&*front, |m| &*m.base);
                let stickers: Vec<_> = moving.iter().flat_map(|m| m.stickers.iter()).map(|(pic, at, pose)| pocket_ui::sticker_press::Moving { pic, at: *at, pose: *pose }).collect();
                open.card.paint_details(c, &mut self.text, shown, look.band, &stickers, corner, &mut self.hits);
                self.paint_card_toast(c);
                return;
            }
        }
        if self.card.as_ref().is_some_and(|o| o.card.info.is_some()) {
            // The info page (`game_info`): the cover as large as its room, the console for a game without one.
            let Some(open) = self.card.as_ref() else { return };
            let (bw, bh) = pocket_ui::game_info::cover_room(c.w, c.h, &open.card.data);
            let cover = self.sealed_cover(item, bw, bh);
            let console = self.item_rom(item).and_then(|(system, _)| pocket_ui::system_art::get(&system));
            let Some(open) = self.card.as_mut() else { return };
            open.card.pictures = pictures;
            open.card.paint_info(c, &mut self.text, cover.as_ref(), console, corner);
            self.paint_card_toast(c);
            return;
        }
        let (bw, bh) = game_card::cover_box();
        let cover = self.sealed_cover(item, bw, bh);
        let Some(open) = self.card.as_mut() else { return };
        open.card.pictures = pictures;
        open.card.paint(c, &mut self.text, cover.as_ref(), corner);
        open.card.sheet_targets(&mut self.hits);
        // Curator's rows can be tapped (`app_curator`).
        self.curator_card_hits(c.w);
        self.paint_card_toast(c);
    }

    /// A toast over the card's top line.
    fn paint_card_toast(&mut self, c: &mut Canvas) {
        if let Some((msg, at)) = self.toast.clone() {
            if super::toast_age(at) < super::toast_len(&msg) {
                use pocket_ui::text::Face;
                // The line takes the place of the system's name and the clock while it shows, so a long one ("Found 3
                // pictures for …", `app_identify`) is not read across them; a long game name is shortened to the screen.
                c.rect(0, 0, c.w, 104, pocket_ui::palette::pal().void);
                pocket_ui::text::boxes::painted_over(c, (0, 0, c.w, 104));
                let msg = self.text.fit(Face::Body, 28, &msg, c.w - 2 * pocket_ui::palette::MARGIN - 48);
                let w = self.text.width(Face::Body, 28, &msg) + 48;
                let h = pocket_ui::type_scale::row(52, 28);
                pocket_ui::retro::pill(c, c.w / 2 - w / 2, 36, w, h, h / 2, pocket_ui::palette::KEYCAP);
                self.text.draw(c, Face::Body, 28, c.w / 2 - w / 2 + 24, 36 + h / 2 + pocket_ui::type_scale::base(10, 28), pocket_ui::palette::CHALK, &msg);
            }
        }
    }

    /// The status of a game for the shelf's mark and label.
    pub(crate) fn item_status(&self, item: Item) -> Status {
        self.item_rom(item).map_or(Status::NotStarted, |(_, path)| self.library.status(&path))
    }
}

/// "Platform game" from "platform game".
fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Letters and digits only, lowercase: whether Wikidata's name says the same as the file's.
fn words_key(s: &str) -> String {
    let s = s.strip_prefix("The ").unwrap_or(s);
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl App {
    /// `--snapshot menu:<kind>[:<row>]:battery=<case>` and `curator:card:<system>:<name>:battery=<case>`: the pause
    /// menu's battery line (for the snapshot's GBC game) or the open card's, from made-up measurements through the
    /// real wording (`battery_games`). `<case>`: `game` (this game's own), `system`, `all`, `measuring`, `charging`.
    pub(crate) fn battery_snapshot(&mut self, state: &str) {
        use pocket_ui::battery_games::{card_line, left, Basis, Rate};
        let Some(case) = state.split(':').find_map(|p| p.strip_prefix("battery=")) else { return };
        let t = pocket_ui::recents::now_secs();
        let rate = |per_hour: f64, basis| Some(Rate { per_hour, used_per_hour: per_hour, basis, secs: 3600.0 });
        let (rate, plugged) = match case {
            "system" => (rate(14.4, Basis::System), false),
            "all" => (rate(10.6, Basis::AllGames), false),
            "measuring" => (None, false),
            "charging" => (rate(18.0, Basis::Game), true),
            _ => (rate(18.0, Basis::Game), false),
        };
        let now = pocket_ui::battery::Sample {
            t,
            capacity: 60,
            charging: plugged,
            full: false,
            mv: 3900,
            ma: 500,
            temp: None,
            tag: 0,
        };
        match self.card.as_mut() {
            Some(open) => {
                let short = system_short(&self.systems, &open.system);
                open.card.data.battery = card_line(rate, Some(&now), t, &short);
            }
            None => self.menu_battery = left(rate, Some(&now), t).map(|l| l.line()),
        }
    }

    /// `--snapshot curator:card:<system>:<name>:patch`: the open card with a patch next to its game (`softpatch`); the
    /// snapshot's library has no files to find one.
    pub(crate) fn patch_snapshot(&mut self, state: &str) {
        if let Some(open) = self.card.as_mut().filter(|_| state.split(':').any(|p| p == "patch")) {
            let stem = open.path.file_stem().and_then(|s| s.to_str()).unwrap_or("Game").to_string();
            open.card.data.patch = Some(format!("{stem}.ips"));
            open.card.data.fan_edition = true;
        }
    }
}

#[cfg(test)]
mod pressure_tests {
    use super::App;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn r36s_pressure_a_missing_fact_uses_at_most_one_pointer() {
        fn value_size<V>(_: impl Fn(&App) -> &HashMap<PathBuf, V>) -> usize {
            std::mem::size_of::<V>()
        }
        assert!(value_size(|app| &app.game_infos) <= std::mem::size_of::<usize>());
    }

    #[test]
    fn large_library_memory_release_applies_to_all_small_memory_handhelds() {
        assert!(super::large_library_on_low_ram(true, false, 20_000), "RK3326 large library");
        assert!(super::large_library_on_low_ram(false, true, 20_000), "H700 / Brick 1 GB large library");
        assert!(!super::large_library_on_low_ram(false, true, 19_999), "below threshold stays cached");
        assert!(!super::large_library_on_low_ram(false, false, 30_000), "2+ GB devices keep full cache");
    }
}
