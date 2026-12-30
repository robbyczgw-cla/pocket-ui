//! Cover art without asking: when Wi-Fi is up and games have no box art yet, `covers::scrape` runs in the
//! background (after the first start's Wi-Fi step, at boot once online, and when the library finds new games).
//! It is quiet: a small note on the shelf at most, never while a game runs (it would take CPU and network from
//! the game), and a game that starts stops it after the cover it is on. Settings > Games > Box art & downloads > Cover art stays the
//! way to ask for it by hand.
//!
//! With Settings > Games > Box art & downloads > Game pictures on (the default) the same run goes on to the games'
//! screenshots and title screens once the box art is done (`game_pictures`): the same rules, the same note on the
//! shelf ("Pictures 3 of 40" for that part).
//!
//! Which games lack a picture is asked of the card, several looks per game: seconds for a few thousand games on a slow
//! card. So the UI thread only picks the games from memory ([`AutoCovers::candidates`]) and a thread does the rest
//! ([`run`]): it looks through the card, stops at once for a game, and downloads what is missing.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::covers;

/// Whether an automatic run may start now, and if not, why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    Start,
    InGame,
    /// One is running already (automatic, or the manual one in Extras).
    Running,
    Offline,
    NothingMissing,
}

/// A background job over the library that runs only online and outside a game, once at a time, stops when
/// a game starts and goes on after it: the automatic covers here, the game card's descriptions in
/// `auto_texts.rs`. What a job does is its own; this is when it may.
pub struct BackgroundRun {
    /// "Covers", "Descriptions": the start of the note on the shelf.
    label: &'static str,
    running: bool,
    /// Games a run has looked at this session; they are not asked for again until the next start.
    tried: HashSet<PathBuf>,
    cancel: Arc<AtomicBool>,
    /// A game stopped the last run before it was through.
    interrupted: bool,
    /// (done, total) of the running one, for the note on the shelf.
    progress: Option<(usize, usize)>,
}

impl BackgroundRun {
    pub fn new(label: &'static str) -> Self {
        BackgroundRun {
            label,
            running: false,
            tried: HashSet::new(),
            cancel: Arc::default(),
            interrupted: false,
            progress: None,
        }
    }

    /// `busy_elsewhere`: the same work runs outside this job (the manual cover scrape in Extras).
    pub fn decide(&self, online: bool, in_game: bool, missing: usize, busy_elsewhere: bool) -> Decision {
        if in_game {
            Decision::InGame
        } else if self.running || busy_elsewhere {
            Decision::Running
        } else if !online {
            Decision::Offline
        } else if missing == 0 {
            Decision::NothingMissing
        } else {
            Decision::Start
        }
    }

    /// Looked at already this session.
    pub fn tried(&self, rom: &Path) -> bool {
        self.tried.contains(rom)
    }

    /// A run of `total` games starts; the flag tells it to stop.
    pub fn begin(&mut self, total: usize) -> Arc<AtomicBool> {
        self.running = true;
        self.interrupted = false;
        self.progress = Some((0, total));
        self.cancel = Arc::new(AtomicBool::new(false));
        self.cancel.clone()
    }

    pub fn progress(&mut self, done: usize, total: usize) {
        if self.running {
            self.progress = Some((done, total));
        }
    }

    /// The run ended: `looked_up` are the games it got to; `stopped` when a game cut it short.
    pub fn finish(&mut self, looked_up: Vec<PathBuf>, stopped: bool) {
        self.running = false;
        self.progress = None;
        self.interrupted = stopped;
        self.tried.extend(looked_up);
    }

