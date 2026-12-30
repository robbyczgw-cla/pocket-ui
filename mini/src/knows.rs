//! "The case knows where you are" on the mini: the line from a game's battery save ("8 badges · Elite Four", "Chapter
//! 12") on the card, the case's back and Continue. pocket-ui's own readers do the reading (`case_knows_read::Reading`,
//! the same code and caches as the big shelf); this only knows where Allium keeps the saves and asks on a thread of its
//! own, at the lowest priority, so the shelf never waits.
//!
//! The selected core, profile and ROM folder decide which battery save
//! and states count. A same-named game in another folder proves nothing.
//!
//! **Memory:** a save is at most 1 MiB and read only for the game looked at; a ROM's checksum is streamed in 1-MiB pieces
//! once, then known by its size and time (`identify/case-knows.tsv`). Pictures from the ROM (a Pokémon team) are not
//! made: that would read a whole ROM into memory.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};

/// Where Allium's RetroArch keeps saves and states on a card.
pub fn saves_root(sd: &Path) -> PathBuf {
    sd.join("Saves/CurrentProfile")
}

/// One small picture on the case's back (`ui::paint_mark`): what it stands for, drawn as a crisp pixel icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// Gym badges, medals.
    Badge,
    /// Heart containers.
    Heart,
    /// A share of the game: items, completion.
    Percent,
    /// The party: Pokémon on the team, friends travelling along.
    Team,
    /// Stars, Star Spirits.
    Star,
    /// Exits of a world map.
    Flag,
    /// Gold cups.
    Cup,
    /// The quest's pieces: pendants, crystals, medallions, essences, instruments, Jiggies, balloons, shards.
    Gem,
}

/// One icon and its number ("8", "43/96", "73%"): at most a few characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Mark {
    pub icon: Icon,
    pub text: String,
}

