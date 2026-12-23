//! "12 of 40 achievements" on the game card for a game that hasn't been played with achievements yet: the ROM's hash
//! names the game (`r=gameid`), and one request per console brings the player's numbers for all of its games
//! (`r=allprogress`, kept for an hour in `<data>/achievements/progress/<console>.json`). The result is the game's
//! `Summary`, as pocket-core writes it after playing. Runs on a background thread when a card opens; asks the server at
//! most once an hour per game (once a week for a game RetroAchievements doesn't know).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::account::Account;
use super::api::{self, Progress};
use super::consoles;
use super::http::Transport;
use super::offline::Pending;
use super::snapshot::{GameSet, Summary, Trophy};

/// How long a game's numbers are trusted before the card asks again.
pub const FRESH_FOR: u64 = 3600;
/// How long "RetroAchievements doesn't know this game" is trusted.
pub const UNKNOWN_FOR: u64 = 7 * 24 * 3600;

/// Why a lookup brought nothing: whether asking again soon can bring more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    /// The file has no RetroAchievements hash and none is kept for it: a disc image that can't be hashed, or a placeholder
    /// of Android's handheld view. The same file gives the same answer however often it is asked.
    Unhashable,
    /// Nothing came this time, and why: no connection, a server that refused, a file that can't be opened right now.
    Unanswered(String),
}

impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Miss::Unhashable => f.write_str("unidentified"),
            Miss::Unanswered(why) => f.write_str(why),
        }
    }
}

/// Whether a kept hash and id name the game, so that a lookup needs no hash of the file ([`identify`]).
pub fn names_game(hash: &str, game_id: u32) -> bool {
    !hash.is_empty() && game_id != 0
}

#[derive(Serialize, Deserialize, Default)]
struct ConsoleProgress {
    updated: u64,
    games: Vec<(u32, u32, u32)>,
}

/// The account's own numbers: `users/<account>/progress/<console>.json`. The list of before accounts had folders is
/// not read: it is an hour's copy, asked again.
fn progress_path(data_dir: &Path, username: &str, console: u32) -> PathBuf {
    super::user_dir(data_dir, Some(username)).join("progress").join(format!("{console}.json"))
}

/// Whether the card should look the game up now (nothing known, or known for too long).
pub fn wanted(summary: Option<&Summary>, now: u64) -> bool {
    match summary {
        None => true,
        Some(s) if s.game_id == 0 => now.saturating_sub(s.updated) > UNKNOWN_FOR,
        Some(s) => now.saturating_sub(s.updated) > FRESH_FOR,
    }
}

/// The console's progress list, from the hour-old copy or the server. The copy is not used when it is older than
/// `newer_than` (the game's own tally, which pocket-core may have written after playing: an older list would take back
/// what was just unlocked); `fresh` asks the server whatever the copy (a game just ended).
fn console_progress(transport: &dyn Transport, data_dir: &Path, account: &Account, console: u32, now: u64, newer_than: u64, fresh: bool) -> Option<Vec<Progress>> {
    let path = progress_path(data_dir, &account.username, console);
    let kept: Option<ConsoleProgress> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(k) = kept.as_ref().filter(|k| !fresh && now.saturating_sub(k.updated) <= FRESH_FOR && k.updated >= newer_than) {
        return Some(
            k.games
                .iter()
                .map(|&(game_id, total, unlocked)| Progress { game_id, total, unlocked })
                .collect(),
        );
    }
    match api::all_progress(transport, account, console) {
        Ok(list) => {
            let k = ConsoleProgress {
                updated: now,
                games: list.iter().map(|p| (p.game_id, p.total, p.unlocked)).collect(),
            };
            if let Ok(bytes) = serde_json::to_vec(&k) {
                let _ = crate::fsutil::write_atomic(&path, &bytes);
            }
            Some(list)
        }
        Err(e) => {
            eprintln!("achievements: no progress list for console {console}: {e}");
            kept.filter(|k| k.updated >= newer_than).map(|k| {
                k.games
                    .iter()
                    .map(|&(game_id, total, unlocked)| Progress { game_id, total, unlocked })
                    .collect()
            })
        }
    }
}

