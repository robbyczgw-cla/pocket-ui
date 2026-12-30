//! Part of the pocket-ui binary: "the case knows where you are" (`pocket_ui::case_knows`, `case_knows_read`). The line
//! read from a game's own battery save stands on the back of its box and on its card ("Your game"), beside Continue on
//! the shelf (the meta line of a game whose moment waits) and on "Where was I?". It is asked for when one of those is
//! painted, read on its own thread, and painted once it is there: never a wait, and nothing where nothing is sure.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use std::sync::Arc;

use pocket_ui::case_knows::{Counted, CupClass, Goal, Part, Progress, Stage, TeamArt};
use pocket_ui::case_knows_art::Art;
use pocket_ui::case_knows_card::{CardSection, CheckItem, CheckStyle, PartyMember, ProgressCard};
use pocket_ui::case_knows_read::{self, Reader};
use pocket_ui::cozy_extras::{self, Extra};

use super::{App, UserEvent};

/// What the app knows of the lines, and its question thread.
#[derive(Default)]
pub(crate) struct CaseKnows {
    reader: OnceCell<Reader>,
    /// Games asked about since their last answer was made stale (a game ended).
    asked: RefCell<HashSet<PathBuf>>,
    /// The answers: None for a game with nothing to show.
    known: HashMap<PathBuf, Option<Progress>>,
    /// Structured Living Box Back progress cards keyed by ROM path (O(1) RAM lookup, 0 disk I/O per frame).
    cards: HashMap<PathBuf, Arc<ProgressCard>>,
    /// Pictures from the player's own ROM for the answers that have them.
    art: HashMap<PathBuf, Arc<Art>>,
    /// `POCKETUI_SNAPSHOT_ART_ROM`: the snapshot's made-up team pictured from that ROM on this computer.
    pub(crate) made_up_art: Option<Arc<Art>>,
    /// `POCKETUI_SNAPSHOT_PROGRESS`: every game says this (snapshots only; the reading has its own tests).
    pub(crate) made_up: Option<Progress>,
    /// `POCKETUI_SNAPSHOT_PROGRESS`: matching structured Living Box Back card for snapshots.
    pub(crate) made_up_card: Option<Arc<ProgressCard>>,
    /// The game (system, ROM) whose "Where was I?" card is up without its line yet: an answer for it goes onto the card.
    pub(crate) card_waits: Option<(String, PathBuf)>,
}

impl CaseKnows {
    /// The thread has answered for `path` and has no line (its save says nothing pocket-ui reads): the place is free for
    /// the RetroAchievements line. Not before the answer, so a line from the save never replaces one shown first.
    fn says_nothing(&self, path: &Path) -> bool {
        match &self.made_up {
            Some(p) => !snapshot_game(p, path),
            None => matches!(self.known.get(path), Some(None)),
        }
    }

    pub(crate) fn has_progress(&self, path: &Path) -> bool {
        self.known.get(path).is_some_and(Option::is_some) || self.made_up.as_ref().is_some_and(|p| snapshot_game(p, path))
    }

    /// Saves came from another Pocket (Pocket Sync): every case asks again at its next look, as after a game's end. The
    /// thread reads a save again only when its size or time changed, so the others cost a look at their files.
    pub(crate) fn saves_came(&self) {
        self.asked.borrow_mut().clear();
    }

    /// The answer for `path` so far; the first look at it asks the thread (`start` makes it at the very first question).
    fn look(&self, system: &str, path: &Path, start: impl FnOnce() -> Reader) -> Option<&Progress> {
        if self.asked.borrow_mut().insert(path.to_path_buf()) {
            self.reader.get_or_init(start).request(system, path);
        }
        self.known.get(path)?.as_ref()
    }
}

impl App {
    /// Where the player is in `path`, once read; the first look asks the thread. With Cozy extras → Progress from saves
    /// off: nothing, and the thread is not even started (no save, no ROM read).
    pub(crate) fn case_progress(&self, system: &str, path: &Path) -> Option<&Progress> {
        if !cozy_extras::on(Extra::ProgressFromSaves) {
            return None;
        }
        if let Some(p) = &self.case_knows.made_up {
            return snapshot_game(p, path).then_some(p);
        }
        self.case_knows.look(system, path, || {
            let proxy = std::sync::Mutex::new(self.proxy.clone());
            Reader::start(self.data_dir.clone(), move |(_, rom), progress, card, art| {
                if let Ok(proxy) = proxy.lock() {
                    let _ = proxy.send_event(UserEvent::CaseKnows(rom, progress, card, art.map(Arc::new)));
                }
            })
        })
    }

    /// Structured Living Box Back card for `path`, from RAM only (0 disk I/O per frame).
    pub(crate) fn case_card(&self, system: &str, path: &Path) -> Option<Arc<ProgressCard>> {
        if !cozy_extras::on(Extra::ProgressFromSaves) {
            return None;
        }
        if let Some(p) = &self.case_knows.made_up {
            return snapshot_game(p, path).then(|| self.case_knows.made_up_card.clone()).flatten();
        }
        let _ = self.case_progress(system, path);
        self.case_knows.cards.get(path).cloned()
    }

    /// The line in the interface's language ("8 Orden · Glurak Lv. 45 · 31:12 Std."), or None.
    pub(crate) fn case_line(&self, system: &str, path: &Path) -> Option<String> {
        self.case_progress(system, path).map(case_knows_read::line)
    }

    /// The line for the case: from the game's own save first; when that has answered and says nothing, the player's
    /// RetroAchievements tally ("34 of 60 achievements · 56%", `app_achievements::achievements_line`). The second of the
    /// pair says which: true for the achievements line.
    pub(crate) fn case_or_achievements(&self, system: &str, path: &Path) -> Option<(String, bool)> {
        if let Some(line) = self.case_line(system, path) {
            return Some((line, false));
        }
        // A snapshot with only made-up achievements has no thread answer to wait for.
        let free = self.case_knows.says_nothing(path) || (self.case_knows.made_up.is_none() && self.achievements.shown().is_some_and(|a| a.made_up.is_some()));
        free.then(|| self.achievements_line(system, path)).flatten().map(|l| (l, true))
    }

