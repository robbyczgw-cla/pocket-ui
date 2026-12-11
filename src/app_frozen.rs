//! Part of the pocket-ui binary: Frozen games (`pocket_ui::frozen`, Settings → System → Frozen games). Which recent
//! games stand open is read on a thread after the start and after each game; the start of one is the normal `launch`,
//! only without the Cozy wait, and a game whose moment can't be used says so. The cases' look is in `app_cabinet`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use pocket_ui::frozen::{self, AtLaunch, Mark};
use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::text::Face;

use super::{host_bin, standalone, App, Item, Running, UserEvent};

/// How often the spinner moves while a big emulator loads: enough to see it live, no work to speak of beside the game.
const SPIN_STEP: Duration = Duration::from_millis(125);
/// It gives up with `standalone`'s wait for the emulator.
const SPIN_FOR: Duration = Duration::from_secs(120);

/// Available on this device (there is no switch: an open case always means a moment is waiting).
fn wanted() -> bool {
    frozen::available()
}

impl App {
    fn frozen_game(&self, r: &pocket_ui::recents::Recent) -> Option<frozen::Game> {
        let sys = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &r.system))?;
        let (emulator, core) = self.route(sys, Some(&r.path), Path::new(host_bin()).exists());
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, &r.path);
        Some(frozen::Game { system: sys.own_id(&r.path).to_string(), path: r.path.clone(), emulator, core, mark: r.frozen.clone(), patches })
    }

    /// Other installed games of this system (shown or hidden) sharing `path`'s stem, matching
    /// case-insensitively when `case_insensitive` is true.
    pub(crate) fn same_name_games_with_case(&self, system: &str, path: &Path, case_insensitive: bool) -> Vec<PathBuf> {
        self.same_name_games_in(system, path, case_insensitive, &std::cell::OnceCell::new())
    }

    /// `same_name_games_with_case` with the card's ROM sources (`library::read_sources`) read at most once into `sources`,
    /// shared by every game of a list (Easy's start asks for all of them).
    pub(crate) fn same_name_games_in(&self, system: &str, path: &Path, case_insensitive: bool, sources: &std::cell::OnceCell<Vec<(String, PathBuf)>>) -> Vec<PathBuf> {
        // On a merged shelf only the games of the same folder's system share its states (`region_pairs`).
        let system = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system)).map_or(system, |s| s.own_id(path));
        let shown = self.systems.iter().filter(|s| pocket_ui::region_pairs::same_shelf(&s.name, system))
            .flat_map(|s| s.games.iter().filter(move |g| s.own_id(&g.path) == system)).map(|g| g.path.as_path());
        // Asked only for a hidden game of this name; include every ROM source of this system
        // (configured folder, foreign folders like `Game Boy Advance (GBA)`, secondary cards). Read only then: it parses
        // es_systems.cfg and lists the card's ROM folders, and Easy asks this for every game at its start (on an H700
        // handheld with 1432 games that took longer than the launcher waits for a first frame).
        let in_system = |p: &Path| {
            let all = sources.get_or_init(|| pocket_ui::library::read_sources(&self.es_systems));
            let mut dirs = all.iter().filter(|(id, _)| id == system).map(|(_, dir)| dir).peekable();
            dirs.peek().is_none() || dirs.any(|d| p.starts_with(d))
        };
        frozen::twins_matching(path, shown, self.library.hidden_games(), in_system, case_insensitive)
    }

    /// The other installed games of this system with its file name, hidden ones too: they share its states.
    pub(crate) fn same_name_games(&self, system: &str, path: &Path) -> Vec<PathBuf> {
        let states_ci = pocket_ui::save_history::path_may_be_case_insensitive(&pocket_ui::slots::states_dir());
        self.same_name_games_with_case(system, path, states_ci)
    }

    /// Another game shares this one's states, and the moment on the card can't be shown to be this one's. Only the emulators
    /// that name their states after the file.
    pub(crate) fn shared_moment_not_own(&self, system: &str, path: &Path, emulator: &str) -> bool {
        self.shared_moment_not_own_with(system, path, emulator, &std::cell::OnceCell::new(), &std::cell::OnceCell::new())
    }

    /// `shared_moment_not_own` for many games at once: `states_ci` (whether the states folder may fold case, a look at the
    /// mounts) is found once for all of them, and only for the emulators whose states are named after the file.
    pub(crate) fn shared_moment_not_own_with(
        &self,
        system: &str,
        path: &Path,
        emulator: &str,
        states_ci: &std::cell::OnceCell<bool>,
        sources: &std::cell::OnceCell<Vec<(String, PathBuf)>>,
    ) -> bool {
        if !matches!(emulator, "pocket-core" | "retroarch") {
            return false;
        }
        let ci = *states_ci.get_or_init(|| pocket_ui::save_history::path_may_be_case_insensitive(&pocket_ui::slots::states_dir()));
        let others = self.same_name_games_in(system, path, ci, sources);
        if others.is_empty() {
            return false;
        }
        let recent = |p: &Path| self.recents.list.iter().find(|r| r.path == p);
        let own = recent(path).map(|r| (r.last_played, r.frozen.is_some()));
        !frozen::shared_moment_is_own(own, others.iter().map(|p| recent(p).map(|r| r.last_played)))
    }

    /// When the moment a start of this game would continue from was written, if the shelf's own read found one: the open
    /// case's (`frozen_refresh`), or Easy's and the big shelf's (`big_moments_refresh`) while that look is on. Nothing is
    /// read here: a game that read doesn't list, or hasn't listed yet, has no line.
    pub(crate) fn frozen_moment_time(&self, path: &Path) -> Option<u64> {
        self.moment_reads.time(self.big_on(), path)
    }

    /// Reads again which games stand open: on a thread, the answer comes as an event.
    pub(crate) fn frozen_refresh(&mut self) {
        self.played_refresh();
        self.big_moments_refresh();
        if !wanted() {
            FROZEN_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.moment_reads.shelf_started(false);
            return self.frozen_got(Vec::new());
        }
        self.moment_reads.shelf_started(true);
        let games: Vec<frozen::Game> = self.recents.list.iter().filter(|r| self.recent_visible(r)).filter_map(|r| self.frozen_game(r)).filter(|g| !self.shared_moment_not_own(&g.system, &g.path, &g.emulator)).collect();
        let (proxy, data_dir) = (self.proxy.clone(), self.data_dir.clone());
        let gen = FROZEN_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        std::thread::spawn(move || {
            for g in &games {
                if g.emulator == "pocket-core" {
                    pocket_ui::softpatch::migrate_legacy_for_game(&data_dir, &g.system, &g.path, &g.core, g.mark.as_ref());
                }
            }
            let _ = proxy.send_event(UserEvent::Frozen(gen, frozen::scan_timed(&games)));
        });
    }

    /// The answer of a read: the open games and the times of their moments.
    pub(crate) fn frozen_got_timed(&mut self, list: Vec<frozen::Moment>) {
        let paths = list.iter().map(|m| m.0.clone()).collect();
        self.moment_reads.shelf_got(list.clone());
        self.frozen_got(paths);
    }

    pub(crate) fn frozen_got(&mut self, list: Vec<PathBuf>) {
        if list != self.frozen {
            let first = self.frozen.is_empty() && !list.is_empty();
            self.frozen = list;
            self.cabinet_frozen_changed();
            if first {
                self.open_case_pending = true;
            }
            self.frozen_open_case_tick();
        }
    }

    /// Delivers the once-ever open-case hint once the shelf is free (not in a game, launching,
    /// covered by Settings/menus/notices, or already showing another toast).
    pub(crate) fn frozen_open_case_tick(&mut self) {
        if !self.open_case_pending {
            return;
        }
        if self.frozen.is_empty() {
            self.open_case_pending = false;
            return;
        }
        if !can_tell_open_case(
            self.running.is_some(),
            self.launch_at.is_some() || self.pending_launch.is_some(),
            self.setup.is_some() || self.settings_page.is_some(),
            self.toast.is_some(),
            self.kids_live(),
            self.sleep.state() == pocket_ui::sleep::State::Awake,
            self.shelf_alone(),
        ) {
            return;
        }
        self.open_case_pending = false;
        if pocket_ui::first_game::tell_open_case_once(&self.data_dir) {
            self.toast = Some((pocket_ui::first_game::OPEN_CASE_NOTE.into(), Instant::now()));
            self.request_redraw();
        }
    }

    pub(crate) fn is_frozen_path(&self, path: &Path) -> bool {
        self.frozen.iter().any(|p| p == path)
    }

    /// Whether this entry of the shelf is a frozen game: on Home's recent row, and where the same game is on its system's.
    pub(crate) fn is_frozen_item(&self, item: Item) -> bool {
        if self.frozen.is_empty() {
            return false;
        }
        match item {
            Item::Recent(i) => self.recents.list.get(i).is_some_and(|r| self.is_frozen_path(&r.path)),
            Item::Game(s, g) => self.systems.get(s).and_then(|s| s.games.get(g)).is_some_and(|g| self.is_frozen_path(&g.path)),
            _ => false,
        }
    }

    /// A session ended (before the recent games take it, `run` is its entry): what its state was written with.
    pub(crate) fn frozen_session_ended(&mut self, run: &Running) {
        let auto = self.frozen_auto.take();
        let Some(entry) = self.recents.list.first_mut().filter(|r| r.path == run.path) else { return };
        let started = SystemTime::now() - run.started.elapsed();
        let (emulator, core) = (run.emulator.clone(), run.core.clone());
        // ARMSX2's names are known only while it runs: `standalone::states` was asked before the session closed.
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, &run.path);
        let mut game = frozen::Game { system: run.system.clone(), path: run.path.clone(), emulator: emulator.clone(), core: core.clone(), mark: None, patches: patches.clone() };
        game.mark = auto.as_ref().and_then(|a| Mark::new_for_patches(&emulator, &core, &run.path, &patches, Some(a.clone())));
        let written = frozen::resume_files(&game).iter().any(|f| std::fs::metadata(f).and_then(|m| m.modified()).is_ok_and(|t| t >= started));
        let previous = entry.frozen.take();
        entry.frozen = frozen::next_mark(previous, written, || Mark::new_for_patches(&emulator, &core, &run.path, &patches, auto));
        self.frozen_refresh();
    }

    /// Before the session closes: the running game's auto state, when it has a name of its own only now (ARMSX2).
    pub(crate) fn frozen_note_session(&mut self, run: &Running) {
        self.frozen_auto = if run.emulator == "pocket-core" { None } else { standalone::states().and_then(|s| s.auto.first().cloned()) };
    }

    /// `launch`: what the start does about the game's moment. Goes on the start's environment for pocket-core, on the
    /// shelf for an emulator that takes longer to come up.
    /// True when the moment is left out: the game starts fresh ("Where was I?" shows nothing then, `where_was_i`).
    pub(crate) fn frozen_at_launch(&mut self, path: &Path, hosted: bool, at: AtLaunch, wait: bool, env: &mut Vec<(&'static str, String)>) -> bool {
        self.frozen_wait = None;
        if hosted {
            if let Some(mark)=self.recents.list.iter().find(|r|r.path==path&&r.system=="nds")
                .and_then(|r|r.frozen.as_ref()).filter(|m|m.core=="melondsds") {
                if let Ok(json)=serde_json::to_string(mark) {env.push((pocket_ui::ds::LEGACY_MARK_ENV,json));}
            }
            // armGBA and the other Game Boy cores keep their moments apart: the start files the last session's mark with
            // the moments it describes (`armgba::retain_mark`).
            if let Some(mark)=self.recents.list.iter().find(|r|r.path==path&&pocket_ui::armgba::is_system(&r.system))
                .and_then(|r|r.frozen.as_ref()).filter(|m|m.emulator=="pocket-core") {
                if let Ok(json)=serde_json::to_string(mark) {env.push((pocket_ui::armgba::LAST_MARK_ENV,json));}
            }
        }
        let (note, fresh) = match at {
            AtLaunch::Normal => {
                // pocket-core is there in a moment; a big emulator takes as long as it takes, and says that it is on it.
                if wait {
                    self.frozen_wait = Some(Instant::now());
                }
                return false;
            }
            AtLaunch::Note(note) => (note, false),
            AtLaunch::Fresh(note) => {
                if hosted {
                    env.push((frozen::SKIP_RESUME_ENV, "1".into()));
                }
                (note, true)
            }
        };
        println!("frozen: {}: {note}", path.display());
        if hosted {
            env.push((frozen::NOTE_ENV, note.into()));
        } else {
            // A notice, not a toast: these are sentences, and a toast is one line for a moment.
            self.notice = Some(super::Notice::new(note));
        }
        fresh
    }

    /// The next spinner step while a big emulator loads the moment, and until when.
    pub(crate) fn frozen_wait_wake(&mut self, now: Instant) -> Option<Instant> {
        let since = self.frozen_wait?;
        if self.running.is_none() || !standalone::resuming() || now.duration_since(since) > SPIN_FOR {
            self.frozen_wait = None;
            return None;
        }
        let steps = now.duration_since(since).as_millis() / SPIN_STEP.as_millis() + 1;
        Some(since + SPIN_STEP * steps as u32)
    }

    /// While a big emulator loads the moment: a small spinner and what it is doing, over the launch's picture. With
    /// Motion off the dots stand still.
    pub(crate) fn paint_frozen_wait(&mut self, c: &mut Canvas) {
        let Some(since) = self.frozen_wait else { return };
        let turn = if pocket_ui::motion::level() == pocket_ui::motion::Motion::Off { 0 } else { (since.elapsed().as_millis() / SPIN_STEP.as_millis()) as i32 };
        let word = "Going back to your moment…";
        let w = self.text.width(Face::Body, 28, word);
        let (x, y) = ((c.w - w + 44) / 2, pocket_ui::kit::hint_bar_top(c.h) - 24);
        spinner(c, x - 28, y - 10, turn);
        self.text.draw(c, Face::Body, 28, x, y, pal().chalk, word);
    }

    /// The little word that stands for the open case in the looks without cases, its right end at `right`.
    pub(crate) fn paint_frozen_word(&mut self, c: &mut Canvas, right: i32, base: i32, ink: u32) {
        self.text.draw_right(c, Face::Body, 21, right, base, ink, FROZEN);
    }

    pub(crate) fn frozen_word_width(&mut self) -> i32 {
        self.text.width(Face::Body, 21, FROZEN)
    }

    /// `--snapshot` with POCKETUI_SNAPSHOT_FROZEN=<n>: the first n recent games stand open, whatever is on the card here.
    /// `all`: every recent game, past the shelf's limit of [`frozen::MOST`] (a test's walk along a shelf of open cases).
    pub(crate) fn frozen_snapshot(&mut self) {
        let var = std::env::var("POCKETUI_SNAPSHOT_FROZEN").ok();
        let n = if var.as_deref() == Some("all") { Some(usize::MAX) } else { var.and_then(|n| n.parse::<usize>().ok()).map(|n| n.min(frozen::MOST)) };
        if let Some(n) = n {
            let list = if wanted() { self.recents.list.iter().take(n).map(|r| r.path.clone()).collect() } else { Vec::new() };
            self.frozen_got(list);
            self.moved_at = Instant::now() - Duration::from_secs(5);
        }
    }
}

