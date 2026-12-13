//! What pocket-core tells pocket-ui about achievements, through files:
//!
//! - [`Snapshot`] in `SNAPSHOT_FILE`: the running game's list for the pause menu, rewritten when something changes
//!   (an unlock, progress, the game becoming ready) and when the menu opens.
//! - [`Summary`] per game in `<data>/achievements/games/<system>/<rom stem>.json`: "12 of 40" for the game card and
//!   the console page, kept after the game ends. The game card can also look it up itself (`lookup`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where pocket-core leaves the running game's achievements for the pause menu.
pub const SNAPSHOT_FILE: &str = "/tmp/pocket-core.achievements.json";

/// How far the running game got with RetroAchievements.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Signing in and identifying the game.
    #[default]
    Loading,
    Ready,
    /// RetroAchievements doesn't know this game (or it has no achievements).
    NoSet,
    /// The server couldn't be reached and nothing is known from an earlier session.
    Offline,
    /// The account needs signing in again (the token was refused).
    SignedOut,
    /// Something else went wrong; `message` says what.
    Failed,
}

/// One achievement of the running game.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Entry {
    pub id: u32,
    pub title: String,
    pub description: String,
    pub points: u32,
    pub unlocked: bool,
    /// Progress towards it when the set measures one ("3/10"), else empty.
    #[serde(default)]
    pub progress: String,
    #[serde(default)]
    pub percent: f32,
    /// This rcheevos can't run it.
    #[serde(default)]
    pub unsupported: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Snapshot {
    /// The ROM as pocket-ui passed it, so the menu reads the snapshot of its own game only.
    pub rom: String,
    pub state: State,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub game: String,
    #[serde(default)]
    pub game_id: u32,
    #[serde(default)]
    pub unlocked: u32,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub points: u32,
    #[serde(default)]
    pub points_unlocked: u32,
    /// Unlocks not confirmed by the server yet (offline); they are sent later.
    #[serde(default)]
    pub waiting: u32,
    /// Hardcore's rules hold for this game now (`session::hardcore_applies`): the pause menu leaves out Save, Load,
    /// Earlier and Cheats and says why.
    #[serde(default)]
    pub hardcore: bool,
    #[serde(default)]
    pub achievements: Vec<Entry>,
}

impl Snapshot {
    /// The snapshot of `rom`, if pocket-core wrote one for that game.
    pub fn read(path: &Path, rom: &Path) -> Option<Snapshot> {
        let s: Snapshot = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (Path::new(&s.rom) == rom).then_some(s)
    }

    pub fn write(&self, path: &Path) {
        match serde_json::to_vec(self) {
            Ok(bytes) => {
                if let Err(e) = crate::fsutil::write_atomic(path, &bytes) {
                    eprintln!("achievements: can't write {}: {e}", path.display());
                }
            }
            Err(e) => eprintln!("achievements: {e}"),
        }
    }

    /// "12 of 40 unlocked · 85 of 400 points" for the top of the list.
    pub fn headline(&self) -> String {
        match self.state {
            State::Ready if self.total > 0 => {
                let (unlocked, total, earned, points) = (self.unlocked, self.total, self.points_unlocked, self.points);
                let mut s = if points == 1 { format!("{unlocked} of {total} unlocked · {earned} of 1 point") }
                else { format!("{unlocked} of {total} unlocked · {earned} of {points} points") };
                if self.waiting > 0 {
                    s.push_str(&format!(" · {} to send", self.waiting));
                }
                s
            }
            _ => self.state_text(),
        }
    }

    /// What the state means, in a sentence.
    pub fn state_text(&self) -> String {
        match self.state {
            State::Loading => "Looking up this game on RetroAchievements…".into(),
            State::Ready if self.total == 0 => "This game has no achievements yet.".into(),
            State::Ready => format!("{} of {} unlocked", self.unlocked, self.total),
            State::NoSet => "RetroAchievements has no achievements for this version of the game.".into(),
            State::Offline => "Couldn't reach RetroAchievements. Unlocks count once the Pocket is online at the start of a game.".into(),
            State::SignedOut => "RetroAchievements didn't accept the sign-in. Sign in again under Settings › Playing › RetroAchievements.".into(),
            State::Failed if self.message.is_empty() => "RetroAchievements isn't available for this game.".into(),
            State::Failed => format!("RetroAchievements: {}", self.message),
        }
    }
}