    /// [`App::case_or_achievements`]'s line alone.
    pub(crate) fn case_or_achievements_line(&self, system: &str, path: &Path) -> Option<String> {
        self.case_or_achievements(system, path).map(|(l, _)| l)
    }

    /// The pictures for `path` from the player's own ROM, once read (`case_knows_art`).
    pub(crate) fn case_art(&self, path: &Path) -> Option<Arc<Art>> {
        if !cozy_extras::on(Extra::ProgressFromSaves) {
            return None;
        }
        if let (Some(p), Some(a)) = (&self.case_knows.made_up, &self.case_knows.made_up_art) {
            return snapshot_game(p, path).then(|| a.clone());
        }
        self.case_knows.art.get(path).cloned()
    }

    /// The thread's answer: painted at the next frame when it changed.
    pub(crate) fn case_answer(&mut self, rom: PathBuf, progress: Option<Progress>, card: Option<Arc<ProgressCard>>, art: Option<Arc<Art>>) {
        let changed = self.case_knows.known.get(&rom) != Some(&progress)
            || self.case_knows.cards.get(&rom).map(|c| c.fingerprint) != card.as_ref().map(|c| c.fingerprint)
            || self.case_knows.art.get(&rom) != art.as_ref();
        match card {
            Some(c) => self.case_knows.cards.insert(rom.clone(), c),
            None => self.case_knows.cards.remove(&rom),
        };
        match art {
            Some(a) => self.case_knows.art.insert(rom.clone(), a),
            None => self.case_knows.art.remove(&rom),
        };
        // "Where was I?" came up before the answer was in: it takes the line now, while it is up.
        let waits = self.case_knows.card_waits.clone().filter(|(_, r)| r == &rom);
        if let (Some((system, _)), true) = (waits, cozy_extras::on(Extra::ProgressFromSaves)) {
            if let (Some(card), Some(p)) = (self.where_was_i.as_mut(), progress.as_ref()) {
                card.progress = Some(case_knows_read::line(p));
                card.art = self.case_knows.art.get(&rom).cloned();
                self.case_knows.card_waits = None;
            } else if progress.is_none() {
                // Nothing from the save: the RetroAchievements tally, when there is one (`case_or_achievements`).
                let line = self.achievements_line(&system, &rom);
                if let (Some(card), Some(line)) = (self.where_was_i.as_mut(), line) {
                    card.progress = Some(line);
                    card.art = None;
                }
                self.case_knows.card_waits = None;
            }
        }
        if progress.is_some() {
            self.played_files.insert(rom.clone());
            self.cases_look_changed();
            self.curator.touch();
        }
        self.case_knows.known.insert(rom, progress);
        if changed {
            self.request_redraw();
        }
    }

    /// Pocket Sync wrote saves from another Pocket here. Only a game's end used to make the cases look again, so on
    /// Android (the saves in the player's `saves/<key>/`, nothing beside the game) the open case of a game not played here
    /// showed the save that came only after the game had run once. Now the cases read their saves again and the shelf
    /// looks again at which games have a save ("Not here yet" instead of "Not played yet").
    pub(crate) fn case_saves_came(&mut self) {
        self.case_knows.saves_came();
        self.played_refresh();
        self.cases_look_changed();
        self.request_redraw();
    }

    /// A game ended: its save may have changed. The old line stays on the screen until the new answer replaces it.
    pub(crate) fn case_forget(&mut self, rom: &Path) {
        self.case_knows.asked.borrow_mut().remove(rom);
        // So may its achievements: read again, and asked fresh on Wi-Fi.
        self.achievements_forget(rom);
    }
}