    /// A game starts: a run in progress stops after its current item.
    pub fn game_started(&mut self) {
        if self.running {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// After a game: the run it stopped should go on.
    pub fn resume_due(&self) -> bool {
        self.interrupted && !self.running
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// "Covers 3 of 12" while a run with something to do is under way.
    pub fn note(&self) -> Option<String> {
        self.progress
            .filter(|(_, total)| self.running && *total > 0)
            .map(|(done, total)| format!("{} {done} of {total}", self.label))
    }
}

/// A game a run looks for on the card, and for what: known from memory alone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Candidate {
    pub system: String,
    pub rom: PathBuf,
    /// Its box art was not looked up yet this session.
    pub cover: bool,
    /// Its screenshot and title screen are wanted and were not looked up yet this session.
    pub pictures: bool,
}

/// News from the worker ([`run`]), for the app's event loop.
#[derive(Debug)]
pub enum Event {
    /// The card was looked through: so many games lack box art and pictures, and the download starts.
    Started { covers: usize, pictures: usize },
    Progress { done: usize, total: usize, found: usize },
    /// The last one. The run doesn't hold `covers::claim` any more.
    Done(Ended),
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The artwork's card is out, or the artwork is being moved (`media_place`): nothing was looked for.
    CardOut,
    /// Every game has its pictures, or the collection has none for it.
    NothingMissing,
    /// A game or an update stopped the look through the card: what is missing is not known.
    ScanStopped,
    /// Another download (the player's own, `covers::claim`) began while the card was looked through: it goes first.
    Busy,
    /// `stopped`: a game started and cut the download short, or the artwork's card went out (`card_out`). `looked_up`,
    /// `pictures_looked_up`: the games whose box art and whose screenshots and title screens it got to (`game_pictures`).
    Ran { looked_up: Vec<PathBuf>, pictures_looked_up: Vec<PathBuf>, found: usize, total: usize, stopped: bool, card_out: bool, unreachable: bool },
}

/// What the app does after a run ([`AutoCovers::ended`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Next {
    /// The run goes on once whatever stopped it is over.
    Resume,
    /// A run was asked for while this one was under way: the library may have changed since it began.
    AskAgain,
    /// ScreenScraper's pictures follow the box art.
    ScreenScraper,
    Nothing,
}

/// The automatic cover download: a [`BackgroundRun`] and which games still lack box art or pictures.
pub struct AutoCovers {
    run: BackgroundRun,
    /// Games whose screenshots and title screens a run has looked at this session.
    tried_pictures: HashSet<PathBuf>,
    /// How many games of the running one are box art; the rest of its progress is pictures.
    covers_total: usize,
    /// A run was asked for while one was under way.
    again: bool,
    /// The run before this one was stopped by a game and is still to go on.
    was_interrupted: bool,
    /// A run, or ScreenScraper's after it, was asked for while a game or an update had the card ([`Self::hold`]).
    held: bool,
}

impl Default for AutoCovers {
    fn default() -> Self {
        AutoCovers {
            run: BackgroundRun::new("Covers"),
            tried_pictures: HashSet::new(),
            covers_total: 0,
            again: false,
            was_interrupted: false,
            held: false,
        }
    }
}

impl std::ops::Deref for AutoCovers {
    type Target = BackgroundRun;
    fn deref(&self) -> &BackgroundRun {
        &self.run
    }
}

impl std::ops::DerefMut for AutoCovers {
    fn deref_mut(&mut self) -> &mut BackgroundRun {
        &mut self.run
    }
}

impl AutoCovers {
    /// A run starts with `covers` games of box art to look up and `pictures` games of screenshots and title
    /// screens after them; the flag tells it to stop.
    pub fn begin_run(&mut self, covers: usize, pictures: usize) -> Arc<AtomicBool> {
        self.covers_total = covers;
        self.run.begin(covers + pictures)
    }

    /// The run ended: the games whose box art and whose pictures it got to (see [`BackgroundRun::finish`]).
    pub fn finish_run(&mut self, covers: Vec<PathBuf>, pictures: Vec<PathBuf>, stopped: bool) {
        self.tried_pictures.extend(pictures);
        self.run.finish(covers, stopped);
    }

    /// "Covers 3 of 12", then "Pictures 3 of 40" for the games' screenshots and title screens.
    pub fn note(&self) -> Option<String> {
        let (done, total) = self.run.progress.filter(|(_, total)| self.run.running && *total > 0)?;
        Some(if done < self.covers_total || self.covers_total == total {
            format!("{} {done} of {}", self.run.label, self.covers_total.min(total))
        } else {
            format!("Pictures {} of {}", done - self.covers_total, total - self.covers_total)
        })
    }

    /// The games of the library a run has to look for on the card: of a system the collection knows, and not looked up
    /// yet this session. `pictures`: screenshots and title screens are wanted too. For the UI thread: no file is touched.
    pub fn candidates(&self, games: Vec<(String, PathBuf)>, pictures: bool) -> Vec<Candidate> {
        games
            .into_iter()
            .filter(|(system, _)| covers::playlist(system).is_some())
            .map(|(system, rom)| {
                let (cover, pictures) = (!self.run.tried(&rom), pictures && !self.tried_pictures.contains(&rom));
                Candidate { system, rom, cover, pictures }
            })
            .filter(|c| c.cover || c.pictures)
            .collect()
    }