/// Looks the game up and keeps the answer. A [`Miss`] when the system has no achievements, the ROM can't be hashed or the
/// server couldn't be asked; a summary with game_id 0 when RetroAchievements doesn't know the game. `fresh`: the
/// numbers from the server now, not from the console's kept list (after a game ended).
pub fn lookup(transport: &dyn Transport, data_dir: &Path, account: &Account, system: &str, rom: &Path, now: u64, fresh: bool) -> Result<Summary, Miss> {
    let console = consoles::console_id(system).ok_or(Miss::Unhashable)?;
    let user = Some(account.username.as_str());
    let known = Summary::load_for(data_dir, user, system, rom);
    // The list of this very file knows its hash for sure; the tally (by file name) may be another folder's game of that name.
    let listed = GameSet::load_for(data_dir, user, system, rom).filter(|s| !s.hash.is_empty() && s.game_id != 0);
    let kept = listed.map(|s| (s.hash, s.game_id)).or_else(|| known.as_ref().map(|s| (s.hash.clone(), s.game_id)));
    let (hash, game_id) = identify(transport, data_dir, console, rom, kept, fresh)?;
    // A tally of another game (a different id) says nothing about this one's numbers.
    let known = known.filter(|k| k.game_id == game_id && (k.hash.is_empty() || k.hash.eq_ignore_ascii_case(&hash)));
    if game_id == 0 {
        let s = Summary {
            game_id: 0,
            hash,
            updated: now,
            ..Default::default()
        };
        s.save_for(data_dir, user, system, rom);
        return Ok(s);
    }
    let newer_than = known.as_ref().map_or(0, |k| k.updated);
    let list = console_progress(transport, data_dir, account, console, now, newer_than, fresh)
        .ok_or_else(|| Miss::Unanswered("no progress list".into()))?;
    let p = list.iter().find(|p| p.game_id == game_id);
    let s = Summary {
        game_id,
        title: known.map(|k| k.title).unwrap_or_default(),
        hash,
        total: p.map_or(0, |p| p.total),
        unlocked: p.map_or(0, |p| p.unlocked),
        updated: now,
    };
    Ok(keep_unless_newer(&s, data_dir, user, system, rom, now))
}

/// Keeps `s` unless the game's tally changed since this lookup began at `started` (a game played meanwhile wrote a newer
/// one): that one is the answer then, never taken back by an older question.
fn keep_unless_newer(s: &Summary, data_dir: &Path, user: Option<&str>, system: &str, rom: &Path, started: u64) -> Summary {
    match Summary::load_for(data_dir, user, system, rom).filter(|l| l.updated > started && l.game_id == s.game_id) {
        Some(newer) => newer,
        None => {
            s.save_for(data_dir, user, system, rom);
            s.clone()
        }
    }
}

/// The game's hash and RetroAchievements id. `kept`: what an earlier answer said, trusted as it is unless `fresh` (a game
/// just ended): then the file is hashed again as it is played (its active patches), and the kept id counts only for that
/// same hash, so a translation patched in or a ROM replaced since is identified anew. A placeholder of Android's handheld
/// view has no bytes to hash: only a hash a session of the game brought counts, and without one the game stays
/// unidentified (never "unknown to RetroAchievements").
fn identify(transport: &dyn Transport, data_dir: &Path, console: u32, rom: &Path, kept: Option<(String, u32)>, fresh: bool) -> Result<(String, u32), Miss> {
    let unhashable = super::is_placeholder(rom) && !consoles::hashes_file_name(console);
    identify_as(transport, data_dir, console, rom, kept, fresh, unhashable)
}

/// [`identify`], told whether the file can't be hashed (a placeholder).
fn identify_as(transport: &dyn Transport, data_dir: &Path, console: u32, rom: &Path, kept: Option<(String, u32)>, fresh: bool, unhashable: bool) -> Result<(String, u32), Miss> {
    let kept = kept.filter(|(h, id)| names_game(h, *id));
    if unhashable {
        return kept.ok_or(Miss::Unhashable);
    }
    if let Some(k) = kept.as_ref().filter(|_| !fresh) {
        return Ok(k.clone());
    }
    let patches = crate::softpatch::active_patches(data_dir, rom);
    let hash = super::hash_rom_with_patches(console, rom, &patches).ok_or_else(|| match std::fs::File::open(rom) {
        // Not there right now (its card is out): nothing said about the file itself.
        Err(e) => Miss::Unanswered(format!("can't read the file: {e}")),
        Ok(_) => Miss::Unhashable,
    })?;
    if let Some(k) = kept.filter(|(h, _)| h.eq_ignore_ascii_case(&hash)) {
        return Ok(k);
    }
    let id = api::resolve_hash(transport, &hash).map_err(Miss::Unanswered)?;
    Ok((hash, id))
}