/// Whether a snapshot's made-up `p` belongs to the game at `path`: Pokémon's to a Pokémon game, Super Metroid's to it,
/// and so on, so the other games of the snapshot say nothing, as they would.
fn snapshot_game(p: &Progress, path: &Path) -> bool {
    let name = path.to_string_lossy().to_lowercase();
    // The title alone, without folder, region and ending: "final fantasy" is the first one, not the sixth.
    let file = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let title = file.rsplit_once('.').map_or(file.as_str(), |(stem, _)| stem).split(" (").next().unwrap_or_default();
    match p {
        Progress::Pokemon { .. } => name.contains("pokemon") && !file.contains("trading card game") && !file.contains("pinball"),
        Progress::Items { .. } => name.contains("super metroid"),
        Progress::Exits { .. } => name.contains("super mario world") || name.contains("all stars & world"),
        Progress::Stars { .. } => name.contains("super mario 64"),
        Progress::Spirit { .. } => name.contains("ocarina of time"),
        Progress::StarSpirits { .. } => name.contains("paper mario"),
        Progress::GoldCups { of: 11, .. } => file.contains("super mario kart"),
        Progress::GoldCups { .. } => name.contains("mario kart 64"),
        Progress::Balloons { .. } => name.contains("diddy kong racing"),
        Progress::Medals { .. } => name.contains("star fox 64") || name.contains("lylat wars"),
        Progress::Quest { .. } => name.contains("link to the past"),
        Progress::Hero { .. } => (name.contains("final fantasy") && title.strip_prefix("final fantasy") != Some("")) || name.contains("chrono trigger") || name.contains("golden sun") || name.contains("lufia") || name.contains("mystery dungeon") || name.contains("tactics ogre") || name.contains("superstar saga") || name.contains("mother 3") || name.contains("chain of memories"),
        Progress::Party { .. } => name.contains("earthbound") || name.contains("mario rpg") || name.contains("breath of fire"),
        Progress::Instruments { .. } => name.contains("awakening"),
        Progress::Elements { .. } => name.contains("minish cap"),
        Progress::Essences { .. } => name.contains("oracle of"),
        Progress::Remains { .. } => name.contains("majora"),
        Progress::Chapter { .. } => name.contains("fire emblem"),
        Progress::Complete { of: 100, .. } => file.contains("kirby's adventure"),
        Progress::Complete { .. } => name.contains("donkey kong country"),
        Progress::Shards { .. } => name.contains("amazing mirror"),
        Progress::Jiggies { of: 90, .. } => file.contains("banjo-tooie"),
        Progress::Jiggies { .. } => name.contains("banjo") && !file.contains("banjo-tooie"),
        Progress::Mission { .. } => name.contains("goldeneye"),
        Progress::Castle { .. } => name.contains("castlevania") || name.contains("symphony") || name.contains("aria of sorrow"),
        Progress::DiscRpg { .. } => name.contains("final fantasy viii") || name.contains("final fantasy ix") || name.contains("final fantasy 8") || name.contains("final fantasy 9"),
        Progress::Squad { .. } => name.contains("final fantasy tactics"),
        Progress::Crash2 { .. } => name.contains("crash bandicoot 2"),
        Progress::Spyro { .. } => name.contains("spyro"),
        Progress::Stealth { .. } => name.contains("metal gear solid"),
        Progress::Survival { .. } => name.contains("resident evil 2"),
        Progress::Emeralds { .. } => name.contains("sonic") && name.contains("knuckles"),
        Progress::Stages { .. } => name.contains("yoshi"),
        Progress::ManaSeeds { .. } => name.contains("secret of mana"),
        Progress::Triforce { .. } => name.contains("legend of zelda") && !name.contains("link") && !name.contains("ocarina") && !name.contains("majora") && !name.contains("oracle") && !name.contains("minish"),
        Progress::GoldenCoins { .. } => name.contains("mario land 2"),
        Progress::WarRoom { .. } => name.contains("advance wars"),
        Progress::Tally { parts: [Some(Part::Of(Goal::GoldenBananas, ..)), ..], .. } => file.contains("donkey kong 64"),
        Progress::Tally { parts: [Some(Part::Of(Goal::Cups, ..)), ..], .. } => file.contains("f-zero x"),
        Progress::Tally { parts: [Some(Part::Of(Goal::Fighters, ..)), ..], .. } => title.strip_prefix("super smash bros.") == Some(""),
        Progress::Tally { parts: [Some(Part::Count(Counted::Stars, _)), ..], .. } => title.strip_prefix("mario party") == Some(""),
        Progress::Tally { parts: [Some(Part::Of(Goal::Circuits, ..)), ..], .. } => file.contains("super punch-out"),
        Progress::Tally { parts: [Some(Part::Lead(..)), Some(Part::Of(Goal::Orbs, ..)), _], .. } => title.strip_prefix("final fantasy") == Some(""),
        Progress::Tally { parts: [Some(Part::Lead(..)), None, _], .. } => title.strip_prefix("actraiser") == Some(""),
        Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, _, 15)), ..], .. } => file.contains("wario land - super mario land 3"),
        Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, _, 50)), ..], .. } => title.strip_prefix("wario land ii") == Some(""),
        Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, ..)), ..], .. } => title.strip_prefix("wario land 3") == Some(""),
        Progress::Tally { parts: [Some(Part::Count(Counted::Medals, _)), ..], .. } => file.contains("pokemon trading card game"),
        Progress::Tally { parts: [Some(Part::Chapter(_)), ..], .. } => title.strip_prefix("shining force") == Some(""),
        Progress::Tally { .. } => name.contains("sonic rush") || name.contains("sonic advance") || name.contains("wario land 4") || name.contains("circle of the moon") || name.contains("pinball") || name.contains("explorers of sky")
            || (name.contains("crash bandicoot") && !name.contains("crash bandicoot 2") && !name.contains("crash bandicoot 3"))
            || name.contains("crash team racing") || name.contains("silent hill") || name.contains("chrono cross")
            || (name.contains("tomb raider ii") && !name.contains("tomb raider iii")),
    }
}