    /// [`run`] starts. How much there is to do is not known yet, so nothing shows on the shelf until [`Self::scanned`];
    /// the flag tells it to stop, also while it looks through the card.
    pub fn begin_scan(&mut self) -> Arc<AtomicBool> {
        self.again = false;
        self.was_interrupted = self.run.interrupted;
        self.begin_run(0, 0)
    }

    /// The look through the card is done: [`Event::Started`].
    pub fn scanned(&mut self, covers: usize, pictures: usize) {
        self.covers_total = covers;
        self.run.progress(0, covers + pictures);
    }

    /// A run was asked for, or the end of one came in, while a game or an update has the card: it is due after that
    /// ([`Self::resume_due`]), however the run before it ended.
    pub fn hold(&mut self) {
        self.held = true;
    }

    /// A run may be asked for now: what was held is answered with it.
    pub fn asked(&mut self) {
        self.held = false;
    }

    /// After a game or an update: the run it stopped goes on, or the one that had to wait for it starts.
    pub fn resume_due(&self) -> bool {
        self.run.resume_due() || (self.held && !self.run.running)
    }

    /// The library changed, or a cover was reset: a run under way works from the list it began with, so another follows it.
    pub fn ask_again(&mut self) {
        self.again |= self.run.running;
    }

    /// The run ended ([`Event::Done`]): what it looked up is remembered, and what follows it. `in_game`: a game or an update
    /// has the card by now (it began after the run was through); what would follow is due after it ([`Self::hold`]).
    pub fn ended(&mut self, ended: Ended, in_game: bool) -> Next {
        let next = self.next(ended);
        if in_game && matches!(next, Next::AskAgain | Next::ScreenScraper) {
            self.hold();
            return Next::Nothing;
        }
        next
    }