/// At most three marks per game, made from the reader's structured answer (`case_knows::Progress`), never from the
/// translated line. A game whose answer has none of these numbers has no marks; the line stays as it is.
pub fn marks(progress: &pocket_ui::case_knows::Progress) -> Vec<Mark> {
    use pocket_ui::case_knows::{Counted, Goal, Part, Progress as P};
    let m = |icon, text: String| Mark { icon, text };
    let of = |a: u8, b: u8| format!("{a}/{b}");
    let mut v = match progress {
        P::Pokemon { badges, art, .. } => {
            let mut v = vec![m(Icon::Badge, badges.to_string())];
            // Only a team the save really lists (Gold, Silver, Crystal and the GBA games); Red, Blue and Yellow list none.
            if !art.team.is_empty() {
                v.push(m(Icon::Team, art.team.len().min(6).to_string()));
            }
            v
        }
        P::Items { percent, .. } => vec![m(Icon::Percent, format!("{percent}%"))],
        P::Complete { percent, .. } => vec![m(Icon::Percent, format!("{percent}%"))],
        P::Exits { done, of: n } => vec![m(Icon::Flag, of(*done, *n))],
        P::Stars { done, of: n } => vec![m(Icon::Star, of(*done, *n))],
        P::GoldCups { done, of: n } => vec![m(Icon::Cup, of(*done, *n))],
        P::Balloons { done, of: n } => vec![m(Icon::Gem, of(*done, *n))],
        P::Medals { normal, .. } => vec![m(Icon::Badge, normal.to_string())],
        P::StarSpirits { rescued, .. } => vec![m(Icon::Star, of(*rescued, 7))],
        P::Spirit { stones, medallions, hearts } => {
            vec![if *medallions > 0 { m(Icon::Gem, of(*medallions, 6)) } else { m(Icon::Gem, of(*stones, 3)) }, m(Icon::Heart, hearts.to_string())]
        }
        P::Quest { pendants, crystals, hearts, dark_world } => {
            vec![if *dark_world { m(Icon::Gem, of(*crystals, 7)) } else { m(Icon::Gem, of(*pendants, 3)) }, m(Icon::Heart, hearts.to_string())]
        }
        P::Instruments { done, hearts } => vec![m(Icon::Gem, of(*done, 8)), m(Icon::Heart, hearts.to_string())],
        P::Elements { done, hearts } => vec![m(Icon::Gem, of(*done, 4)), m(Icon::Heart, hearts.to_string())],
        P::Remains { done, hearts } => vec![m(Icon::Gem, of(*done, 4)), m(Icon::Heart, hearts.to_string())],
        P::Essences { done, hearts } => vec![m(Icon::Gem, of(*done, 8)), m(Icon::Heart, hearts.to_string())],
        P::Shards { done } => vec![m(Icon::Gem, of(*done, 8))],
        P::Jiggies { done, of: n, .. } => vec![m(Icon::Gem, of(*done, *n))],
        P::Party { friends, .. } => vec![m(Icon::Team, (u16::from(*friends) + 1).to_string())],
        P::Castle { map_tenths, .. } => vec![m(Icon::Percent, format!("{}.{}%", map_tenths / 10, map_tenths % 10))],
        P::Squad { units, .. } => vec![m(Icon::Team, units.to_string())],
        P::Crash2 { crystals, gems, .. } => vec![m(Icon::Gem, of(*crystals, 25)), m(Icon::Gem, of(*gems, 42))],
        P::Spyro { dragons, .. } => vec![m(Icon::Star, of(*dragons, 80))],
        P::Emeralds { chaos, super_emeralds, .. } => {
            vec![m(Icon::Gem, if *super_emeralds > 0 { of(*super_emeralds, 7) } else { of(*chaos, 7) })]
        }
        P::Stages { done, of: n, .. } => vec![m(Icon::Flag, of(*done, *n))],
        P::ManaSeeds { seeds, .. } => vec![m(Icon::Gem, of(*seeds, 8))],
        P::Triforce { pieces, hearts, .. } => vec![m(Icon::Gem, of(*pieces, 8)), m(Icon::Heart, hearts.to_string())],
        P::GoldenCoins { coins, stages } => vec![m(Icon::Star, of(*coins, 6)), m(Icon::Flag, of(*stages, 32))],
        P::WarRoom { progression, war_room, .. } => {
            if *progression >= 3 && *war_room > 0 {
                vec![m(Icon::Cup, of(*war_room, 20))]
            } else {
                Vec::new()
            }
        }
        P::Tally { parts, .. } => parts
            .iter()
            .flatten()
            .filter_map(|p| match p {
                Part::Of(Goal::Emeralds | Goal::Cds | Goal::Gems | Goal::BossKeys | Goal::Secrets | Goal::GoldenBananas | Goal::Orbs | Goal::Treasures, n, total) => Some(m(Icon::Gem, format!("{n}/{total}"))),
                Part::Of(Goal::Trophies | Goal::Cups | Goal::Circuits, n, total) => Some(m(Icon::Cup, format!("{n}/{total}"))),
                Part::Of(Goal::Bosses, n, total) => Some(m(Icon::Badge, format!("{n}/{total}"))),
                Part::Of(Goal::Fighters, n, total) => Some(m(Icon::Team, format!("{n}/{total}"))),
                Part::Count(Counted::Stars, n) => Some(m(Icon::Star, n.to_string())),
                Part::Count(Counted::Medals, n) => Some(m(Icon::Badge, n.to_string())),
                Part::Count(Counted::Caught | Counted::Friends, n) => Some(m(Icon::Team, n.to_string())),
                Part::Percent(n) => Some(m(Icon::Percent, format!("{n}%"))),
                Part::MapTenths(t) => Some(m(Icon::Percent, format!("{}.{}%", t / 10, t % 10))),
                Part::Count(Counted::Seen | Counted::Saves | Counted::Coins, _) | Part::Lead(..) | Part::Hero(_) | Part::Stage(_) | Part::Team(_) | Part::Level(_) | Part::Mode(_) | Part::Class(_) | Part::Chapter(_) => None,
            })
            .collect(),
        P::Hero { .. } | P::Chapter { .. } | P::Mission { .. } | P::DiscRpg { .. } | P::Stealth { .. } | P::Survival { .. } => Vec::new(),
    };
    v.truncate(3);
    v
}

/// What the thread found for a game: the line and its marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub line: String,
    pub marks: Vec<Mark>,
}