/// The player's tally for one game, kept for the game card and the console page.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Summary {
    /// 0: RetroAchievements doesn't know the game.
    pub game_id: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub unlocked: u32,
    /// Unix seconds of the last update.
    #[serde(default)]
    pub updated: u64,
}

/// The signed-in account's user name, for callers that don't carry an account (pocket-core's session writes the tally of
/// the account it was started with, which is the one in the file).
fn signed_in(data_dir: &Path) -> Option<String> {
    super::account::Account::load(data_dir).map(|a| a.username)
}

/// The file `path_of(system)` read for `rom` in its own system's folder and in the other Android view's ([`other_view_for`]),
/// the newer counting.
fn read_newest<T: serde::de::DeserializeOwned>(path_of: impl Fn(&str) -> PathBuf, system: &str, rom: &Path, updated: impl Fn(&T) -> u64) -> Option<T> {
    let read = |system: &str| std::fs::read(path_of(system)).ok().and_then(|b| serde_json::from_slice::<T>(&b).ok());
    let own = read(system);
    match other_view_for(crate::region_pairs::own_system(system, rom), rom).and_then(read) {
        Some(other) if own.as_ref().is_none_or(|o| updated(&other) > updated(o)) => Some(other),
        _ => own,
    }
}

impl Summary {
    /// The tally of the signed-in account ([`Summary::path_for`]).
    pub fn path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
        Self::path_for(data_dir, signed_in(data_dir).as_deref(), system, rom)
    }

    /// `<data>/achievements/users/<account>/games/<system>/<rom stem>.json`: every account keeps its own numbers. By the
    /// file's stem, as the player names it wherever it opened the game from.
    pub fn path_for(data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) -> PathBuf {
        let system = crate::region_pairs::own_system(system, rom);
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
        super::user_dir(data_dir, user).join("games").join(system).join(format!("{stem}.json"))
    }

    fn legacy_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
        let system = crate::region_pairs::own_system(system, rom);
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
        super::dir(data_dir).join("games").join(system).join(format!("{stem}.json"))
    }

    /// The signed-in account's tally of the game ([`Summary::load_for`]).
    pub fn load(data_dir: &Path, system: &str, rom: &Path) -> Option<Summary> {
        Self::load_for(data_dir, signed_in(data_dir).as_deref(), system, rom)
    }

    /// `user`'s kept tally; where its own folder has none, the one the other Android view keeps for it ([`other_view`]).
    /// A tally from before accounts had folders counts only for the account they went to ([`super::owns_legacy`]).
    pub fn load_for(data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) -> Option<Summary> {
        read_newest(|s| Self::path_for(data_dir, user, s, rom), system, rom, |s: &Summary| s.updated).or_else(|| {
            user.filter(|u| super::owns_legacy(data_dir, u))
                .and_then(|_| read_newest(|s| Self::legacy_path(data_dir, s, rom), system, rom, |s: &Summary| s.updated))
        })
    }

    /// Kept for the signed-in account ([`Summary::save_for`]).
    pub fn save(&self, data_dir: &Path, system: &str, rom: &Path) {
        self.save_for(data_dir, signed_in(data_dir).as_deref(), system, rom);
    }

    /// Kept for `user`, the account the numbers were asked with, whoever is signed in by now.
    pub fn save_for(&self, data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            if let Err(e) = crate::fsutil::write_atomic(&Self::path_for(data_dir, user, system, rom), &bytes) {
                eprintln!("achievements: can't keep the tally: {e}");
            }
        }
    }

    /// The game's achievement count for its card, when it has a set.
    pub fn text(&self) -> Option<String> {
        match self.total {
            _ if self.game_id == 0 => None,
            0 => None,
            1 => Some(format!("{} of 1 achievement", self.unlocked)),
            total => Some(format!("{} of {total} achievements", self.unlocked)),
        }
    }
}

