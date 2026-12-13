//! Part of the pocket-ui binary: the games recognised by their checksum (`pocket_ui::rom_id`) and the game card's
//! "Look up artwork again".
//!
//! The run is a thread of the lowest CPU and I/O priority, started where the automatic covers start (`auto_covers`:
//! after the first frame, a library read again, Wi-Fi up, after a game); covers and descriptions wait for it, so they
//! ask under the names it found. A game that starts stops it after the file it is on; it goes on after the game.
//! Each file is read once (the cache in `<data>/identify/`), so after the first run it takes milliseconds.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::rom_id::{self, Again, Identified, Names};

use super::{App, UserEvent};

/// After the first frame the run waits this long, so the start's own reading of the card comes first.
const START_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub(crate) enum IdentifyEvent {
    Done(Identified),
    /// "Look up artwork again" for this game came out so; `name` is what its checksum gave.
    LookedUp { path: PathBuf, name: Option<String>, outcome: Again },
}

#[derive(Default)]
pub(crate) struct Identify {
    running: bool,
    /// Something may have changed since the last run: the start, the library, a run a game cut short.
    due: bool,
    /// Asked for again while it ran: once more when it is through.
    again: bool,
    cancel: Arc<AtomicBool>,
    /// The last run lacked a system's list, and it ran offline: online, it tries again.
    lists_missing_offline: bool,
    /// The names the last run gave, by ROM path.
    pub names: Arc<Names>,
    /// "Look up artwork again" runs for this game.
    looking: Option<PathBuf>,
    /// The games (system id, ROM path) the last run was given: another list is a reason to run.
    last_games: Vec<(String, PathBuf)>,
    /// A changed (or removed) recognized name still needs to reach the shelf, even across a stopped run.
    names_rescan_due: bool,
    /// Look up the just-played game first on the next shelf pass.
    played: Option<PathBuf>,
}

/// Canonical order of `(system, path)` pairs so renaming/re-sorting games on the shelf does not look like a
/// changed ROM set to [`Identify`].
pub(crate) fn canonical_games(games: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    let mut out = games.to_vec();
    out.sort_unstable();
    out
}