/// `POCKETUI_SNAPSHOT_PROGRESS=<pokemon|pokemon-de|pokemon-ds|pokemon-bw|pokemon-start|metroid|mario|zelda|zelda-dark|…>`: the made-up line of
/// that game in a snapshot, in the language of the snapshot.
pub(crate) fn snapshot_progress(case: &str) -> Option<Progress> {
    Some(match case {
        // A team as Emerald numbers it: Charizard, Pikachu, Blaziken, Swampert, Gardevoir's line, Metagross's line.
        "pokemon" => Progress::Pokemon { badges: 6, lead: Some(("Charizard".into(), 45)), hours: 31, minutes: 12, art: TeamArt { team: vec![6, 25, 282, 285, 394, 400], badges: 0b0011_1111 } },
        "pokemon-de" => Progress::Pokemon { badges: 6, lead: Some(("Glurak".into(), 45)), hours: 31, minutes: 12, art: TeamArt { team: vec![6, 25, 282, 285, 394, 400], badges: 0b0011_1111 } },
        "pokemon-gold" => Progress::Pokemon { badges: 6, lead: Some(("Typhlosion".into(), 41)), hours: 27, minutes: 5, art: TeamArt { team: vec![157, 181, 25, 130, 214, 0xFD], badges: 0b0011_1111 } },
        "pokemon-gold-de" => Progress::Pokemon { badges: 6, lead: Some(("Tornupto".into(), 41)), hours: 27, minutes: 5, art: TeamArt { team: vec![157, 181, 25, 130, 214, 0xFD], badges: 0b0011_1111 } },
        // HeartGold (the DS games number species as the national dex, 494 the egg): Typhlosion, Ampharos, Pikachu,
        // Gyarados, Lucario, an egg; 8 Johto badges and 3 of Kanto's.
        "pokemon-ds" => Progress::Pokemon { badges: 11, lead: Some(("Typhlosion".into(), 52)), hours: 48, minutes: 20, art: TeamArt { team: vec![157, 181, 25, 130, 448, 494], badges: 0xFF } },
        "pokemon-ds-de" => Progress::Pokemon { badges: 11, lead: Some(("Tornupto".into(), 52)), hours: 48, minutes: 20, art: TeamArt { team: vec![157, 181, 25, 130, 448, 494], badges: 0xFF } },
        // Black: the line alone (no pictures read for Black and White).
        "pokemon-bw" => Progress::Pokemon { badges: 7, lead: Some(("Samurott".into(), 48)), hours: 39, minutes: 2, art: TeamArt::default() },
        "pokemon-start" => Progress::Pokemon { badges: 0, lead: Some(("Mudkip".into(), 7)), hours: 0, minutes: 48, art: TeamArt { team: vec![283], badges: 0 } },
        "metroid" => Progress::Items { percent: 62, hours: 4, minutes: 31 },
        "mario" => Progress::Exits { done: 43, of: 96 },
        "mario64" => Progress::Stars { done: 62, of: 120 },
        "ocarina" => Progress::Spirit { stones: 3, medallions: 2, hearts: 11 },
        "dkr" => Progress::Balloons { done: 34, of: 47 },
        "star-fox" => Progress::Medals { normal: 9, expert: 2 },
        "mario-kart" => Progress::GoldCups { done: 7, of: 16 },
        "paper-mario" => Progress::StarSpirits { rescued: 3, level: 9, hours: 12, minutes: 3 },
        "earthbound" => Progress::Party { lead: ("Ness".into(), 23), friends: 3 },
        "ff6" => Progress::Hero { lead: Some(("Terra".into(), 32)), hours: 18, minutes: 44 },
        "ff7" => Progress::Hero { lead: Some(("Cloud".into(), 36)), hours: 24, minutes: 18 },
        "zero-mission" => Progress::Items { percent: 74, hours: 2, minutes: 15 },
        "zelda" => Progress::Quest { pendants: 2, crystals: 0, hearts: 9, dark_world: false },
        "ladx" => Progress::Instruments { done: 5, hearts: 9 },
        "minish" => Progress::Elements { done: 3, hearts: 11 },
        "oracle" => Progress::Essences { done: 5, hearts: 10 },
        "majora" => Progress::Remains { done: 2, hearts: 9 },
        "fire-emblem" => Progress::Chapter { chapter: Some("Chapter 17".into()), lord: Some("Hector"), mode: Some("Hard mode"), hours: 14, minutes: 52 },
        "sacred-stones" => Progress::Chapter { chapter: Some("Chapter 5x".into()), lord: None, mode: Some("Normal mode"), hours: 3, minutes: 7 },
        "dkc" => Progress::Complete { percent: 62, of: 101, clock: None },
        "dkc2" => Progress::Complete { percent: 87, of: 102, clock: Some((9, 41)) },
        "chrono" => Progress::Hero { lead: Some(("Crono".into(), 24)), hours: 11, minutes: 38 },
        "golden-sun" => Progress::Hero { lead: Some(("Isaac".into(), 23)), hours: 12, minutes: 5 },
        "kirby" => Progress::Shards { done: 5 },
        "goldeneye" => Progress::Mission { mission: Some("Mission 6.iii: Streets".into()), difficulty: "Secret Agent" },
        "banjo" => Progress::Jiggies { done: 42, of: 100, notes: 512, hours: 7, minutes: 18 },
        "golden-sun-2" => Progress::Hero { lead: Some(("Felix".into(), 31)), hours: 21, minutes: 47 },
        "dkc3" => Progress::Complete { percent: 41, of: 105, clock: Some((6, 3)) },
        "mario-rpg" => Progress::Party { lead: ("Mario".into(), 17), friends: 0 },
        "lufia-2" => Progress::Hero { lead: Some(("Maxim".into(), 23)), hours: 12, minutes: 40 },
        "mystery-dungeon" => Progress::Hero { lead: Some(("Pikachu".into(), 23)), hours: 14, minutes: 8 },
        "tactics-ogre" => Progress::Hero { lead: Some(("Alphonse".into(), 14)), hours: 9, minutes: 27 },
        "breath-of-fire-2" => Progress::Party { lead: ("Ryu".into(), 19), friends: 0 },
        "superstar-saga" => Progress::Hero { lead: Some(("Mario".into(), 14)), hours: 8, minutes: 52 },
        "mother-3" => Progress::Hero { lead: Some(("Lucas".into(), 27)), hours: 16, minutes: 2 },
        "zelda-dark" => Progress::Quest { pendants: 3, crystals: 5, hearts: 15, dark_world: true },
        "explorers-of-sky" => Progress::Tally { parts: [Some(Part::Lead("Evan".into(), 60)), Some(Part::Team("Poképals".into())), None], meter: None, clock: None },
        "sonic-rush" => Progress::Tally { parts: [Some(Part::Of(Goal::Emeralds, 7, 7)), Some(Part::Stage(Stage::Cleared)), None], meter: Some((7, 7)), clock: None },
        "sonic-advance" => Progress::Tally { parts: [Some(Part::Hero("Knuckles")), Some(Part::Stage(Stage::FinalZone)), Some(Part::Of(Goal::Emeralds, 4, 7))], meter: Some((4, 7)), clock: None },
        "sonic-advance-3" => Progress::Tally { parts: [Some(Part::Stage(Stage::Zone(5))), Some(Part::Of(Goal::Emeralds, 3, 7)), None], meter: Some((3, 7)), clock: None },
        "wario-land-4" => Progress::Tally { parts: [Some(Part::Of(Goal::Bosses, 4, 6)), Some(Part::Of(Goal::Cds, 12, 16)), None], meter: Some((4, 6)), clock: None },
        "chain-of-memories" => Progress::Hero { lead: Some(("Sora".into(), 72)), hours: 31, minutes: 12 },
        "circle-of-the-moon" => Progress::Tally { parts: [Some(Part::Lead("Nathan".into(), 57)), Some(Part::MapTenths(1007)), None], meter: None, clock: Some((23, 45)) },
        "pinball" => Progress::Tally { parts: [Some(Part::Count(Counted::Caught, 187)), Some(Part::Count(Counted::Seen, 201)), None], meter: None, clock: None },
        "crash-1" => Progress::Tally { parts: [Some(Part::Percent(64)), Some(Part::Of(Goal::Gems, 17, 26)), None], meter: Some((64, 100)), clock: None },
        "ctr" => Progress::Tally { parts: [Some(Part::Of(Goal::Trophies, 12, 16)), Some(Part::Of(Goal::BossKeys, 3, 4)), None], meter: Some((12, 16)), clock: None },
        "silent-hill" => Progress::Tally { parts: [Some(Part::Mode("Normal mode")), Some(Part::Count(Counted::Saves, 14)), None], meter: None, clock: Some((5, 38)) },
        "chrono-cross" => Progress::Tally { parts: [Some(Part::Count(Counted::Friends, 27)), None, None], meter: None, clock: Some((31, 6)) },
        "tomb-raider-2" => Progress::Tally { parts: [Some(Part::Level(9)), Some(Part::Of(Goal::Secrets, 24, 48)), None], meter: Some((24, 48)), clock: None },
        "banjo-tooie" => Progress::Jiggies { done: 45, of: 90, notes: 450, hours: 5, minutes: 15 },
        "dk64" => Progress::Tally { parts: [Some(Part::Of(Goal::GoldenBananas, 100, 201)), Some(Part::Of(Goal::BossKeys, 4, 8)), None], meter: Some((100, 201)), clock: Some((12, 34)) },
        "f-zero-x" => Progress::Tally { parts: [Some(Part::Of(Goal::Cups, 1, 4)), Some(Part::Class(CupClass::Expert)), None], meter: Some((1, 4)), clock: None },
        "smash-64" => Progress::Tally { parts: [Some(Part::Of(Goal::Fighters, 10, 12)), None, None], meter: Some((10, 12)), clock: None },
        "mario-party" => Progress::Tally { parts: [Some(Part::Count(Counted::Stars, 57)), Some(Part::Count(Counted::Coins, 4321)), None], meter: None, clock: None },
        "super-mario-kart" => Progress::GoldCups { done: 5, of: 11 },
        "super-punch-out" => Progress::Tally { parts: [Some(Part::Of(Goal::Circuits, 2, 4)), None, None], meter: Some((2, 4)), clock: None },
        "actraiser" => Progress::Tally { parts: [Some(Part::Lead("ACT".into(), 9)), None, None], meter: None, clock: None },
        "ff1" => Progress::Tally { parts: [Some(Part::Lead("ACE".into(), 20)), Some(Part::Of(Goal::Orbs, 2, 4)), None], meter: Some((2, 4)), clock: None },
        "kirby-adventure" => Progress::Complete { percent: 50, of: 100, clock: None },
        "wario-land" => Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, 7, 15)), Some(Part::Count(Counted::Coins, 12_345)), None], meter: Some((7, 15)), clock: None },
        "wario-land-2" => Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, 25, 50)), None, None], meter: Some((25, 50)), clock: None },
        "wario-land-3" => Progress::Tally { parts: [Some(Part::Of(Goal::Treasures, 50, 100)), None, None], meter: Some((50, 100)), clock: None },
        "pokemon-tcg" => Progress::Tally { parts: [Some(Part::Count(Counted::Medals, 4)), None, None], meter: Some((4, 8)), clock: Some((6, 45)) },
        "shining-force" => Progress::Tally { parts: [Some(Part::Chapter(4)), Some(Part::Lead("MAX".into(), 14)), None], meter: None, clock: None },
        _ => return None,
    })
}