/// One cached achievement of a game for browsing from the game card and the dual-screen lower panel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Trophy {
    pub id: u32,
    pub title: String,
    pub description: String,
    pub points: u32,
    /// Unlocked in softcore or hardcore.
    #[serde(default)]
    pub unlocked: bool,
    /// Unlocked in hardcore mode (counts as unlocked as well).
    #[serde(default)]
    pub hardcore: bool,
    /// RetroAchievements badge name (matches `<data>/achievements/badges/<badge>.png` when cached).
    #[serde(default)]
    pub badge: String,
    /// Achievement type from rcheevos (0 standard, 1 missable, 2 progression, 3 win).
    #[serde(default)]
    pub kind: u8,
}

impl Trophy {
    /// True when earned in either hardcore or softcore.
    pub fn is_unlocked(&self) -> bool {
        self.unlocked || self.hardcore
    }
}

/// The full cached achievement list of one game, kept atomically under `<data>/achievements/sets/<system>/<stem>.json`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct GameSet {
    /// 0: RetroAchievements knows no game for this hash.
    pub game_id: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub hash: String,
    /// Unix seconds of the last refresh.
    #[serde(default)]
    pub updated: u64,
    #[serde(default)]
    pub achievements: Vec<Trophy>,
}

impl GameSet {
    /// `<data>/achievements/users/<account>/sets/<system>/<rom stem>~<path tag>.json`: the list holds the account's own
    /// unlocks, and two games with one file name in two folders keep a list each ([`super::path_tag`]).
    pub fn path_for(data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) -> PathBuf {
        let system = crate::region_pairs::own_system(system, rom);
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
        super::user_dir(data_dir, user).join("sets").join(system).join(format!("{stem}~{}.json", super::path_tag(rom)))
    }

    fn legacy_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
        let system = crate::region_pairs::own_system(system, rom);
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
        super::dir(data_dir).join("sets").join(system).join(format!("{stem}.json"))
    }

    /// The signed-in account's cached list of the game ([`GameSet::load_for`]).
    pub fn load(data_dir: &Path, system: &str, rom: &Path) -> Option<GameSet> {
        Self::load_for(data_dir, signed_in(data_dir).as_deref(), system, rom)
    }

    /// `user`'s cached achievement list of the game, preferring the newer copy across Android's paired folder view. A
    /// list from before accounts had folders counts only for the account they went to ([`super::owns_legacy`]).
    pub fn load_for(data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) -> Option<GameSet> {
        read_newest(|s| Self::path_for(data_dir, user, s, rom), system, rom, |s: &GameSet| s.updated).or_else(|| {
            user.filter(|u| super::owns_legacy(data_dir, u))
                .and_then(|_| read_newest(|s| Self::legacy_path(data_dir, s, rom), system, rom, |s: &GameSet| s.updated))
        })
    }

    /// Loads `username`'s cached list, falling back to that account's offline session (`offline/<hash>.json`) when a game
    /// was already played before its set cache was fetched, and always merges the account's pending offline unlocks.
    /// Signed out (`None`): nothing personal is shown, so no list.
    pub fn load_for_view(data_dir: &Path, system: &str, rom: &Path, username: Option<&str>) -> Option<GameSet> {
        let username = username?;
        let pending = super::offline::Pending::load(data_dir, username);
        let mut set = Self::load_for(data_dir, Some(username), system, rom).or_else(|| {
            let summary = Summary::load_for(data_dir, Some(username), system, rom)?;
            if summary.hash.is_empty() {
                return None;
            }
            super::offline::load_game_set_from_offline(data_dir, &summary.hash, Some(&pending))
        })?;
        set.apply_pending(&pending);
        Some(set)
    }

    /// Kept for `user`, the account the list was asked with.
    pub fn save_for(&self, data_dir: &Path, user: Option<&str>, system: &str, rom: &Path) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            if let Err(e) = crate::fsutil::write_atomic(&Self::path_for(data_dir, user, system, rom), &bytes) {
                eprintln!("achievements: can't keep the game's list: {e}");
            }
        }
    }

    /// Merges unconfirmed offline unlocks belonging to this game's hash so they appear unlocked immediately.
    pub fn apply_pending(&mut self, pending: &super::offline::Pending) {
        if self.hash.is_empty() {
            return;
        }
        let ids = pending.ids_for(&self.hash);
        let hard = pending.hardcore_ids_for(&self.hash);
        if ids.is_empty() && hard.is_empty() {
            return;
        }
        for a in &mut self.achievements {
            if hard.contains(&a.id) {
                a.unlocked = true;
                a.hardcore = true;
            } else if ids.contains(&a.id) {
                a.unlocked = true;
            }
        }
    }

    pub fn has_set(&self) -> bool {
        self.game_id != 0 && !self.achievements.is_empty()
    }

    pub fn total(&self) -> u32 {
        self.achievements.len() as u32
    }

    pub fn unlocked_count(&self) -> u32 {
        self.achievements.iter().filter(|a| a.is_unlocked()).count() as u32
    }

    pub fn hardcore_count(&self) -> u32 {
        self.achievements.iter().filter(|a| a.hardcore).count() as u32
    }

    pub fn total_points(&self) -> u32 {
        self.achievements.iter().map(|a| a.points).sum()
    }

    pub fn earned_points(&self) -> u32 {
        self.achievements.iter().filter(|a| a.is_unlocked()).map(|a| a.points).sum()
    }

    pub fn percent(&self) -> u32 {
        if self.achievements.is_empty() {
            return 0;
        }
        super::case_line::percent(self.unlocked_count(), self.total())
    }

    pub fn mastered(&self) -> bool {
        self.has_set() && self.unlocked_count() == self.total()
    }

    pub fn mastered_hardcore(&self) -> bool {
        self.has_set() && self.hardcore_count() == self.total()
    }

    /// Matching `Summary` tally derived from this list, keeping the card and console page in sync.
    pub fn summary(&self) -> Summary {
        Summary {
            game_id: self.game_id,
            title: self.title.clone(),
            hash: self.hash.clone(),
            total: self.total(),
            unlocked: self.unlocked_count(),
            updated: self.updated,
        }
    }
}