/// Whether any identifiable game currently on the shelf would take a different displayed title from `names`.
pub(crate) fn shelf_needs_known_names(systems: &[pocket_ui::library::System], names: &Names) -> bool {
    if names.is_empty() {
        return false;
    }
    systems.iter().any(|s| {
        (pocket_ui::disc_serial::dat(&s.name).is_some() || pocket_ui::rom_id::dat_name(&s.name).is_some())
            && s.games.iter().any(|g| {
                names.get(&g.path).is_some_and(|title| {
                    let proper = pocket_ui::disc_serial::shelf_name(title);
                    pocket_ui::covers::normalize(&proper) != pocket_ui::covers::normalize(&g.name)
                })
            })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunDecision {
    /// An identify or manual lookup pass is already running; covers wait for it.
    Busy,
    /// Nothing changed since the last pass; covers can proceed without running identify again.
    Skip,
    /// Start a new background identify pass now.
    Start,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FinishOutcome {
    Stopped,
    Completed { in_memory_changed: bool, disk_changed: bool },
}

impl Identify {
    pub(crate) fn lookup_pending(&self) -> bool {
        self.looking.is_some()
    }

    pub(crate) fn new() -> Self {
        Identify { due: true, ..Default::default() }
    }

    /// A game starts: stop the reader at its next read boundary.
    pub(crate) fn game_started(&mut self) {
        if self.running {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// There is something to go on with after a game.
    pub(crate) fn due(&self) -> bool {
        self.due && !self.running
    }

    /// A run or an artwork refresh has finished: the covers' run follows it, and ScreenScraper's after that
    /// (`screenscraper_resume` waits for it).
    pub(crate) fn busy(&self) -> bool {
        self.running || self.looking.is_some()
    }

    /// Decides whether `games` at `online` needs a new identify run and updates internal run state when starting.
    pub(crate) fn decide_run(&mut self, games: &[(String, PathBuf)], online: bool) -> RunDecision {
        if self.running {
            // `finish_run` triggers `auto_covers("games recognised")`, which re-checks `due`,
            // `canonical_games != last_games`, and `lists_missing_offline && online`.
            return RunDecision::Busy;
        }
        if self.looking.is_some() {
            // Manual single-game lookup holds the cache; retry `auto_covers` once it finishes.
            self.again = true;
            return RunDecision::Busy;
        }
        let key = canonical_games(games);
        if !(self.due || key != self.last_games || (self.lists_missing_offline && online)) {
            return RunDecision::Skip;
        }
        self.running = true;
        self.due = false;
        self.again = false;
        self.last_games = key;
        RunDecision::Start
    }

    /// Reconciles a completed background identify run against the shelf without triggering redundant rescans
    /// or catalog rebuilds when disk names and the displayed shelf already match.
    pub(crate) fn finish_run(
        &mut self,
        run: Identified,
        systems: &[pocket_ui::library::System],
        scanned_without_known_names: bool,
    ) -> FinishOutcome {
        self.running = false;
        // A new FBNeo list names the arcade sets ("sf2ce" is "Street Fighter II': Champion Edition"). Kept before
        // a stop returns: the list is on the card already, so the resumed run won't report it again.
        self.names_rescan_due |= run.arcade_titles_new
            && systems.iter().any(|s| pocket_ui::arcade_names::is_arcade(&s.name));
        if run.stopped {
            self.due = true;
            return FinishOutcome::Stopped;
        }
        self.lists_missing_offline = run.lists_missing;
        let in_memory_changed = *self.names != run.names;
        let disk_changed = run.disk_changed;
        let identifiable_changed = disk_changed
            && systems.iter().any(|s| {
                (pocket_ui::disc_serial::dat(&s.name).is_some() || pocket_ui::rom_id::dat_name(&s.name).is_some())
                    && s.games.iter().any(|g| self.names.contains_key(&g.path) || run.names.contains_key(&g.path))
            });
        let shelf_missing_names = scanned_without_known_names && shelf_needs_known_names(systems, &run.names);
        self.names_rescan_due |= identifiable_changed || shelf_missing_names;
        self.names = Arc::new(run.names);
        FinishOutcome::Completed { in_memory_changed, disk_changed }
    }
}

impl App {
    /// Starts recognising the library's games by their checksum when something may have changed (`why`); true while
    /// it runs, so the covers and descriptions wait for its names (it calls `auto_covers` again when done).
    pub(crate) fn identify(&mut self, why: &str) -> bool {
        if pocket_ui::background_io::paused() || self.running.is_some() {
            return false;
        }
        // Pictures: Off fetches no lists either, nor does the first start before it is past the step where Pictures is
        // chosen (the lists are only there to find pictures under the right names); the names then come from the files.
        let allowed = !self.art_off && self.setup.as_ref().is_none_or(|s| s.past_wifi());
        let online = pocket_ui::wifi::ip().is_some() && allowed;
        let mut games = self.all_games();
        match self.identify.decide_run(&games, online) {
            RunDecision::Busy => return true,
            RunDecision::Skip => return false,
            RunDecision::Start => {}
        }
        let i = &mut self.identify;
        i.cancel = Arc::new(AtomicBool::new(false));
        let stop = i.cancel.clone();
        let at_start = why == "at start";
        if let Some(at) = i.played.take().and_then(|path| games.iter().position(|(_, rom)| *rom == path)) {
            games.swap(0, at);
        }
        let (proxy, data_dir) = (self.proxy.clone(), self.data_dir.clone());
        println!("identify ({why}): {} games, {}", games.len(), if online { "online" } else { "offline" });
        std::thread::spawn(move || {
            pocket_ui::web::lower_priority();
            if at_start {
                std::thread::sleep(START_DELAY);
            }
            let t = Instant::now();
            let fetch = |dat: &str| online.then(|| rom_id::fetch_dat(dat)).flatten();
            let mut run = Identified::default();
            let completed = pocket_ui::background_io::job(|| {
                run = rom_id::run_until(&data_dir, &games, &fetch, true, || stop.load(Ordering::Relaxed));
            }).is_some();
            run.stopped |= !completed;
            // Not reached offline: says to try again online (`lists_missing_offline`).
            run.lists_missing &= !online;
            println!("identify: {} named, {} read in {:?}{}", run.names.len(), run.hashed, t.elapsed(), if run.stopped { ", stopped for a game" } else { "" });
            let _ = proxy.send_event(UserEvent::Identify(IdentifyEvent::Done(run)));
        });
        true
    }

    /// Check the just-played title at the head of the next idle pass, without rereading its ROM next to the emulator.
    pub(crate) fn identify_after_playing(&mut self, system: &str, path: &std::path::Path) {
        if !self.identify.names.contains_key(path)
            && (pocket_ui::disc_serial::dat(system).is_some() || rom_id::dat_name(system).is_some())
        {
            self.identify.played = Some(path.to_path_buf());
            self.identify.due = true;
        }
    }

    pub(crate) fn identify_event(&mut self, e: IdentifyEvent) {
        match e {
            IdentifyEvent::Done(run) => {
                match self.identify.finish_run(run, &self.systems, self.library_ui.scanned_without_known_names) {
                    FinishOutcome::Stopped => {
                        if !pocket_ui::background_io::paused() {
                            self.auto_covers("after a game");
                        }
                        return;
                    }
                    FinishOutcome::Completed { in_memory_changed, disk_changed } => {
                        // A PlayStation disc's name is the shelf's name too (`disc_serial`): a new one reads the list again,
                        // off the UI thread, so the shelf shows it (the scan finds the serial in `<data>/identify/`).
                        // A cartridge's too (`library::names_ready`): "Supar Mario Land 2" shows as the game its checksum says.
                        pocket_ui::library::names_ready(true);
                        self.library_ui.scanned_without_known_names = false;
                        if disk_changed {
                            self.names_changed();
                            println!("identify: changed names kept for the shelf");
                        } else if in_memory_changed && (!self.game_infos.is_empty() || self.infos_warm != (0, 0)) {
                            // Card lookups cached before identify loaded the disk map in memory refresh cheaply
                            // without rebuilding Curator's catalog (which already read `rom_id::known` from disk).
                            self.game_infos.clear();
                            self.infos_warm = (0, 0);
                        }
                        self.identify_names_rescan();
                        self.auto_covers("games recognised");
                    }
                }
            }
            IdentifyEvent::LookedUp { path, name, outcome } => {
                self.identify.looking = None;
                let mut names = (*self.identify.names).clone();
                let changed = match &name {
                    Some(n) => names.insert(path.clone(), n.clone()).as_ref() != Some(n),
                    None => names.remove(&path).is_some(),
                };
                // A manual lookup read the cache too. A new or removed cartridge/disc name must reach the shelf,
                // including a replaced ROM that no DAT recognizes any more.
                pocket_ui::library::names_ready(true);
                self.identify.names_rescan_due |= changed
                    && self.systems.iter().any(|s| (pocket_ui::disc_serial::dat(&s.name).is_some() || pocket_ui::rom_id::dat_name(&s.name).is_some()) && s.games.iter().any(|g| g.path == path));
                // An arcade set's lookup may have brought the FBNeo list (the shelf's titles) to the card: read the list again.
                self.identify.names_rescan_due |= self.systems.iter().any(|s| pocket_ui::arcade_names::is_arcade(&s.name) && s.games.iter().any(|g| g.path == path));
                self.identify.names = Arc::new(names);
                if changed {
                    self.names_changed();
                }
                // The new pictures show at once, on the card too.
                self.covers.clear();
                self.pictures_changed();
                self.cabinet.covers_changed();
                self.look_previews = None;
                if let Some(open) = self.card.as_ref().filter(|o| o.path == path) {
                    let (item, system, game) = (open.item, open.system.clone(), open.name.clone());
                    self.game_infos.remove(&path);
                    self.show_card(item, system, game, path);
                }
                self.toast = Some((outcome.message(), Instant::now()));
                self.request_redraw();
                // A run asked for meanwhile, then the covers.
                if std::mem::take(&mut self.identify.again) {
                    self.auto_covers("after look up again");
                }
                self.identify_names_rescan();
                // ScreenScraper's part of the game went with the look-up (`screenscraper::forget_all`): asked afresh.
                self.auto_screenscraper("after look up again");
            }
        }
    }

    /// Retry a shelf-name refresh after a stopped run or a scan that was already in flight. The normal idle path is
    /// one flag check; the actual library read stays on the existing scan worker.
    pub(crate) fn identify_names_rescan(&mut self) {
        let i = &self.identify;
        if i.names_rescan_due && !i.running && i.looking.is_none() && self.running.is_none()
            && self.library_rescan("games recognised")
        {
            self.identify.names_rescan_due = false;
        }
    }

    /// The names changed: the card's facts and Curator's catalog follow them.
    pub(crate) fn names_changed(&mut self) {
        self.game_infos.clear();
        // Looked up ahead again (`infos_warm_tick`): the first card would otherwise look the whole library up itself.
        self.infos_warm = (0, 0);
        self.curator.library_changed();
    }

    /// "Look up artwork again" on the card: the game's pictures, `.missing` lines and checksum go and it is
    /// looked up afresh, checksum first, then name (`rom_id::forget`). Online only, and not while a download runs.
    pub(crate) fn card_look_up_again(&mut self) {
        let Some(open) = self.card.as_ref() else { return };
        let (system, path) = (open.system.clone(), open.path.clone());
        let refused = if pocket_ui::wifi::ip().is_none() {
            Some(Again::Offline)
        } else if self.identify.running || self.identify.looking.is_some() {
            Some(Again::Busy)
        } else {
            None
        };
        if let Some(why) = refused {
            self.toast = Some((why.message(), Instant::now()));
            return;
        }
        let Some(claim) = pocket_ui::covers::claim() else {
            self.toast = Some((Again::Busy.message(), Instant::now()));
            return;
        };
        println!("look up again: {}", path.display());
        self.identify.looking = Some(path.clone());
        self.toast = Some((Again::Working.message(), Instant::now()));
        let pictures = self.pictures.wanted();
        let (proxy, data_dir) = (self.proxy.clone(), self.data_dir.clone());
        std::thread::spawn(move || {
            let (name, outcome) = look_up_again(&data_dir, &system, &path, pictures);
            println!("look up again: {} -> {outcome:?}", path.display());
            // Free before the end is told: the end starts ScreenScraper's run, which needs the claim.
            drop(claim);
            let _ = proxy.send_event(UserEvent::Identify(IdentifyEvent::LookedUp { path, name, outcome }));
        });
    }

    /// `--snapshot curator:card:<system>:<name>:lookup=<case>`: the card with the line "Look up artwork again" ends with
    /// (`working`, `offline`, `busy`, `found`, `named`, `nothing`, `unreachable`).
    pub(crate) fn look_up_snapshot(&mut self, state: &str) {
        let Some(case) = state.split(':').find_map(|p| p.strip_prefix("lookup=")) else { return };
        let name = Some("Castlevania - Aria of Sorrow (USA) (Virtual Console)".to_string());
        let outcome = match case {
            "working" => Again::Working,
            "offline" => Again::Offline,
            "busy" => Again::Busy,
            "found" => Again::Found { pictures: 3, name: None },
            "named" => Again::Found { pictures: 3, name },
            "nothing" => Again::NothingFound { name },
            _ => Again::Unreachable,
        };
        self.toast = Some((outcome.message(), Instant::now()));
    }
}

pub(crate) fn can_look_up(system: &str, screenscraper_on: bool) -> bool {
    pocket_ui::covers::playlist(system).is_some() || (screenscraper_on && pocket_ui::screenscraper::system_id(system).is_some())
}

/// The thread's part of "Look up artwork again": forget, recognise again (the list fetched if the card lacks it), then the box
/// art and, when wanted, the screenshot and title screen.
fn look_up_again(data_dir: &std::path::Path, system: &str, path: &std::path::Path, pictures: bool) -> (Option<String>, Again) {
    use pocket_ui::game_pictures;
    rom_id::forget(data_dir, system, path);
    // What ScreenScraper brought goes too (a wrong match's spine, back, label, facts): its next run asks afresh.
    pocket_ui::screenscraper::forget_all(data_dir, system, path);
    let games = [(system.to_string(), path.to_path_buf())];
    let name = rom_id::run_until(data_dir, &games, &rom_id::fetch_dat, false, || false).names.remove(path);
    // A board without a libretro collection gets its pictures from the following ScreenScraper run.
    if pocket_ui::covers::playlist(system).is_none() && pocket_ui::screenscraper::system_id(system).is_some() {
        return (name, Again::Working);
    }
    let run = game_pictures::run_until(&game_pictures::Libretro, data_dir, &games, pictures.then_some(&games[..]), |_, _, _| {}, || false);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let outcome = if run.found > 0 {
        Again::Found { pictures: run.found, name: name.clone() }
    } else if pocket_ui::covers::listed_missing(data_dir, system).contains(stem) {
        // The collection answered: it has nothing under either name.
        Again::NothingFound { name: name.clone() }
    } else {
        Again::Unreachable
    };
    (name, outcome)
}

#[cfg(test)]
#[test]
fn retry_on_a_screenscraper_only_board_waits_for_the_picture_run() {
    for system in ["model3", "openbor", "pico-8"] {
        assert!(can_look_up(system, true));
        assert!(!can_look_up(system, false));
    }
    assert!(can_look_up("naomi", false));
    assert!(!can_look_up("unknown", true));
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let rom = dir.join("daytona2.zip");
    let cover = pocket_ui::covers::cover_path(dir, "model3", &rom);
    std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
    std::fs::write(&cover, b"wrong picture").unwrap();
    let (_, outcome) = look_up_again(dir, "model3", &rom, true);
    let forgotten = !cover.exists();
    assert!(forgotten);
    assert_eq!(outcome, Again::Working);
}

#[cfg(test)]
#[test]
fn warm_boot_runs_identify_and_curator_once_with_zero_redundant_rescans() {
    use pocket_ui::library::{Game, System};
    let tmp = tempfile::tempdir().unwrap();
    let roms = tmp.path().join("gba");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&roms).unwrap();
    let mario = roms.join("Supar Mario Land 2.gba");
    let tetris = roms.join("Tetris (World).gba");
    std::fs::write(&mario, b"mario-bytes").unwrap();
    std::fs::write(&tetris, b"tetris-bytes").unwrap();
    let crc = |p: &std::path::Path| format!("{:08X}", rom_id::checksums("gba", p).unwrap().unwrap().crc);
    let dat = format!(
        "clrmamepro (\n\tname \"Nintendo - Game Boy Advance\"\n)\n\
         game (\n\tname \"Super Mario Land 2 (USA)\"\n\trom ( name \"a.gba\" size 1 crc {} )\n)\n\
         game (\n\tname \"Tetris (World)\"\n\trom ( name \"b.gba\" size 1 crc {} )\n)\n",
        crc(&mario),
        crc(&tetris),
    );
    let games = vec![("gba".to_string(), mario.clone()), ("gba".to_string(), tetris.clone())];
    // Pre-existing identify cache from the prior boot.
    let seeded = rom_id::run_until(&data, &games, &|_| Some(dat.clone()), true, || false);
    assert_eq!(seeded.names.len(), 2);

    let cached_systems = vec![System {
        name: "gba".into(),
        fullname: "Game Boy Advance".into(),
        emulator: None,
        core: None,
        emulators: vec![],
        games: vec![
            Game { name: "Super Mario Land 2".into(), path: mario.clone() },
            Game { name: "Tetris".into(), path: tetris.clone() },
        ],
        parts: Vec::new(),
    }];

    // Simulate a warm boot: initial Curator catalog build already read `<data>/identify/` once.
    let mut identify = Identify::new();
    let mut identify_runs = 0usize;
    let mut curator_catalog_builds = 1usize;
    let mut rescan_triggers = 0usize;

    assert_eq!(identify.decide_run(&games, true), RunDecision::Start);
    identify_runs += 1;

    // Concurrent boot events ("online after boot", "library read again") arrive while run #1 is in flight.
    assert_eq!(identify.decide_run(&games, true), RunDecision::Busy);
    assert_eq!(identify.decide_run(&games, true), RunDecision::Busy);

    let run = rom_id::run_until(&data, &games, &|_| Some(dat.clone()), true, || false);
    assert_eq!(run.hashed, 0);
    assert!(!run.disk_changed);
    let FinishOutcome::Completed { disk_changed, .. } = identify.finish_run(run, &cached_systems, false) else {
        panic!("expected Completed");
    };
    if disk_changed {
        curator_catalog_builds += 1;
    }
    if identify.names_rescan_due {
        rescan_triggers += 1;
        identify.names_rescan_due = false;
    }

    // Follow-up `auto_covers("games recognised")` and a display-order permutation of the same ROMs must not re-run identify.
    assert_eq!(identify.decide_run(&games, true), RunDecision::Skip);
    let reordered = vec![("gba".to_string(), tetris.clone()), ("gba".to_string(), mario.clone())];
    assert_eq!(identify.decide_run(&reordered, true), RunDecision::Skip);

    assert_eq!(identify_runs, 1, "unchanged warm boot runs identify exactly once");
    assert_eq!(curator_catalog_builds, 1, "unchanged warm boot builds Curator catalog once");
    assert_eq!(rescan_triggers, 0, "unchanged warm boot triggers zero redundant shelf rescans");

    // Genuine change 1: a fresh cold scan without cache (`scanned_without_known_names = true`) still refreshes raw filenames once.
    let raw_systems = vec![System {
        name: "gba".into(),
        fullname: "Game Boy Advance".into(),
        emulator: None,
        core: None,
        emulators: vec![],
        games: vec![
            Game { name: "Supar Mario Land 2".into(), path: mario.clone() },
            Game { name: "Tetris".into(), path: tetris.clone() },
        ],
        parts: Vec::new(),
    }];
    let mut cold = Identify::new();
    assert_eq!(cold.decide_run(&games, true), RunDecision::Start);
    let cold_run = rom_id::run_until(&data, &games, &|_| Some(dat.clone()), true, || false);
    cold.finish_run(cold_run, &raw_systems, true);
    assert!(cold.names_rescan_due, "raw filename shelf from uncached start must rescan once to show proper title");

    // Genuine change 2: adding a new ROM triggers a new identify pass.
    let kirby = roms.join("Kirby.gba");
    std::fs::write(&kirby, b"kirby-bytes").unwrap();
    let with_new = vec![("gba".to_string(), mario), ("gba".to_string(), tetris), ("gba".to_string(), kirby)];
    assert_eq!(identify.decide_run(&with_new, true), RunDecision::Start);
}