/// The word itself, one place for the looks that show it.
/// The newest read of which games stand open; the answer of an older one that comes late is dropped.
static FROZEN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl App {
    pub(crate) fn frozen_generation(&self) -> u64 {
        FROZEN_GEN.load(std::sync::atomic::Ordering::Relaxed)
    }
}

pub(crate) const FROZEN: &str = "Continue";

/// Eight dots round a point, one of them lit, the two behind it fading.
pub(crate) fn spinner(c: &mut Canvas, cx: i32, cy: i32, turn: i32) {
    const DOTS: [(i32, i32); 8] = [(0, -12), (8, -8), (12, 0), (8, 8), (0, 12), (-8, 8), (-12, 0), (-8, -8)];
    for (i, (dx, dy)) in DOTS.iter().enumerate() {
        let behind = (turn - i as i32).rem_euclid(8);
        let ink = pocket_ui::gfx::mix(pal().chalk, pal().void, match behind {
            0 => 0,
            1 => 90,
            2 => 150,
            _ => 210,
        });
        c.round_rect(cx + dx - 2, cy + dy - 2, 5, 5, 2, ink);
    }
}

/// Pure gate for `App::frozen_open_case_tick`: defers the once-ever open-case hint while a game,
/// launch scene, setup/settings, Kids Mode, sleep, toast, or overlay is active.
fn can_tell_open_case(
    running: bool,
    launching: bool,
    in_menus: bool,
    has_toast: bool,
    kids: bool,
    awake: bool,
    shelf_alone: bool,
) -> bool {
    !running && !launching && !in_menus && !has_toast && !kids && awake && shelf_alone
}

#[cfg(test)]
mod tests {
    use super::can_tell_open_case;

    #[test]
    fn open_case_hint_waits_for_free_shelf() {
        assert!(can_tell_open_case(false, false, false, false, false, true, true));
        assert!(!can_tell_open_case(true, false, false, false, false, true, true));
        assert!(!can_tell_open_case(false, true, false, false, false, true, true));
        assert!(!can_tell_open_case(false, false, true, false, false, true, true));
        assert!(!can_tell_open_case(false, false, false, true, false, true, true));
        assert!(!can_tell_open_case(false, false, false, false, true, true, true));
        assert!(!can_tell_open_case(false, false, false, false, false, false, true));
        assert!(!can_tell_open_case(false, false, false, false, false, true, false));
    }
}