/// Matching structured [`ProgressCard`] for `POCKETUI_SNAPSHOT_PROGRESS=<case>` across all 15 Living Box Back classics.
pub(crate) fn snapshot_card(case: &str) -> Option<Arc<ProgressCard>> {
    let p = snapshot_progress(case)?;
    let member = |name: &str, level: u8, hp: Option<(u16, u16)>, icon_index: Option<usize>| PartyMember {
        name: name.into(),
        level,
        hp,
        is_egg: false,
        icon_index,
    };
    let card = match case {
        "pokemon" | "pokemon-de" => {
            let lead = if case == "pokemon-de" { "Glurak" } else { "Charizard" };
            ProgressCard::new(
                None,
                p.parts(),
                Some((31, 12)),
                vec![
                    CardSection::Party(vec![
                        member(lead, 45, Some((134, 148)), Some(0)),
                        member("Pikachu", 42, Some((92, 92)), Some(1)),
                        member("Blaziken", 44, Some((131, 138)), Some(2)),
                        member("Swampert", 43, Some((152, 152)), Some(3)),
                        member("Gardevoir", 41, Some((114, 114)), Some(4)),
                        member("Metagross", 45, Some((140, 140)), Some(5)),
                    ]),
                    CardSection::Checklist {
                        title: None,
                        items: (0..8)
                            .map(|i| CheckItem {
                                code: "",
                                got: i < 6,
                                color: Some([0xC8B08A, 0x5BA4E6, 0xF0C848, 0x6CC86C, 0xD874B8, 0xE8B44C, 0xE8604C, 0x7EC894][i]),
                            })
                            .collect(),
                        style: CheckStyle::Badges,
                    },
                    CardSection::Stats(vec![("Pokédex", "118/386".into())]),
                ],
            )
        }
        "pokemon-gold" | "pokemon-gold-de" => {
            let lead = if case == "pokemon-gold-de" { "Tornupto" } else { "Typhlosion" };
            ProgressCard::new(
                None,
                p.parts(),
                Some((27, 5)),
                vec![
                    CardSection::Party(vec![
                        member(lead, 41, Some((124, 124)), Some(0)),
                        member("Ampharos", 39, Some((128, 128)), Some(1)),
                        member("Pikachu", 37, Some((84, 84)), Some(2)),
                        member("Gyarados", 38, Some((132, 132)), Some(3)),
                    ]),
                    CardSection::Checklist {
                        title: None,
                        items: (0..8).map(|i| CheckItem { code: "", got: i < 6, color: Some(0xF0C848) }).collect(),
                        style: CheckStyle::Badges,
                    },
                    CardSection::Stats(vec![("Pokédex", "94/251".into()), ("Money", "38,420".into())]),
                ],
            )
        }
        "zelda" => ProgressCard::new(
            Some("File 1".into()),
            p.parts(),
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(34), max_hearts: 9, cap_hearts: 20 },
                CardSection::Checklist {
                    title: None,
                    items: vec![
                        CheckItem { code: "C", got: true, color: Some(0x52C468) },
                        CheckItem { code: "P", got: true, color: Some(0x5B9CF0) },
                        CheckItem { code: "W", got: false, color: Some(0xE85858) },
                    ],
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Rupees", "340".into()), ("Sword", "Lv. 2".into())]),
            ],
        ),
        "zelda-dark" => ProgressCard::new(
            Some("File 1".into()),
            p.parts(),
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(58), max_hearts: 15, cap_hearts: 20 },
                CardSection::Checklist {
                    title: None,
                    items: (0..7)
                        .map(|i| CheckItem { code: ["1", "2", "3", "4", "5", "6", "7"][i], got: i < 5, color: Some(0x74B8F0) })
                        .collect(),
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Rupees", "620".into()), ("Sword", "Lv. 3".into()), ("Armor", "Blue".into())]),
            ],
        ),
        "ladx" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(36), max_hearts: 9, cap_hearts: 14 },
                CardSection::Checklist {
                    title: None,
                    items: (0..8).map(|i| CheckItem { code: "", got: i < 5, color: Some(0xE8C050) }).collect(),
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Rupees", "485".into()), ("Heart pieces", "2/4".into())]),
            ],
        ),
        "ocarina" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(42), max_hearts: 11, cap_hearts: 20 },
                CardSection::Checklist {
                    title: None,
                    items: vec![
                        CheckItem { code: "E", got: true, color: Some(0x4CC868) },
                        CheckItem { code: "R", got: true, color: Some(0xE85858) },
                        CheckItem { code: "S", got: true, color: Some(0x5298F0) },
                        CheckItem { code: "F", got: true, color: Some(0x4CC868) },
                        CheckItem { code: "Fi", got: true, color: Some(0xE85858) },
                        CheckItem { code: "W", got: false, color: Some(0x5298F0) },
                        CheckItem { code: "Sp", got: false, color: Some(0xF0A040) },
                        CheckItem { code: "Sh", got: false, color: Some(0xA86CE8) },
                        CheckItem { code: "L", got: false, color: Some(0xF0DC60) },
                    ],
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Skulltulas", "42/100".into()), ("Rupees", "250".into())]),
            ],
        ),
        "majora" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(36), max_hearts: 9, cap_hearts: 20 },
                CardSection::Checklist {
                    title: None,
                    items: vec![
                        CheckItem { code: "O", got: true, color: Some(0x52C468) },
                        CheckItem { code: "Go", got: true, color: Some(0xE86850) },
                        CheckItem { code: "Gy", got: false, color: Some(0x5298F0) },
                        CheckItem { code: "T", got: false, color: Some(0xE8C050) },
                    ],
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Masks", "14/24".into()), ("Save", "Owl".into())]),
            ],
        ),
        "mario" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::ProgressBar { label: "Exits", done: 43, of: 96, detail: None },
                CardSection::Checklist {
                    title: Some("Switches"),
                    items: vec![
                        CheckItem { code: "Y", got: true, color: Some(0xF0D048) },
                        CheckItem { code: "G", got: true, color: Some(0x52C468) },
                        CheckItem { code: "R", got: true, color: Some(0xE85858) },
                        CheckItem { code: "B", got: false, color: Some(0x5298F0) },
                    ],
                    style: CheckStyle::Switches,
                },
            ],
        ),
        "mario64" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::ProgressBar { label: "Stars", done: 62, of: 120, detail: None },
                CardSection::Checklist {
                    title: Some("Caps"),
                    items: vec![
                        CheckItem { code: "W", got: true, color: Some(0xE85858) },
                        CheckItem { code: "M", got: true, color: Some(0xA8B8C8) },
                        CheckItem { code: "V", got: false, color: Some(0x58B8F0) },
                        CheckItem { code: "K1", got: true, color: Some(0xF0C848) },
                        CheckItem { code: "K2", got: true, color: Some(0xF0C848) },
                    ],
                    style: CheckStyle::Switches,
                },
                CardSection::Stats(vec![("Courses", "6/15".into()), ("Secret", "8/15".into())]),
            ],
        ),
        "metroid" | "zero-mission" => ProgressCard::new(
            None,
            p.parts(),
            Some((4, 31)),
            vec![
                CardSection::ProgressBar {
                    label: "Items",
                    done: if case == "zero-mission" { 74 } else { 62 },
                    of: 100,
                    detail: None,
                },
                CardSection::Checklist {
                    title: Some("Gear"),
                    items: vec![
                        CheckItem { code: "Ch", got: true, color: Some(0xF0D058) },
                        CheckItem { code: "Ic", got: true, color: Some(0x70C8F8) },
                        CheckItem { code: "Wa", got: true, color: Some(0xB878F0) },
                        CheckItem { code: "Sp", got: true, color: Some(0xF0A048) },
                        CheckItem { code: "Pl", got: false, color: Some(0x58D078) },
                        CheckItem { code: "Va", got: true, color: Some(0xE88040) },
                        CheckItem { code: "Gr", got: true, color: Some(0x9070E8) },
                    ],
                    style: CheckStyle::Switches,
                },
                CardSection::Stats(vec![
                    ("E-Tanks", "9".into()),
                    ("Missiles", "115".into()),
                    ("Supers", "25".into()),
                    ("P. Bombs", "15".into()),
                ]),
            ],
        ),
        "chrono" => ProgressCard::new(
            Some("File 1".into()),
            p.parts(),
            Some((11, 38)),
            vec![
                CardSection::Party(vec![
                    member("Crono", 24, Some((428, 428)), None),
                    member("Marle", 23, Some((362, 362)), None),
                    member("Frog", 24, Some((456, 456)), None),
                ]),
                CardSection::Stats(vec![("Gold", "18,450".into())]),
            ],
        ),
        "earthbound" => ProgressCard::new(
            None,
            p.parts(),
            None,
            vec![
                CardSection::Party(vec![
                    member("Ness", 23, Some((198, 212)), None),
                    member("Paula", 21, Some((134, 140)), None),
                    member("Jeff", 22, Some((158, 165)), None),
                    member("Poo", 20, Some((172, 172)), None),
                ]),
                CardSection::Stats(vec![("Cash", "$1,240".into()), ("ATM", "$24,800".into())]),
            ],
        ),
        "ff6" => ProgressCard::new(
            Some("File 1".into()),
            p.parts(),
            Some((18, 44)),
            vec![
                CardSection::Party(vec![
                    member("Terra", 32, Some((1480, 1480)), None),
                    member("Locke", 31, Some((1320, 1410)), None),
                    member("Edgar", 32, Some((1590, 1590)), None),
                    member("Celes", 31, Some((1420, 1420)), None),
                ]),
                CardSection::Stats(vec![("Gil", "42,680".into()), ("Espers", "14/27".into())]),
            ],
        ),
        "ff7" => ProgressCard::new(
            Some("Slot 1".into()),
            p.parts(),
            Some((24, 18)),
            vec![
                CardSection::Party(vec![
                    member("Cloud", 36, Some((1840, 1920)), None),
                    member("Tifa", 34, Some((1580, 1620)), None),
                    member("Barret", 35, Some((2040, 2180)), None),
                ]),
                CardSection::Stats(vec![("Gil", "28,450".into()), ("Place", "Cosmo Canyon".into())]),
            ],
        ),
        _ => ProgressCard::from_progress(&p),
    };
    Some(Arc::new(card))
}