/// Whether the game's full cached trophy list (`GameSet`) should be fetched or refreshed now: missing, older than
/// `FRESH_FOR` (or `UNKNOWN_FOR` for unknown games), or older than the game's own `Summary` tally (e.g. a play
/// session unlocked something since the list was last fetched).
pub fn set_wanted(set: Option<&GameSet>, summary: Option<&Summary>, now: u64) -> bool {
    match set {
        None => true,
        Some(s) if s.game_id == 0 => now.saturating_sub(s.updated) > UNKNOWN_FOR,
        Some(s) => {
            now.saturating_sub(s.updated) > FRESH_FOR
                || summary.is_some_and(|sum| {
                    let same_game = sum.game_id == s.game_id && (sum.hash.is_empty() || s.hash.is_empty() || sum.hash.eq_ignore_ascii_case(&s.hash));
                    // A newer tally of the same game with other numbers, or one that names another game or hash for this
                    // file (a ROM replaced or patched since the list was kept).
                    if same_game { sum.updated > s.updated || sum.unlocked != s.unlocked_count() } else { sum.updated > s.updated }
                })
        }
    }
}

/// Fetches and atomically caches the full per-game achievement list (`GameSet`) without starting a RetroAchievements
/// play session, merging pending offline unlocks and updating `Summary` to match. Returns the cached copy immediately
/// when `!fresh` and still fresh; returns `Err` when unreachable so callers can keep showing any older cached list.
pub fn lookup_game_set(
    transport: &dyn Transport,
    data_dir: &Path,
    account: &Account,
    system: &str,
    rom: &Path,
    now: u64,
    fresh: bool,
) -> Result<GameSet, Miss> {
    let console = consoles::console_id(system).ok_or(Miss::Unhashable)?;
    let user = Some(account.username.as_str());
    let cached = GameSet::load_for(data_dir, user, system, rom);
    let known_summary = Summary::load_for(data_dir, user, system, rom);
    if !fresh && !set_wanted(cached.as_ref(), known_summary.as_ref(), now) {
        if let Some(mut s) = cached {
            let pending = Pending::load(data_dir, &account.username);
            s.apply_pending(&pending);
            return Ok(s);
        }
    }
    // A known hash and game_id from the cached list of this very file save hashing and asking again (`identify`: not
    // after a game ended, when the file is hashed again). The card's tally goes by file name and may be another folder's
    // game of that name: the file is hashed then, and its id counts for that same hash only (a placeholder, which can't be
    // hashed, takes it as it is).
    let listed = cached.as_ref().filter(|s| !s.hash.is_empty() && s.game_id != 0).map(|s| (s.hash.clone(), s.game_id));
    let (kept, hash_again) = match listed {
        Some(k) => (Some(k), fresh),
        None => (known_summary.as_ref().map(|s| (s.hash.clone(), s.game_id)), true),
    };
    let (hash, game_id) = identify(transport, data_dir, console, rom, kept, hash_again)?;
    if game_id == 0 {
        let empty = GameSet {
            game_id: 0,
            title: String::new(),
            hash: hash.clone(),
            updated: now,
            achievements: Vec::new(),
        };
        empty.save_for(data_dir, user, system, rom);
        let _ = keep_unless_newer(&empty.summary(), data_dir, user, system, rom, now);
        return Ok(empty);
    }
    let set_data = api::game_sets(transport, account, game_id, &hash).map_err(Miss::Unanswered)?;
    let soft_ids: std::collections::HashSet<u32> = api::user_unlocks(transport, account, game_id, false).map_err(Miss::Unanswered)?.into_iter().collect();
    let hard_ids: std::collections::HashSet<u32> = api::user_unlocks(transport, account, game_id, true).map_err(Miss::Unanswered)?.into_iter().collect();
    let mut set = GameSet {
        game_id: if set_data.game_id != 0 { set_data.game_id } else { game_id },
        title: set_data.title,
        hash,
        updated: now,
        achievements: set_data
            .achievements
            .into_iter()
            .map(|a| {
                let hardcore = hard_ids.contains(&a.id);
                let unlocked = hardcore || soft_ids.contains(&a.id);
                Trophy {
                    id: a.id,
                    title: a.title,
                    description: a.description,
                    points: a.points,
                    unlocked,
                    hardcore,
                    badge: a.badge,
                    kind: a.kind,
                }
            })
            .collect(),
    };
    let pending = Pending::load(data_dir, &account.username);
    set.apply_pending(&pending);
    set.save_for(data_dir, user, system, rom);
    let _ = keep_unless_newer(&set.summary(), data_dir, user, system, rom, now);
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::api::tests::Mock;
    use crate::achievements::http::Response;
    use crate::testutil::TestDir;

    #[test]
    fn a_game_is_looked_up_once_and_its_numbers_refreshed_hourly() {
        let dir = TestDir::new("ra-lookup");
        let rom = dir.join("Game.gb");
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        let account = Account {
            username: "Alex".into(),
            token: "Tk".into(),
            display_name: String::new(),
            hardcore: false,
        };
        let mock = Mock::new(vec![
            ("gameid", Response::ok(r#"{"Success":true,"GameID":1234}"#)),
            (
                "allprogress",
                Response::ok(r#"{"Success":true,"Response":{"1234":{"Achievements":40,"Unlocked":12,"UnlockedHardcore":0}}}"#),
            ),
        ]);
        assert!(wanted(None, 1000));
        let s = lookup(&mock, &dir, &account, "gb", &rom, 1000, false).unwrap();
        assert_eq!(s.text().as_deref(), Some("12 of 40 achievements"));
        assert!(!wanted(Some(&s), 1000 + FRESH_FOR));
        assert!(wanted(Some(&s), 1001 + FRESH_FOR));
        // An hour later: no new hash lookup, and the console's list comes from the server again.
        lookup(&mock, &dir, &account, "gb", &rom, 1001 + FRESH_FOR, false).unwrap();
        let asked: Vec<String> = mock.asked.lock().unwrap().iter().filter_map(|r| r.post_data.clone()).collect();
        assert_eq!(asked.iter().filter(|p| p.starts_with("r=gameid")).count(), 1, "{asked:?}");
        assert_eq!(asked.iter().filter(|p| p.starts_with("r=allprogress")).count(), 2, "{asked:?}");
        // A second game of the same console within the hour uses the kept list.
        let other = dir.join("Other.gb");
        std::fs::write(&other, vec![9u8; 4096]).unwrap();
        lookup(&mock, &dir, &account, "gb", &other, 1002 + FRESH_FOR, false).unwrap();
        assert_eq!(
            mock.asked
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.post_data.as_deref().is_some_and(|p| p.starts_with("r=allprogress")))
                .count(),
            2
        );
        // No achievements for PICO-8; nothing asked.
        assert_eq!(lookup(&mock, &dir, &account, "pico-8", &rom, 0, false), Err(Miss::Unhashable));
        // Unknown game: kept as such for a week.
        let unknown = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":0}"#))]);
        let u = lookup(&unknown, &dir, &account, "gbc", &rom, 50, false).unwrap();
        assert_eq!((u.game_id, u.text()), (0, None));
        assert!(!wanted(Some(&u), 50 + UNKNOWN_FOR) && wanted(Some(&u), 51 + UNKNOWN_FOR));
        // Offline: nothing new, nothing written.
        assert!(matches!(lookup(&Mock::new(vec![]), &dir, &account, "nes", &rom, 0, false), Err(Miss::Unanswered(_))));
    }

    /// After a game: the numbers from the server, not the console's kept list; and a kept list older than the game's own
    /// tally (pocket-core wrote it after playing) never takes back what was just unlocked, online or off.
    #[test]
    fn a_game_that_just_ended_asks_fresh_and_an_older_list_never_wins() {
        let dir = TestDir::new("ra-lookup-fresh");
        let rom = dir.join("Game.gb");
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        let account = Account { username: "Alex".into(), token: "Tk".into(), display_name: String::new(), hardcore: false };
        // Signed in as Alex: the tallies without an account (pocket-core's `save`) are his.
        account.save(&dir).unwrap();
        let list = |n: u32| Response::ok(format!(r#"{{"Success":true,"Response":{{"1234":{{"Achievements":40,"Unlocked":{n},"UnlockedHardcore":0}}}}}}"#));
        let mock = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":1234}"#)), ("allprogress", list(12))]);
        assert_eq!(lookup(&mock, &dir, &account, "gb", &rom, 1000, false).unwrap().unlocked, 12);
        let lists = |m: &Mock| m.asked.lock().unwrap().iter().filter(|r| r.post_data.as_deref().is_some_and(|p| p.starts_with("r=allprogress"))).count();
        // Within the hour the kept list answers; a game that just ended asks the server.
        let later = Mock::new(vec![("allprogress", list(15))]);
        assert_eq!(lookup(&later, &dir, &account, "gb", &rom, 1100, false).unwrap().unlocked, 12);
        assert_eq!(lists(&later), 0);
        assert_eq!(lookup(&later, &dir, &account, "gb", &rom, 1200, true).unwrap().unlocked, 15);
        assert_eq!(lists(&later), 1);
        // pocket-core keeps 20 after playing; the console's list (kept at 1200, 15) is older: asked again, never used.
        Summary { game_id: 1234, hash: Summary::load(&dir, "gb", &rom).unwrap().hash, total: 40, unlocked: 20, updated: 1300, ..Default::default() }.save(&dir, "gb", &rom);
        let offline = Mock::new(vec![]);
        assert!(matches!(lookup(&offline, &dir, &account, "gb", &rom, 1400, false), Err(Miss::Unanswered(_))), "offline: nothing written");
        assert_eq!(Summary::load(&dir, "gb", &rom).unwrap().unlocked, 20, "the game's own tally stays");
    }

    /// Why a lookup brought nothing decides whether it is asked again: a disc image without a hash is the same the next
    /// time (and nothing is asked of the server), a server that didn't answer or a file that isn't there may be back.
    #[test]
    fn a_lookup_says_whether_the_file_or_the_moment_was_the_reason() {
        let dir = TestDir::new("ra-lookup-miss");
        let account = Account { username: "Alex".into(), token: "Tk".into(), ..Default::default() };
        let disc = dir.join("Disc.chd");
        std::fs::write(&disc, b"not a disc image").unwrap();
        let server = Mock::new(vec![]);
        assert_eq!(lookup(&server, &dir, &account, "ps2", &disc, 1000, false), Err(Miss::Unhashable));
        assert_eq!(lookup_game_set(&server, &dir, &account, "ps2", &disc, 1000, false), Err(Miss::Unhashable));
        assert!(server.asked.lock().unwrap().is_empty(), "no hash: nothing goes out");
        let gone = dir.join("Gone.gb");
        assert!(matches!(lookup(&server, &dir, &account, "gb", &gone, 1000, false), Err(Miss::Unanswered(_))), "its card is out");
        let rom = dir.join("Game.gb");
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        assert!(matches!(lookup(&server, &dir, &account, "gb", &rom, 1000, false), Err(Miss::Unanswered(_))), "no answer");
        assert!(matches!(lookup_game_set(&server, &dir, &account, "gb", &rom, 1000, false), Err(Miss::Unanswered(_))), "no answer");
    }

    #[test]
    fn full_game_set_is_cached_atomically_works_offline_and_merges_pending_unlocks() {
        let dir = TestDir::new("ra-lookup-set");
        let rom = dir.join("Lantern.gb");
        std::fs::write(&rom, vec![11u8; 4096]).unwrap();
        let account = Account {
            username: "Alex".into(),
            token: "Tk".into(),
            display_name: String::new(),
            hardcore: false,
        };
        account.save(&dir).unwrap();
        let sets_json = r#"{
            "Success": true,
            "GameId": 777,
            "Title": "Lantern Quest",
            "ConsoleId": 4,
            "ImageIconUrl": "https://media.retroachievements.org/Images/1.png",
            "Sets": [{
                "AchievementSetId": 1,
                "GameId": 777,
                "Title": "Lantern Quest",
                "Type": "core",
                "ImageIconUrl": "https://media.retroachievements.org/Images/1.png",
                "Achievements": [
                    {"ID": 1, "Title": "Start", "Description": "Begin the journey.", "Points": 5, "Author": "Dev", "BadgeName": "b1", "Flags": 3, "MemAddr": "0=1", "Created": 1700000000, "Modified": 1700000000},
                    {"ID": 2, "Title": "Midway", "Description": "Reach the bridge.", "Points": 10, "Author": "Dev", "BadgeName": "b2", "Flags": 3, "MemAddr": "1=1", "Created": 1700000000, "Modified": 1700000000},
                    {"ID": 3, "Title": "Finale", "Description": "Finish the game.", "Points": 25, "Author": "Dev", "BadgeName": "b3", "Flags": 3, "MemAddr": "2=1", "Created": 1700000000, "Modified": 1700000000}
                ],
                "Leaderboards": []
            }]
        }"#;
        // Transport that distinguishes h=0 (softcore) vs h=1 (hardcore) on r=unlocks.
        struct SplitMock {
            sets: String,
            asked: std::sync::Mutex<Vec<String>>,
        }
        impl Transport for SplitMock {
            fn call(&self, req: &crate::achievements::http::Request) -> Response {
                let post = req.post_data.clone().unwrap_or_default();
                self.asked.lock().unwrap().push(post.clone());
                if post.starts_with("r=gameid&") {
                    Response::ok(r#"{"Success":true,"GameID":777}"#)
                } else if post.starts_with("r=achievementsets&") {
                    Response::ok(self.sets.clone())
                } else if post.starts_with("r=unlocks&") && post.contains("&h=1") {
                    Response::ok(r#"{"Success":true,"UserUnlocks":[1]}"#)
                } else if post.starts_with("r=unlocks&") {
                    Response::ok(r#"{"Success":true,"UserUnlocks":[1,2]}"#)
                } else {
                    Response::unreachable()
                }
            }
        }
        let mock = SplitMock { sets: sets_json.into(), asked: std::sync::Mutex::new(Vec::new()) };
        let set = lookup_game_set(&mock, &dir, &account, "gb", &rom, 2000, false).unwrap();
        assert_eq!(set.game_id, 777);
        assert_eq!(set.total(), 3);
        assert_eq!(set.unlocked_count(), 2);
        assert_eq!(set.hardcore_count(), 1);
        assert_eq!(set.total_points(), 40);
        assert_eq!(set.earned_points(), 15);
        assert!(set.achievements[0].hardcore && set.achievements[0].unlocked);
        assert!(!set.achievements[1].hardcore && set.achievements[1].unlocked);
        assert!(!set.achievements[2].is_unlocked());
        // Summary stays synced with GameSet.
        let sum = Summary::load(&dir, "gb", &rom).unwrap();
        assert_eq!((sum.game_id, sum.unlocked, sum.total), (777, 2, 3));

        // Offline read within FRESH_FOR uses the cached file with zero network requests.
        let offline = Mock::new(vec![]);
        let cached = lookup_game_set(&offline, &dir, &account, "gb", &rom, 2100, false).unwrap();
        assert_eq!(cached.achievements.len(), 3);
        assert!(offline.asked.lock().unwrap().is_empty());

        // Pending offline unlock merges immediately on load_for_view without clobbering the file.
        let mut pending = Pending::load(&dir, &account.username);
        pending.add(3, &cached.hash, 2150, true);
        pending.save(&dir);
        let with_pending = GameSet::load_for_view(&dir, "gb", &rom, Some(&account.username)).unwrap();
        assert_eq!(with_pending.unlocked_count(), 3);
        assert_eq!(with_pending.hardcore_count(), 2);
        assert!(with_pending.mastered());

        // Refresh attempt when offline fails without destroying the cached GameSet.
        assert!(lookup_game_set(&offline, &dir, &account, "gb", &rom, 2000 + FRESH_FOR + 10, false).is_err());
        assert_eq!(GameSet::load(&dir, "gb", &rom).unwrap().total(), 3);

        // Unknown game (game_id 0) caches an empty set for UNKNOWN_FOR.
        let unknown_rom = dir.join("Homebrew.gb");
        std::fs::write(&unknown_rom, vec![99u8; 4096]).unwrap();
        let none_mock = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":0}"#))]);
        let empty = lookup_game_set(&none_mock, &dir, &account, "gb", &unknown_rom, 3000, false).unwrap();
        assert!(!empty.has_set());
        assert!(!set_wanted(Some(&empty), None, 3000 + UNKNOWN_FOR));
        assert!(set_wanted(Some(&empty), None, 3001 + UNKNOWN_FOR));
    }

    fn player(name: &str) -> Account {
        Account { username: name.into(), token: format!("Tk-{name}"), display_name: format!("{name} the Brave"), hardcore: false }
    }

    /// `r=achievementsets` for `game` with the achievements `ids`.
    fn sets_json(game: u32, ids: &[u32]) -> String {
        let list: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"ID":{id},"Title":"A{id}","Description":"Do it.","Points":5,"Author":"Dev","BadgeName":"b{id}","Flags":3,"MemAddr":"0=1","Created":1,"Modified":1}}"#))
            .collect();
        format!(
            r#"{{"Success":true,"GameId":{game},"Title":"Game {game}","ConsoleId":4,"ImageIconUrl":"","Sets":[{{"AchievementSetId":1,"GameId":{game},"Title":"Game {game}","Type":"core","ImageIconUrl":"","Achievements":[{}],"Leaderboards":[]}}]}}"#,
            list.join(",")
        )
    }

    /// A server that knows games by their hash (`m=` of `r=gameid`, `g=` of the others).
    struct ByHash {
        games: Vec<(String, u32, Vec<u32>, Vec<u32>)>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    impl Transport for ByHash {
        fn call(&self, req: &crate::achievements::http::Request) -> Response {
            let post = req.post_data.clone().unwrap_or_default();
            self.asked.lock().unwrap().push(post.clone());
            let param = |k: &str| super::super::offline::param(&post, k).unwrap_or_default().to_string();
            let by_hash = || self.games.iter().find(|g| g.0.eq_ignore_ascii_case(&param("m")));
            let game = || self.games.iter().find(|g| g.1 == param("g").parse().unwrap_or(0)).or_else(by_hash);
            match param("r").as_str() {
                "gameid" => {
                    let id = by_hash().map_or(0, |g| g.1);
                    Response::ok(format!(r#"{{"Success":true,"GameID":{id}}}"#))
                }
                "achievementsets" => game().map_or_else(Response::unreachable, |g| Response::ok(sets_json(g.1, &g.2))),
                "unlocks" => game().map_or_else(Response::unreachable, |g| {
                    Response::ok(format!(r#"{{"Success":true,"UserUnlocks":{:?}}}"#, g.3))
                }),
                _ => Response::unreachable(),
            }
        }
    }

    fn gb_hash(rom: &Path) -> String {
        super::super::hash_rom_with_patches(consoles::console_id("gb").unwrap(), rom, &[]).unwrap()
    }

    /// A ROM replaced (or a translation patched in) since it was identified: once the game ends (`fresh`), the file is
    /// hashed again and the game identified anew, for its card's numbers and for its list. Before, the kept hash and id won
    /// even then, and the card kept showing the old game's numbers.
    #[test]
    fn a_rom_replaced_since_is_identified_again_after_it_ends() {
        let dir = TestDir::new("ra-lookup-replaced");
        let rom = dir.join("Game.gb");
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        let old = gb_hash(&rom);
        std::fs::write(&rom, vec![8u8; 4096]).unwrap();
        let new = gb_hash(&rom);
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        let account = player("Alex");
        let server = ByHash { games: vec![(old.clone(), 1234, vec![1, 2], vec![1]), (new.clone(), 5678, vec![5, 6, 7], vec![])], asked: Default::default() };
        let progress = |id: u32, n: u32| Response::ok(format!(r#"{{"Success":true,"Response":{{"{id}":{{"Achievements":10,"Unlocked":{n},"UnlockedHardcore":0}}}}}}"#));
        let first = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":1234}"#)), ("allprogress", progress(1234, 4))]);
        assert_eq!(lookup(&first, &dir, &account, "gb", &rom, 1000, false).map(|s| (s.game_id, s.unlocked)), Ok((1234, 4)));
        assert_eq!(lookup_game_set(&server, &dir, &account, "gb", &rom, 1000, false).unwrap().game_id, 1234);

        // The player drops in another ROM under the same name and plays it.
        std::fs::write(&rom, vec![8u8; 4096]).unwrap();
        let after = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":5678}"#)), ("allprogress", progress(5678, 3))]);
        let s = lookup(&after, &dir, &account, "gb", &rom, 1100, true).unwrap();
        assert_eq!((s.game_id, s.unlocked, s.hash.as_str()), (5678, 3, new.as_str()), "the game played now, not the kept one");
        let set = lookup_game_set(&server, &dir, &account, "gb", &rom, 1100, true).unwrap();
        assert_eq!((set.game_id, set.total(), set.hash.as_str()), (5678, 3, new.as_str()));
        // The same file hashed again with the same bytes: its id is reused, nothing asked twice.
        let again = Mock::new(vec![("allprogress", progress(5678, 3))]);
        assert_eq!(lookup(&again, &dir, &account, "gb", &rom, 1200, true).map(|s| s.game_id), Ok(5678));
        assert!(again.asked.lock().unwrap().iter().all(|r| !r.post_data.as_deref().unwrap_or_default().starts_with("r=gameid")));
        // A kept list of another game than the newer tally names is fetched again.
        let list_of = |game_id: u32, updated: u64| GameSet { game_id, updated, achievements: vec![Trophy::default()], ..Default::default() };
        let tally_of = |game_id: u32, updated: u64| Summary { game_id, total: 1, updated, ..Default::default() };
        assert!(set_wanted(Some(&list_of(1234, 1100)), Some(&tally_of(5678, 1150)), 1160), "a newer tally of another game");
        assert!(!set_wanted(Some(&list_of(1234, 1100)), Some(&tally_of(5678, 1050)), 1160), "an older one changes nothing");
    }

    /// Two games with one file name in two folders (a translation beside the original, two regions sorted in folders):
    /// each keeps its own list. Before, both used `sets/gb/Game.json`, and the second showed the first one's list.
    #[test]
    fn two_games_of_one_name_in_two_folders_keep_their_own_lists() {
        let dir = TestDir::new("ra-lookup-same-name");
        let (a, b) = (dir.join("roms/gb/Game.gb"), dir.join("roms/gb/Translated/Game.gb"));
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&a, vec![1u8; 4096]).unwrap();
        std::fs::write(&b, vec![2u8; 4096]).unwrap();
        let server = ByHash { games: vec![(gb_hash(&a), 100, vec![1, 2], vec![1]), (gb_hash(&b), 200, vec![3, 4, 5], vec![])], asked: Default::default() };
        let account = player("Alex");
        assert_eq!(lookup_game_set(&server, &dir, &account, "gb", &a, 1000, false).unwrap().game_id, 100);
        let second = lookup_game_set(&server, &dir, &account, "gb", &b, 1001, false).unwrap();
        assert_eq!((second.game_id, second.total(), second.unlocked_count()), (200, 3, 0), "its own list, not the first game's");
        let user = Some("Alex");
        assert_eq!(GameSet::load_for(&dir, user, "gb", &a).map(|s| s.game_id), Some(100));
        assert_eq!(GameSet::load_for(&dir, user, "gb", &b).map(|s| s.game_id), Some(200));
    }

    /// A game of a folder read through Android: its placeholder can't be hashed. It stays unidentified (no "unknown to
    /// RetroAchievements" kept, which hid its row for a week) unless a session of the game brought its hash; nothing asked.
    #[test]
    fn a_placeholder_is_never_hashed_or_kept_as_unknown() {
        let dir = TestDir::new("ra-lookup-placeholder");
        let rom = dir.join("picked/ROMs/gb/Game.gb");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"content://primary:ROMs/gb/Game.gb").unwrap();
        let server = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":0}"#))]);
        let console = consoles::console_id("gb").unwrap();
        assert!(identify_as(&server, &dir, console, &rom, None, false, true).is_err(), "not identified yet");
        assert!(identify_as(&server, &dir, console, &rom, Some(("ab".into(), 0)), true, true).is_err(), "an unknown id is no identity");
        assert!(server.asked.lock().unwrap().is_empty(), "nothing hashed, nothing asked");
        // The hash a session of the game brought counts, also after the game ended.
        assert_eq!(identify_as(&server, &dir, console, &rom, Some(("ab12".into(), 77)), true, true), Ok(("ab12".into(), 77)));
        // A file that can be hashed is hashed when asked fresh.
        assert_eq!(identify_as(&server, &dir, console, &rom, Some(("ab12".into(), 77)), true, false).map(|(_, id)| id), Ok(0));
    }

    /// Two accounts on one handheld: B never gets A's numbers, neither A's tally of the game nor A's console list kept
    /// for the hour. Before, B's card took A's tally and the hour-old list A had fetched.
    #[test]
    fn the_numbers_of_one_account_never_show_for_another() {
        let dir = TestDir::new("ra-lookup-accounts");
        let rom = dir.join("Game.gb");
        std::fs::write(&rom, vec![7u8; 4096]).unwrap();
        let (a, b) = (player("Alpha"), player("Bravo"));
        let progress = Response::ok(r#"{"Success":true,"Response":{"1234":{"Achievements":40,"Unlocked":12,"UnlockedHardcore":0}}}"#);
        let online = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":1234}"#)), ("allprogress", progress)]);
        assert_eq!(lookup(&online, &dir, &a, "gb", &rom, 1000, false).map(|s| s.unlocked), Ok(12));
        assert_eq!(Summary::load_for(&dir, Some("Bravo"), "gb", &rom), None, "A's tally is A's");
        // B within the hour, the server's list unreachable: nothing, never A's numbers.
        let no_list = Mock::new(vec![("gameid", Response::ok(r#"{"Success":true,"GameID":1234}"#))]);
        assert!(matches!(lookup(&no_list, &dir, &b, "gb", &rom, 1010, false), Err(Miss::Unanswered(_))));
        assert_eq!(Summary::load_for(&dir, Some("Bravo"), "gb", &rom), None);
        assert_eq!(Summary::load_for(&dir, Some("alpha"), "gb", &rom).map(|s| s.unlocked), Some(12), "A keeps its own, by user name in any case");
    }
}