/// The name the other Android view gives a folder this one calls `system`, for the one pair they name differently with
/// the same achievements: another card's `WSC` folder is WonderSwan Color in the handheld view (`library::system_for_folder`)
/// and WonderSwan in the Mobile view (`document_library::folder_system`), and the player keeps a game's tally under the name
/// of the view that started it. (ROMs/ngc and the Wii's names mean different consoles in the two views: `play_route_cfg`
/// tests list them.)
pub fn other_view(system: &str) -> Option<&'static str> {
    match system {
        "wonderswancolor" => Some("wonderswan"),
        "wonderswan" => Some("wonderswancolor"),
        _ => None,
    }
}

/// [`other_view`] for the game `rom`: only for a game in a folder called `WSC` (or below it), the one name the two views read
/// differently (`play_route_cfg` tests). A game in `wonderswan/` or `WS/` never reads `wonderswancolor/`'s tally of another
/// game with its file name. Of the two tallies the newer counts.
pub fn other_view_for(system: &str, rom: &Path) -> Option<&'static str> {
    // At any depth: a library reads games in subfolders (`WSC/Favorites/Game.wsc`).
    let in_wsc = rom.parent().is_some_and(|p| p.components().any(|c| c.as_os_str().to_str().is_some_and(|n| n.eq_ignore_ascii_case("wsc"))));
    other_view(system).filter(|_| in_wsc)
}

/// The tallies of a console's games that have a set: (unlocked, total, games), for the console page. Reads the
/// console's folder of tallies once (only games played or looked up have one), not a file per game.
pub fn console_tally<'a>(data_dir: &Path, system: &str, roms: impl Iterator<Item = &'a Path>) -> Option<(u32, u32, usize)> {
    console_tally_for(data_dir, signed_in(data_dir).as_deref(), system, roms)
}

/// The folders of the signed-in account's tallies (`<root>/<system>/<stem>.json`), the later one counting over the earlier:
/// those from before accounts had folders when they went to this account, then its own. Signed out: the folder of what was
/// kept while nobody was signed in.
pub fn tally_roots(data_dir: &Path) -> Vec<PathBuf> {
    let user = signed_in(data_dir);
    let mut roots = Vec::new();
    if user.as_deref().is_some_and(|u| super::owns_legacy(data_dir, u)) {
        roots.push(super::dir(data_dir).join("games"));
    }
    roots.push(super::user_dir(data_dir, user.as_deref()).join("games"));
    roots
}