    fn next(&mut self, ended: Ended) -> Next {
        let again = std::mem::take(&mut self.again);
        let after = if again { Next::AskAgain } else { Next::ScreenScraper };
        match ended {
            Ended::CardOut => {
                self.finish_run(Vec::new(), Vec::new(), self.was_interrupted);
                Next::Nothing
            }
            Ended::NothingMissing => {
                self.finish_run(Vec::new(), Vec::new(), false);
                after
            }
            Ended::ScanStopped => {
                self.finish_run(Vec::new(), Vec::new(), true);
                Next::Resume
            }
            // The other download brings the pictures and starts what follows; what it leaves is looked for after the
            // next game.
            Ended::Busy => {
                self.finish_run(Vec::new(), Vec::new(), true);
                Next::Nothing
            }
            Ended::Ran { looked_up, pictures_looked_up, stopped, unreachable, .. } => {
                self.finish_run(looked_up, pictures_looked_up, stopped);
                match (stopped, unreachable) {
                    (true, _) => Next::Resume,
                    // Asking a server that is down once more helps nobody.
                    (_, true) => Next::ScreenScraper,
                    _ => after,
                }
            }
        }
    }
}

type Games = Vec<(String, PathBuf)>;

/// The candidates without box art and those without pictures that the collection may have: no file, not on the system's
/// `.missing` list, a ROM with something in it, and no box art the card came with (`own_box_art`, asked last: it reads
/// picture headers). None when `stop` said so on the way.
pub(crate) fn missing_until(data_dir: &Path, candidates: &[Candidate], own_box_art: &dyn Fn(&str, &Path) -> bool, stop: &dyn Fn() -> bool) -> Option<(Games, Games)> {
    let mut listed: HashMap<&str, HashSet<String>> = HashMap::new();
    let mut card = crate::game_pictures::Lacking::default();
    let (mut covers, mut pictures) = (Games::new(), Games::new());
    for Candidate { system, rom, cover, pictures: wanted } in candidates {
        if stop() {
            return None;
        }
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let cover = *cover
            && !crate::background_io::exists(covers::cover_path(data_dir, system, rom))
            && !listed.entry(system).or_insert_with(|| covers::listed_missing(data_dir, system)).contains(stem);
        let wanted = *wanted && card.lacks(data_dir, system, rom);
        if !(cover || wanted) || crate::fsutil::is_empty_file(rom) || own_box_art(system, rom) {
            continue;
        }
        if cover {
            covers.push((system.clone(), rom.clone()));
        }
        if wanted {
            pictures.push((system.clone(), rom.clone()));
        }
    }
    // A look that lost the card at the last game found files missing that are there.
    (!stop()).then_some((covers, pictures))
}

/// The whole run, on a thread of its own: looks through the card for what the `candidates` lack, then downloads it.
/// `stop` (and a game or an update, `background_io`) ends it after the game it is on, and so does the artwork's card when
/// it goes out. `covers::claim` is taken only for the download: a big card is looked through for seconds with nothing to
/// see on the shelf, and a download the player starts meanwhile goes first. The claim is free again before the end is
/// told: what follows ([`Next`]) may need it at once.
pub fn run(
    remote: &dyn crate::game_pictures::Remote,
    data_dir: &Path,
    candidates: &[Candidate],
    own_box_art: &dyn Fn(&str, &Path) -> bool,
    stop: &AtomicBool,
    send: &dyn Fn(Event),
) {
    let stopped = || stop.load(Ordering::Relaxed) || crate::background_io::cancelled();
    let downloading = Cell::new(None);
    let ended = crate::background_io::job(|| {
        if !crate::media_place::writable(data_dir) {
            return Ended::CardOut;
        }
        // Taken out meanwhile: every picture on it looks missing.
        let card_out = || !crate::media_place::writable(data_dir);
        let Some((covers, pictures)) = missing_until(data_dir, candidates, own_box_art, &|| stopped() || card_out()) else {
            return if stopped() { Ended::ScanStopped } else { Ended::CardOut };
        };
        let total = covers.len() + pictures.len();
        if total == 0 {
            return Ended::NothingMissing;
        }
        let Some(_claim) = covers::claim() else { return Ended::Busy };
        downloading.set(Some(total));
        send(Event::Started { covers: covers.len(), pictures: pictures.len() });
        let progress = |done, total, found| send(Event::Progress { done, total, found });
        let run = crate::game_pictures::run_until(remote, data_dir, &covers, Some(&pictures), progress, stopped);
        Ended::Ran {
            total: run.covers_total + run.pictures_total,
            stopped: run.card_out || run.stopped(),
            card_out: run.card_out,
            unreachable: run.unreachable && !run.card_out,
            looked_up: run.covers_looked_up,
            pictures_looked_up: run.pictures_looked_up,
            found: run.found,
        }
    });
    // The card was needed elsewhere: what the run says it got to doesn't count.
    let ended = ended.unwrap_or_else(|| match downloading.get() {
        Some(total) => Ended::Ran { looked_up: Vec::new(), pictures_looked_up: Vec::new(), found: 0, total, stopped: true, card_out: false, unreachable: false },
        None => Ended::ScanStopped,
    });
    send(Event::Done(ended));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("autocovers-{name}"))
    }

    fn game(sys: &str, stem: &str) -> (String, PathBuf) {
        (sys.to_string(), PathBuf::from(format!("/storage/roms/{sys}/{stem}.rom")))
    }

    /// The games `a` would look up box art for, and those it would look up pictures for.
    fn both(a: &AutoCovers, d: &Path, games: &[(String, PathBuf)], pictures: bool) -> (Games, Games) {
        missing_until(d, &a.candidates(games.to_vec(), pictures), &|_, _| false, &|| false).unwrap()
    }

    fn missing(a: &AutoCovers, d: &Path, games: &[(String, PathBuf)]) -> Games {
        both(a, d, games, false).0
    }

    fn missing_pictures(a: &AutoCovers, d: &Path, games: &[(String, PathBuf)], wanted: bool) -> Games {
        both(a, d, games, wanted).1
    }

    #[test]
    fn it_runs_only_online_outside_a_game_with_covers_missing() {
        let a = AutoCovers::default();
        assert_eq!(a.decide(true, false, 3, false), Decision::Start);
        assert_eq!(a.decide(false, false, 3, false), Decision::Offline);
        assert_eq!(a.decide(true, true, 3, false), Decision::InGame, "never while a game runs");
        assert_eq!(a.decide(true, false, 0, false), Decision::NothingMissing);
    }

    #[test]
    fn not_twice_at_the_same_time() {
        let mut a = AutoCovers::default();
        a.begin(3);
        assert!(a.running());
        assert_eq!(a.decide(true, false, 3, false), Decision::Running);
        a.finish(Vec::new(), false);
        assert!(!a.running());
        assert_eq!(a.decide(true, false, 3, false), Decision::Start);
    }

    #[test]
    fn not_while_the_manual_one_runs() {
        let a = AutoCovers::default();
        let claim = covers::claim().expect("nothing else is scraping");
        assert_eq!(a.decide(true, false, 3, covers::busy()), Decision::Running, "Pictures & extras > Box art is on it");
        assert!(covers::claim().is_none(), "one scrape at a time");
        drop(claim);
        assert_eq!(a.decide(true, false, 3, covers::busy()), Decision::Start);
    }

    #[test]
    fn missing_skips_covers_on_disk_the_missing_lists_and_other_systems() {
        let d = dir("missing");
        let games = vec![
            game("gba", "Has Cover"),
            game("gba", "Not In Catalog"),
            game("gba", "New Game"),
            game("tools", "Not A Console"),
        ];
        let cover = covers::cover_path(&d, "gba", &games[0].1);
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(&cover, b"png").unwrap();
        std::fs::write(d.join("covers/gba/.missing"), "Not In Catalog\n").unwrap();
        let a = AutoCovers::default();
        assert_eq!(missing(&a, &d, &games), vec![game("gba", "New Game")]);
    }

    #[test]
    fn a_finished_run_does_not_ask_for_the_same_games_again() {
        let d = dir("tried");
        let games = vec![game("snes", "A"), game("snes", "B")];
        let mut a = AutoCovers::default();
        assert_eq!(missing(&a, &d, &games).len(), 2);
        a.begin(2);
        // The catalog didn't load: no cover, no .missing entry; still not again this session.
        a.finish(vec![games[0].1.clone(), games[1].1.clone()], false);
        assert!(missing(&a, &d, &games).is_empty());
        assert_eq!(a.decide(true, false, missing(&a, &d, &games).len(), false), Decision::NothingMissing);
        // A game copied later is new.
        let more = vec![game("snes", "A"), game("snes", "C")];
        assert_eq!(missing(&a, &d, &more), vec![game("snes", "C")]);
    }

    #[test]
    fn a_game_stops_the_run_and_it_goes_on_afterwards() {
        let d = dir("stopped");
        let games = vec![game("nes", "A"), game("nes", "B"), game("nes", "C")];
        let mut a = AutoCovers::default();
        let stop = a.begin_run(3, 0);
        a.progress(1, 3);
        assert_eq!(a.note().as_deref(), Some("Covers 1 of 3"));
        a.game_started();
        assert!(stop.load(Ordering::Relaxed), "the running scrape is told to stop");
        a.finish(vec![games[0].1.clone()], true);
        assert!(a.note().is_none());
        assert!(a.resume_due(), "after the game");
        assert_eq!(missing(&a, &d, &games), vec![game("nes", "B"), game("nes", "C")], "the rest is still to do");
        a.begin(2);
        assert!(!a.resume_due());
    }

    #[test]
    fn the_note_goes_on_from_covers_to_pictures() {
        let mut a = AutoCovers::default();
        a.begin_run(2, 5);
        a.progress(1, 7);
        assert_eq!(a.note().as_deref(), Some("Covers 1 of 2"));
        a.progress(2, 7);
        a.progress(4, 7);
        assert_eq!(a.note().as_deref(), Some("Pictures 2 of 5"));
        a.finish_run(Vec::new(), Vec::new(), false);
        assert!(a.note().is_none());
        // Only pictures to get: no covers line at all.
        a.begin_run(0, 3);
        a.progress(1, 3);
        assert_eq!(a.note().as_deref(), Some("Pictures 1 of 3"));
    }

    #[test]
    fn pictures_are_part_of_the_job_only_when_wanted_and_are_remembered_per_session() {
        let d = dir("pictures");
        let games = vec![game("gba", "A"), game("gba", "B")];
        let mut a = AutoCovers::default();
        assert_eq!(missing_pictures(&a, &d, &games, true).len(), 2);
        assert!(missing_pictures(&a, &d, &games, false).is_empty(), "Box art only: no pictures to look for");
        assert_eq!(a.decide(true, false, missing_pictures(&a, &d, &games, true).len(), false), Decision::Start, "pictures alone make a run");
        a.begin_run(0, 2);
        a.finish_run(Vec::new(), vec![games[0].1.clone()], false);
        assert_eq!(missing_pictures(&a, &d, &games, true), vec![game("gba", "B")], "A was looked at");
    }

    /// A handheld with 6,514 games stood still after its start and after every game: the shelf asked the card for each
    /// game's pictures itself. The games are picked without the card, which only the worker's look then asks.
    #[test]
    fn the_shelf_picks_the_games_without_looking_at_the_card() {
        let d = dir("from-memory");
        let rom = |n: usize| ("gba".to_string(), d.join(format!("Game {n:04}.gba")));
        let games: Vec<_> = (0..6514).map(rom).collect();
        // What the card knows about three of them: a cover, an empty ROM, box art of the card's own.
        let cover = covers::cover_path(&d, "gba", &games[0].1);
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(&cover, b"png").unwrap();
        std::fs::write(&games[1].1, b"").unwrap();
        let a = AutoCovers::default();
        let picked = a.candidates(games.clone(), false);
        assert_eq!(picked.len(), 6514, "none of that is known without asking the card");
        let own = |_: &str, rom: &Path| rom == games[2].1;
        let (missing, pictures) = missing_until(&d, &picked, &own, &|| false).unwrap();
        assert_eq!(missing, games[3..], "the worker's look leaves the three out");
        assert!(pictures.is_empty());
    }

    #[test]
    fn a_game_ends_the_look_through_the_card_at_once_and_every_game_is_still_to_do() {
        let d = dir("scan-stop");
        let games: Vec<_> = (0..6514).map(|n| game("snes", &format!("Game {n:04}"))).collect();
        let mut a = AutoCovers::default();
        let candidates = a.candidates(games.clone(), true);
        let stop = a.begin_scan();
        assert!(a.running() && a.note().is_none(), "no \"Covers 0 of 0\" on the shelf while the card is looked through");
        let (a, looked) = (std::cell::RefCell::new(a), Cell::new(0));
        let own = |_: &str, _: &Path| {
            looked.set(looked.get() + 1);
            if looked.get() == 100 {
                a.borrow_mut().game_started();
            }
            false
        };
        assert_eq!(missing_until(&d, &candidates, &own, &|| stop.load(Ordering::Relaxed)), None);
        assert_eq!(looked.get(), 100, "not one game more");
        let mut a = a.into_inner();
        assert_eq!(a.ended(Ended::ScanStopped, false), Next::Resume);
        assert!(a.resume_due() && !a.running());
        assert_eq!(a.candidates(games, true), candidates);
    }

    #[test]
    fn a_run_asked_for_during_another_follows_it() {
        let mut a = AutoCovers::default();
        a.ask_again();
        a.begin_scan();
        assert_eq!(a.ended(Ended::NothingMissing, false), Next::ScreenScraper, "nothing was running when it was asked for");
        a.begin_scan();
        a.ask_again();
        assert_eq!(a.ended(Ended::NothingMissing, false), Next::AskAgain);
        a.begin_scan();
        assert_eq!(a.ended(Ended::NothingMissing, false), Next::ScreenScraper, "once");
    }

    /// The run had just ended when a game started, and the shelf heard of the end with the game on: what should follow
    /// (the next run, ScreenScraper's) was dropped, and nothing took it up after the game.
    #[test]
    fn what_a_game_kept_from_starting_is_due_after_it() {
        for asked_during_the_run in [true, false] {
            let mut a = AutoCovers::default();
            a.begin_scan();
            if asked_during_the_run {
                a.ask_again();
            }
            // The run is through, a game starts, and only then the shelf hears of the end.
            a.game_started();
            assert_eq!(a.ended(Ended::NothingMissing, true), Next::Nothing, "not beside the game");
            assert!(a.resume_due(), "after the game");
            // Then it is asked for, once.
            a.asked();
            assert!(!a.resume_due());
        }
        // Asked for during the game, while the run it stopped still winds down: due once that has ended.
        let mut a = AutoCovers::default();
        a.begin_scan();
        a.hold();
        assert!(!a.resume_due());
        a.ended(Ended::NothingMissing, false);
        assert!(a.resume_due());
        // A run that would not have been followed by anything is not held.
        let mut a = AutoCovers::default();
        a.begin_scan();
        a.ended(Ended::CardOut, true);
        assert!(!a.resume_due());
    }

    #[test]
    fn a_card_that_is_out_keeps_the_run_a_game_stopped_for_later() {
        let mut a = AutoCovers::default();
        a.begin_scan();
        a.ended(Ended::ScanStopped, false);
        a.begin_scan();
        assert_eq!(a.ended(Ended::CardOut, false), Next::Nothing);
        assert!(a.resume_due());
        a.begin_scan();
        a.ended(Ended::NothingMissing, false);
        a.begin_scan();
        a.ended(Ended::CardOut, false);
        assert!(!a.resume_due());
    }

    #[test]
    fn a_stopped_scrape_touches_nothing() {
        let d = dir("scrape-stop");
        let games = vec![game("gba", "A")];
        let done = covers::scrape_until(&d, &games, |_, _, _| {}, || true);
        assert_eq!(done.found, 0);
        assert!(done.looked_up.is_empty());
        assert!(!d.join("covers").exists(), "no network, no .missing");
    }
}