/// The thread's answers: per game the answer, or None when there is nothing to say (no save, a game not read).
type Answers = Arc<Mutex<HashMap<PathBuf, Option<Answer>>>>;

pub struct Knows {
    tx: Option<mpsc::Sender<(String, PathBuf, u64)>>,
    answers: Answers,
    /// Per game the generation it was last forgotten at (a restored save): an answer to an older question is dropped.
    forgotten: Arc<Mutex<HashMap<PathBuf, u64>>>,
    generation: u64,
    asked: HashSet<PathBuf>,
    /// Set by the thread when it answered: the shell paints again.
    fresh: Arc<AtomicBool>,
    waiting: Arc<AtomicUsize>,
    played: Arc<Mutex<HashSet<PathBuf>>>,
}

impl Knows {
    /// The thread for the card at `sd`, its caches in `data_dir/identify`.
    pub fn start(sd: &Path, data_dir: &Path) -> Knows {
        let sd = sd.to_owned();
        let played = Arc::new(Mutex::new(HashSet::new()));
        let (tx, rx) = mpsc::channel::<(String, PathBuf, u64)>();
        let answers: Answers = Default::default();
        let forgotten: Arc<Mutex<HashMap<PathBuf, u64>>> = Default::default();
        let fresh = Arc::new(AtomicBool::new(false));
        let waiting = Arc::new(AtomicUsize::new(0));
        let (a, f, w, fo, dd, gone) = (answers.clone(), fresh.clone(), waiting.clone(), played.clone(), data_dir.to_path_buf(), forgotten.clone());
        let spawned = std::thread::Builder::new().name("case-knows".into()).stack_size(256 * 1024).spawn(move || {
            lowest_priority();
            let resolver = crate::core::resolver::Resolver::new(&sd, &dd).ok();
            let mut reading = pocket_ui::case_knows_read::Reading::new(&dd);
            let mut queue: Vec<(String, PathBuf, u64)> = Vec::new();
            loop {
                if queue.is_empty() {
                    reading.keep();
                    let Ok(ask) = rx.recv() else { break };
                    queue.push(ask);
                }
                for ask in rx.try_iter() {
                    queue.retain(|q| q.1 != ask.1);
                    queue.push(ask);
                }
                // The newest question first: the game looked at now.
                let (system, rom, asked_at) = queue.pop().unwrap();
                let guard = crate::savecare::lock(&sd, &dd).ok();
                let paths = guard.as_ref().filter(|_| !crate::savecare::pending(&dd)).and(resolver.as_ref()).and_then(|r| r.selected(&system, &rom).ok());
                let mut newly_played = false;
                let answer = paths.and_then(|paths| {
                    let srm = paths.srm();
                    if srm.is_file() || paths.rtc().is_file() || paths.auto().is_file() || (1..=4).any(|n| paths.slot(n).is_file()) {
                        newly_played = fo.lock().unwrap().insert(rom.clone());
                    }
                    let progress = reading.progress_from_save(&system, &rom, &srm)?;
                    let line = pocket_ui::case_knows_read::line(&progress);
                    (!line.is_empty()).then(|| Answer { line, marks: marks(&progress) })
                });
                drop(guard);
                crate::log(&format!(
                    "case knows: {}: {}",
                    rom.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                    answer.as_ref().map_or("nothing to say", |a| a.line.as_str())
                ));
                let has_line = answer.is_some();
                // A question asked before the game's save was restored: its answer is about the old save.
                let stale = gone.lock().unwrap().get(&rom).is_some_and(|&g| g >= asked_at);
                if stale {
                    w.fetch_sub(1, Relaxed);
                    continue;
                }
                a.lock().unwrap().insert(rom, answer);
                // Kept on the card at once: the mini is replaced by the game the moment A starts it, and what a
                // several-file save taught the reader (which slot is the one played) must survive that.
                reading.keep();
                w.fetch_sub(1, Relaxed);
                if has_line || newly_played {
                    f.store(true, Relaxed);
                }
            }
        });
        Knows {
            tx: spawned.ok().map(|_| tx),
            answers,
            forgotten,
            generation: 1,
            asked: HashSet::new(),
            fresh,
            waiting,
            played,
        }
    }