/// [`console_tally`] of `user`'s tallies (signed out: those kept while nobody was signed in, none in practice).
pub fn console_tally_for<'a>(data_dir: &Path, user: Option<&str>, system: &str, roms: impl Iterator<Item = &'a Path>) -> Option<(u32, u32, usize)> {
    // The account's folder, over the tallies from before accounts had folders when they went to this account.
    let mut roots = vec![super::user_dir(data_dir, user).join("games")];
    if user.is_some_and(|u| super::owns_legacy(data_dir, u)) {
        roots.insert(0, super::dir(data_dir).join("games"));
    }
    let read = |system: &str| {
        let mut kept: std::collections::HashMap<String, Summary> = std::collections::HashMap::new();
        for root in &roots {
            for e in std::fs::read_dir(root.join(system)).into_iter().flatten().flatten() {
                let path = e.path();
                if let (Some(stem), Ok(bytes)) = (path.file_stem().and_then(|s| s.to_str()).map(str::to_string), std::fs::read(&path)) {
                    if let Ok(s) = serde_json::from_slice::<Summary>(&bytes) {
                        kept.insert(stem, s);
                    }
                }
            }
        }
        kept
    };
    let kept = read(system);
    // The other Android view's folder for the same games (`other_view_for`: games in a folder of another name only), the
    // newer tally of a game counting.
    let others = other_view(system).map(read).unwrap_or_default();
    let (mut unlocked, mut total, mut games) = (0, 0, 0);
    for rom in roms {
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let own = kept.get(stem);
        let other = other_view_for(system, rom).and_then(|_| others.get(stem));
        let newest = match (own, other) {
            (Some(o), Some(t)) => Some(if t.updated > o.updated { t } else { o }),
            (o, t) => o.or(t),
        };
        if let Some(s) = newest.filter(|s| s.game_id != 0 && s.total > 0) {
            unlocked += s.unlocked.min(s.total);
            total += s.total;
            games += 1;
        }
    }
    (games > 0).then_some((unlocked, total, games))
}