/// `POCKETUI_SNAPSHOT_ART_ROM=<rom>`: the made-up Pokémon progress pictured from that ROM (the developer's own copy of a
/// Pokémon game, never in the repository): its places found and the team and badges made, as the thread would.
pub(crate) fn snapshot_art(progress: Option<&Progress>, rom: &str) -> Option<Arc<Art>> {
    // A DS game (64 to 512 MiB): found part by part as the thread does; `POCKETUI_SNAPSHOT_DS_PALETTES=<file>` (the
    // developer's own 496 palette numbers, never in the repository) for a ROM whose code doesn't have the games' table.
    if rom.to_ascii_lowercase().ends_with(".nds") {
        let Some(Progress::Pokemon { art: team, .. }) = progress else { return None };
        use pocket_ui::case_knows::Kind;
        let path = Path::new(rom);
        let places = [Kind::HeartGoldSoulSilver, Kind::Platinum, Kind::DiamondPearl].into_iter().find_map(|k| pocket_ui::case_knows_art::find_nds(path, k)).or_else(|| {
            let numbers = std::fs::read(std::env::var("POCKETUI_SNAPSHOT_DS_PALETTES").ok()?).ok()?;
            [Kind::HeartGoldSoulSilver, Kind::Platinum, Kind::DiamondPearl].into_iter().find_map(|k| pocket_ui::case_knows_art::snapshot_nds_places(path, k, numbers.clone()))
        })?;
        return Some(Arc::new(pocket_ui::case_knows_art::nds_art(path, &places, team)));
    }
    let bytes = std::fs::read(rom).ok()?;
    // A Link to the Past: its pause menu's pendants or crystals (a SNES file may have a copier header).
    if let Some(quest @ Progress::Quest { .. }) = progress {
        let header = if bytes.len() % 1024 == 512 { 512 } else { 0 };
        let places = pocket_ui::case_knows_art::find_zelda(&bytes[header..])?;
        return pocket_ui::case_knows_art::zelda_art(Path::new(rom), places, header as u64, quest).map(Arc::new);
    }
    let Some(Progress::Pokemon { art: team, .. }) = progress else { return None };
    let release = pocket_ui::case_knows::release(crc32fast::hash(&bytes), None)?;
    if matches!(release.kind, pocket_ui::case_knows::Kind::GoldSilver | pocket_ui::case_knows::Kind::Crystal) {
        let places = pocket_ui::case_knows_art::find_gb(&bytes)?;
        return Some(Arc::new(pocket_ui::case_knows_art::gb_art(Path::new(rom), &places, team)));
    }
    let places = pocket_ui::case_knows_art::find(&bytes, release.kind)?;
    Some(Arc::new(pocket_ui::case_knows_art::art(Path::new(rom), &places, team)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Progress from saves off (Cozy extras): `App::case_progress` answers before it comes to the thread, so the thread
    /// is never made and no save or ROM is asked for. On, the first look makes it and asks, once per game.
    #[test]
    fn the_first_look_starts_the_thread_and_asks_once() {
        let k = CaseKnows::default();
        let starts = std::cell::Cell::new(0);
        let dir = tempfile::Builder::new().prefix("pocketui-case-knows-unit-").tempdir().unwrap();
        let start = || {
            starts.set(starts.get() + 1);
            Reader::start(dir.path().to_path_buf(), |_, _, _, _| {})
        };
        assert!(k.look("gba", Path::new("/roms/gba/Emerald.gba"), start).is_none(), "nothing read yet");
        assert!(k.look("gba", Path::new("/roms/gba/Emerald.gba"), || unreachable!("started once")).is_none());
        assert_eq!(starts.get(), 1);
        assert!(k.reader.get().is_some());
        assert_eq!(k.asked.borrow().len(), 1);
    }

    /// Found in the 0.6 video (20.11.2026): on Android the open case of a game never played there showed nothing of the
    /// save Pocket Sync had just brought from the RG35XX Plus; the line came only after the game had run once, because
    /// only a game's end made the case ask again. A save that comes from another Pocket is read at the next look.
    #[test]
    fn a_save_from_another_pocket_is_read_at_the_next_look_without_playing() {
        let k = CaseKnows::default();
        let dir = tempfile::Builder::new().prefix("pocketui-case-knows-sync-").tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let start = || {
            let tx = std::sync::Mutex::new(tx);
            Reader::start(dir.path().to_path_buf(), move |(_, rom), _, _, _| {
                let _ = tx.lock().unwrap().send(rom);
            })
        };
        let rom = Path::new("/roms/snes/Zelda - A Link to the Past.sfc");
        assert!(k.look("snes", rom, start).is_none());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).as_deref(), Ok(rom), "the first look reads the save");
        // The case is looked at again and again while nothing changed: one read.
        k.look("snes", rom, || unreachable!("started once"));
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "nothing changed, nothing read again");
        // Pocket Sync wrote the other Pocket's save: the next look reads it, no game started.
        k.saves_came();
        k.look("snes", rom, || unreachable!("started once"));
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).as_deref(), Ok(rom), "the save that came is read at the next look");
    }

    /// The made-up lines of the N64, SNES, NES, Game Boy and Mega Drive classics: each says its own words, its card the
    /// same, and only on its own game's box, not on its series' other ones nor by the folder's name.
    #[test]
    fn a_retro_classics_preview_is_on_its_own_box_only() {
        let cases = [
            ("banjo-tooie", "Banjo-Tooie (USA).z64", "45 Jiggies · 450 notes · game clock 5:15"),
            ("dk64", "Donkey Kong 64 (USA).z64", "100 of 201 golden bananas · 4 of 8 boss keys · game clock 12:34"),
            ("f-zero-x", "F-Zero X (USA).z64", "1 of 4 cups · Expert class"),
            ("smash-64", "Super Smash Bros. (USA).z64", "10 of 12 fighters"),
            ("mario-party", "Mario Party (USA).z64", "57 stars · 4321 coins"),
            ("super-mario-kart", "Super Mario Kart (USA).sfc", "5 of 11 gold cups"),
            ("super-punch-out", "Super Punch-Out!! (USA).sfc", "2 of 4 circuits"),
            ("actraiser", "ActRaiser (USA).sfc", "ACT Lv. 9"),
            ("ff1", "Final Fantasy (USA).nes", "ACE Lv. 20 · 2 of 4 orbs"),
            ("kirby-adventure", "Kirby's Adventure (USA).nes", "50% complete"),
            ("wario-land", "Wario Land - Super Mario Land 3 (World).gb", "7 of 15 treasures · 12345 coins"),
            ("wario-land-2", "Wario Land II (USA, Europe) (SGB Enhanced).gb", "25 of 50 treasures"),
            ("wario-land-3", "Wario Land 3 (World) (En,Ja).gbc", "50 of 100 treasures"),
            ("pokemon-tcg", "Pokemon Trading Card Game (USA, Australia) (SGB Enhanced) (GB Compatible).gbc", "4 medals · game clock 6:45"),
            ("shining-force", "Shining Force (USA).md", "Chapter 4 · MAX Lv. 14"),
        ];
        // Older previews and the games their names could be taken for.
        let others = [
            ("banjo", "Banjo-Kazooie (USA).z64"),
            ("dkc", "Donkey Kong Country (USA).sfc"),
            ("mario-kart", "Mario Kart 64 (USA).z64"),
            ("ff6", "Final Fantasy VI (Japan).sfc"),
            ("ff7", "Final Fantasy VII (USA) (Disc 1).chd"),
            ("kirby", "Kirby & The Amazing Mirror (USA).gba"),
            ("wario-land-4", "Wario Land 4 (USA, Europe).gba"),
            ("pokemon", "Pokemon - Emerald Version (USA, Europe).gba"),
            ("pinball", "Pokemon Pinball - Ruby & Sapphire (USA).gba"),
            ("circle-of-the-moon", "Castlevania - Circle of the Moon (USA).gba"),
            ("crash-1", "Crash Bandicoot (USA).chd"),
            ("ctr", "CTR - Crash Team Racing (USA).chd"),
            ("silent-hill", "Silent Hill (USA).chd"),
            ("chrono-cross", "Chrono Cross (USA) (Disc 1).chd"),
            ("tomb-raider-2", "Tomb Raider II (USA).chd"),
        ];
        let strangers = ["Mario Party 2 (USA).z64", "ActRaiser 2 (USA).sfc", "Shining Force II (USA).md", "Final Fantasy III (USA).sfc", "Kirby's Dream Land (USA, Europe).gb", "F-Zero (USA).sfc", "Super Mario Land 2 - 6 Golden Coins (USA, Europe).gb"];
        let on = |case: &str, file: &str| snapshot_game(&snapshot_progress(case).unwrap(), &Path::new("/roms/all").join(file));
        for (case, file, line) in cases {
            let progress = snapshot_progress(case).unwrap();
            assert_eq!(progress.parts().join(" · "), line);
            let card = snapshot_card(case).unwrap();
            assert_eq!((&card.header_parts, card.clock), (&progress.parts(), progress.clock()), "{case}");
            assert!(on(case, file), "{case} on {file}");
            let plain = file.split(" (").next().unwrap();
            assert!(on(case, &format!("{plain}.zip")), "{case} on a file without a region");
            for other in cases.iter().map(|c| c.1).filter(|f| *f != file).chain(others.iter().map(|o| o.1)).chain(strangers) {
                assert!(!on(case, other), "{case} on {other}");
            }
            for (other, own) in others {
                assert!(on(other, own), "{other} on {own}");
                assert!(!on(other, file), "{other} on {file}");
            }
            assert!(!snapshot_game(&progress, &Path::new("/roms").join(plain).join("Tetris (World).gb")), "{case}: the folder's name alone");
        }
    }
}