    /// Cached line for a game without dispatching any disk or thread work.
    pub fn cached(&self, rom: &Path) -> Option<String> {
        self.answers.lock().unwrap().get(rom).cloned().flatten().map(|a| a.line)
    }

    /// The marks for the case's back (`marks`), from the answer already there (never asks).
    pub fn marks(&self, rom: &Path) -> Vec<Mark> {
        self.answers.lock().unwrap().get(rom).and_then(|a| a.as_ref().map(|a| a.marks.clone())).unwrap_or_default()
    }

    /// The game's save changed under the shelf (a restore): its answer and "asked already" go, and an answer still on
    /// its way for the old save is dropped when it comes.
    pub fn forget(&mut self, rom: &Path) {
        self.generation += 1;
        self.forgotten.lock().unwrap().insert(rom.to_path_buf(), self.generation);
        self.generation += 1;
        self.answers.lock().unwrap().remove(rom);
        self.asked.remove(rom);
    }

    /// True if this game has already been answered or queued on the background thread.
    pub fn is_known(&self, rom: &Path) -> bool {
        self.asked.contains(rom) || self.answers.lock().unwrap().contains_key(rom)
    }

    /// Queues a background lookup for `rom` if not already known or in flight.
    pub fn ask(&mut self, system: &str, rom: &Path) {
        if self.answers.lock().unwrap().contains_key(rom) {
            return;
        }
        if self.asked.insert(rom.to_path_buf()) {
            if let Some(tx) = &self.tx {
                self.waiting.fetch_add(1, Relaxed);
                if tx.send((system.to_string(), rom.to_path_buf(), self.generation)).is_err() {
                    self.waiting.fetch_sub(1, Relaxed);
                }
            }
        }
    }

    /// Tests: an answer as the thread would give it.
    #[cfg(test)]
    pub fn put(&self, rom: &Path, answer: Option<Answer>) {
        self.answers.lock().unwrap().insert(rom.to_path_buf(), answer);
    }

    /// Number of distinct games dispatched to the background save reader so far (for tests).
    #[cfg(test)]
    pub fn asked_count(&self) -> usize {
        self.asked.len()
    }

    /// The line for a game, asking for it the first time: None until it is answered, and when there is nothing to say.
    pub fn line(&mut self, system: &str, rom: &Path) -> Option<String> {
        if let Some(a) = self.answers.lock().unwrap().get(rom) {
            return a.as_ref().map(|a| a.line.clone());
        }
        self.ask(system, rom);
        None
    }

    /// Whether a game has a battery save or a state in Allium's folders (or a save beside it).
    pub fn played(&self, rom: &Path) -> bool {
        self.played.lock().unwrap().contains(rom)
    }