/// "35 of 120 achievements in 3 games" for the console page.
pub fn console_text(t: (u32, u32, usize)) -> String {
    let (unlocked, total, games) = t;
    match (total, games) {
        (1, 1) => format!("{unlocked} of 1 achievement in 1 game"),
        (1, _) => format!("{unlocked} of 1 achievement in {games} games"),
        (_, 1) => format!("{unlocked} of {total} achievements in 1 game"),
        _ => format!("{unlocked} of {total} achievements in {games} games"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn the_menu_reads_only_its_own_game() {
        let dir = TestDir::new("ra-snap");
        let path = dir.join("snap.json");
        let s = Snapshot {
            rom: "/roms/nes/a.nes".into(),
            state: State::Ready,
            unlocked: 1,
            total: 2,
            points: 7,
            points_unlocked: 5,
            ..Default::default()
        };
        s.write(&path);
        assert_eq!(Snapshot::read(&path, Path::new("/roms/nes/a.nes")), Some(s.clone()));
        assert_eq!(Snapshot::read(&path, Path::new("/roms/nes/b.nes")), None);
        assert_eq!(s.headline(), "1 of 2 unlocked · 5 of 7 points");
        assert_eq!(Snapshot { points: 1, points_unlocked: 1, ..s.clone() }.headline(), "1 of 2 unlocked · 1 of 1 point");
        let waiting = Snapshot { waiting: 1, ..s };
        assert!(waiting.headline().ends_with("· 1 to send"));
    }

    #[test]
    fn every_state_has_words() {
        for state in [State::Loading, State::Ready, State::NoSet, State::Offline, State::SignedOut, State::Failed] {
            let s = Snapshot { state, ..Default::default() };
            assert!(!s.headline().is_empty() && !s.state_text().is_empty(), "{state:?}");
        }
        let failed = Snapshot {
            state: State::Failed,
            message: "Unknown game".into(),
            ..Default::default()
        };
        assert_eq!(failed.state_text(), "RetroAchievements: Unknown game");
    }

    #[test]
    fn tallies_for_the_card_and_the_console_page() {
        let dir = TestDir::new("ra-tally");
        let (a, b, c) = (Path::new("/r/nes/A.nes"), Path::new("/r/nes/B.zip"), Path::new("/r/nes/C.nes"));
        assert_eq!(console_tally(&dir, "nes", [a, b, c].into_iter()), None);
        Summary {
            game_id: 1,
            total: 20,
            unlocked: 5,
            ..Default::default()
        }
        .save(&dir, "nes", a);
        Summary {
            game_id: 2,
            total: 10,
            unlocked: 10,
            ..Default::default()
        }
        .save(&dir, "nes", b);
        // Known to RetroAchievements as having no set: not counted, and no line on the card.
        let none = Summary {
            game_id: 0,
            ..Default::default()
        };
        none.save(&dir, "nes", c);
        assert_eq!(none.text(), None);
        assert_eq!(Summary::load(&dir, "nes", a).unwrap().text().as_deref(), Some("5 of 20 achievements"));
        assert_eq!(Summary { game_id: 7, unlocked: 0, total: 1, ..Default::default() }.text().as_deref(), Some("0 of 1 achievement"));
        let t = console_tally(&dir, "nes", [a, b, c].into_iter()).unwrap();
        assert_eq!(t, (15, 30, 2));
        assert_eq!(console_text(t), "15 of 30 achievements in 2 games");
        assert_eq!(console_text((1, 5, 1)), "1 of 5 achievements in 1 game");
        assert_eq!(console_text((1, 1, 1)), "1 of 1 achievement in 1 game");
        assert_eq!(crate::i18n::tr_in(crate::i18n::Lang::De, &console_text(t)), "15 von 30 Erfolgen in 2 Spielen");
    }

    /// The other Android view's tally (`other_view_for`) counts only for a game in a folder of another name, and then the
    /// newer of the two: a WonderSwan game never takes a WonderSwan Color game's tally that has its file name, and an
    /// older tally of one view never hides the other's newer unlock.
    #[test]
    fn the_other_views_tally_only_for_its_folder_and_only_when_newer() {
        let dir = crate::testutil::TestDir::new("tally-other-view");
        let data: &Path = &dir;
        let tally = |unlocked: u32, updated: u64| Summary { game_id: 7, total: 10, unlocked, updated, ..Default::default() };
        // Two games with one file name, each in its own system's folder: never each other's.
        let (ws, wsc) = (Path::new("/r/wonderswan/Game.ws"), Path::new("/r/wonderswancolor/Game.wsc"));
        tally(9, 500).save(data, "wonderswancolor", wsc);
        assert_eq!(Summary::load(data, "wonderswan", ws), None, "a WonderSwan game is not the Color game of its name");
        assert_eq!(console_tally(data, "wonderswan", [ws].into_iter()), None);
        let other_card = Path::new("/r/WS/Game.ws");
        assert_eq!(Summary::load(data, "wonderswan", other_card), None, "WS/ is WonderSwan in both views: no other view's tally");
        // Another card's WSC folder: the handheld view's WonderSwan Color, the Mobile view's WonderSwan.
        let card = Path::new("/r/WSC/Lantern Road.wsc");
        tally(2, 100).save(data, "wonderswancolor", card);
        tally(6, 300).save(data, "wonderswan", card);
        let sub = Path::new("/r/WSC/Favourites/Star Courier.wsc");
        tally(4, 200).save(data, "wonderswan", sub);
        assert_eq!(Summary::load(data, "wonderswancolor", sub).map(|s| s.unlocked), Some(4), "a game in a subfolder of WSC too");
        for system in ["wonderswancolor", "wonderswan"] {
            assert_eq!(Summary::load(data, system, card).map(|s| s.unlocked), Some(6), "{system}: the newer tally");
            assert_eq!(console_tally(data, system, [card].into_iter()), Some((6, 10, 1)), "{system}");
        }
    }
}