    /// An answer came since the last call.
    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Relaxed)
    }

    /// Whether an unread answer is waiting.
    pub fn has_fresh(&self) -> bool {
        self.fresh.load(Relaxed)
    }

    /// Questions not answered yet.
    pub fn busy(&self) -> bool {
        self.waiting.load(Relaxed) > 0
    }

    /// Waits until every question so far is answered (snapshots and the bench), at most `ms`.
    pub fn settle(&self, ms: u64) {
        let t = std::time::Instant::now();
        while self.busy() && t.elapsed().as_millis() < ms as u128 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// This thread at the lowest CPU priority (Linux: nice is per thread).
fn lowest_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscalls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_selected_cores_save_counts() {
        let d = std::env::temp_dir().join(format!("mini-knows-{}", std::process::id()));
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        let core = d.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        for path in [&rom, &core, &saves_root(&d).join("saves/mGBA/Golden Sun.srm")] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        let mut k = Knows::start(&d, &d.join("data"));
        k.ask("gba", &rom);
        k.settle(2000);
        assert!(!k.played(&rom));
        let save = crate::core::resolver::Resolver::new(&d, &d.join("data")).unwrap().selected("gba", &rom).unwrap().srm();
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(&save, b"x").unwrap();
        let mut k = Knows::start(&d, &d.join("data"));
        k.ask("gba", &rom);
        k.settle(2000);
        assert!(k.played(&rom));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn nothing_to_say_does_not_mark_fresh_for_repaint() {
        let d = std::env::temp_dir().join(format!("mini-knows-nofresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Unknown Hack.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"hack").unwrap();
        let mut k = Knows::start(&d, &d.join("data"));
        assert!(!k.is_known(&rom));
        k.ask("gba", &rom);
        assert_eq!(k.asked_count(), 1);
        k.settle(2000);
        assert!(k.is_known(&rom));
        assert_eq!(k.cached(&rom), None);
        assert!(!k.has_fresh(), "an empty 'nothing to say' answer must not invalidate the canvas");
        assert!(!k.take_fresh());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn marks_come_from_the_structured_answer_and_only_what_it_says() {
        use pocket_ui::case_knows::{Counted, CupClass, Goal, Part, Progress as P, TeamArt};
        let icons = |p: &P| marks(p).iter().map(|m| (m.icon, m.text.clone())).collect::<Vec<_>>();
        let gold = P::Pokemon { badges: 8, lead: None, hours: 31, minutes: 2, art: TeamArt { team: vec![1, 4, 7], badges: 0xff } };
        assert_eq!(icons(&gold), [(Icon::Badge, "8".into()), (Icon::Team, "3".into())]);
        // Red, Blue and Yellow list no team: no team mark, never six made-up places.
        let red = P::Pokemon { badges: 3, lead: None, hours: 1, minutes: 0, art: TeamArt::default() };
        assert_eq!(icons(&red), [(Icon::Badge, "3".into())]);
        assert_eq!(icons(&P::Items { percent: 73, hours: 2, minutes: 5 }), [(Icon::Percent, "73%".into())]);
        assert_eq!(icons(&P::Exits { done: 43, of: 96 }), [(Icon::Flag, "43/96".into())]);
        assert_eq!(icons(&P::Quest { pendants: 2, crystals: 0, hearts: 9, dark_world: false }), [(Icon::Gem, "2/3".into()), (Icon::Heart, "9".into())]);
        assert_eq!(icons(&P::Party { lead: ("Isaac".into(), 12), friends: 2 }), [(Icon::Team, "3".into())]);
        assert_eq!(
            icons(&P::Castle { hero: "Alucard", level: Some(42), map_tenths: 1842, souls: None, cleared: false, hours: 8, minutes: 15 }),
            [(Icon::Percent, "184.2%".into())]
        );
        assert_eq!(icons(&P::Triforce { pieces: 5, hearts: 10, second_quest: false }), [(Icon::Gem, "5/8".into()), (Icon::Heart, "10".into())]);
        assert_eq!(icons(&P::GoldenCoins { coins: 4, stages: 18 }), [(Icon::Star, "4/6".into()), (Icon::Flag, "18/32".into())]);
        let tally = |parts| P::Tally { parts, meter: None, clock: None };
        assert_eq!(
            icons(&tally([Some(Part::Of(Goal::Bosses, 4, 6)), Some(Part::Of(Goal::Cds, 7, 16)), None])),
            [(Icon::Badge, "4/6".into()), (Icon::Gem, "7/16".into())]
        );
        assert_eq!(icons(&tally([Some(Part::Count(Counted::Caught, 87)), Some(Part::Count(Counted::Seen, 117)), None])), [(Icon::Team, "87".into())]);
        // The newest PlayStation games: Crash Bandicoot, Crash Team Racing, Silent Hill, Chrono Cross, Tomb Raider II.
        assert_eq!(
            icons(&tally([Some(Part::Percent(31)), Some(Part::Of(Goal::Gems, 8, 26)), None])),
            [(Icon::Percent, "31%".into()), (Icon::Gem, "8/26".into())]
        );
        assert_eq!(
            icons(&tally([Some(Part::Of(Goal::Trophies, 12, 16)), Some(Part::Of(Goal::BossKeys, 3, 4)), None])),
            [(Icon::Cup, "12/16".into()), (Icon::Gem, "3/4".into())]
        );
        assert!(icons(&tally([Some(Part::Mode("Hard mode")), Some(Part::Count(Counted::Saves, 28)), None])).is_empty());
        assert_eq!(icons(&tally([Some(Part::Count(Counted::Friends, 43)), None, None])), [(Icon::Team, "43".into())]);
        assert_eq!(icons(&tally([Some(Part::Level(9)), Some(Part::Of(Goal::Secrets, 24, 48)), None])), [(Icon::Gem, "24/48".into())]);
        // The N64, SNES, NES, Game Boy and Mega Drive classics, all fifteen.
        let of = |goal, n, total| Some(Part::Of(goal, n, total));
        let lead = |name: &str, level| Some(Part::Lead(name.into(), level));
        let count = |what, n| Some(Part::Count(what, n));
        let retro: [(P, &[(Icon, &str)]); 17] = [
            (P::Jiggies { done: 45, of: 90, notes: 450, hours: 5, minutes: 15 }, &[(Icon::Gem, "45/90")]),
            (tally([of(Goal::GoldenBananas, 100, 201), of(Goal::BossKeys, 4, 8), None]), &[(Icon::Gem, "100/201"), (Icon::Gem, "4/8")]),
            (tally([of(Goal::Cups, 1, 4), Some(Part::Class(CupClass::Expert)), None]), &[(Icon::Cup, "1/4")]),
            (tally([of(Goal::Cups, 0, 4), None, None]), &[(Icon::Cup, "0/4")]),
            (tally([of(Goal::Fighters, 10, 12), None, None]), &[(Icon::Team, "10/12")]),
            (tally([count(Counted::Stars, 57), count(Counted::Coins, 4321), None]), &[(Icon::Star, "57")]),
            (P::GoldCups { done: 5, of: 11 }, &[(Icon::Cup, "5/11")]),
            (tally([of(Goal::Circuits, 2, 4), None, None]), &[(Icon::Cup, "2/4")]),
            (tally([lead("HERO", 9), None, None]), &[]),
            (tally([lead("HERO", 20), of(Goal::Orbs, 2, 4), None]), &[(Icon::Gem, "2/4")]),
            (P::Complete { percent: 50, of: 100, clock: None }, &[(Icon::Percent, "50%")]),
            (tally([of(Goal::Treasures, 7, 15), count(Counted::Coins, 999_999), None]), &[(Icon::Gem, "7/15")]),
            (tally([of(Goal::Treasures, 25, 50), None, None]), &[(Icon::Gem, "25/50")]),
            (tally([of(Goal::Treasures, 100, 100), None, None]), &[(Icon::Gem, "100/100")]),
            (tally([count(Counted::Medals, 4), None, None]), &[(Icon::Badge, "4")]),
            (tally([count(Counted::Medals, 0), None, None]), &[(Icon::Badge, "0")]),
            (tally([Some(Part::Chapter(4)), lead("MAX", 14), None]), &[]),
        ];
        for (progress, wanted) in &retro {
            let wanted: Vec<(Icon, String)> = wanted.iter().map(|(icon, text)| (*icon, text.to_string())).collect();
            assert_eq!(icons(progress), wanted, "{}", progress.parts().join(" · "));
        }
        // No more than three, however many the game has.
        assert_eq!(icons(&tally([of(Goal::Orbs, 1, 4), of(Goal::Cups, 2, 4), count(Counted::Medals, 3)])).len(), 3);
        assert!(marks(&P::Hero { lead: None, hours: 1, minutes: 1 }).is_empty(), "no number to show: no mark");
        assert!(marks(&P::DiscRpg { disc: 2, lead: None, lead_level: Some(30), hours: 14, minutes: 5 }).is_empty());
    }

    /// A restored save: the old answer and "asked already" go, so the case reads the new save.
    #[test]
    fn forget_drops_the_answer_and_asks_again() {
        let d = std::env::temp_dir().join(format!("mini-knows-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let mut k = Knows::start(&d, &d.join("data"));
        k.put(&rom, Some(Answer { line: "8 badges".into(), marks: vec![Mark { icon: Icon::Badge, text: "8".into() }] }));
        assert_eq!(k.cached(&rom).as_deref(), Some("8 badges"));
        assert_eq!(k.marks(&rom).len(), 1);
        k.forget(&rom);
        assert_eq!(k.cached(&rom), None);
        assert!(k.marks(&rom).is_empty());
        assert!(!k.is_known(&rom));
        k.ask("gba", &rom);
        assert_eq!(k.asked_count(), 1, "asked again after the restore");
        k.settle(2000);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
