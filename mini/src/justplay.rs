//! Just Play: one press and the shelf picks a game for you. A game you played lately and the ones it showed you since
//! you last asked are passed over while there are others; the same game never comes twice in a row. The pick is the
//! same for the same seed (the tests), the seed comes from the clock on the handheld.
//!
//! The pick knows the collection: "Playing now" first, then favourites not started yet, then the open games, the
//! completed ones last (`Group`), in one pass over the shelf without a copy of it (`pick`). Settings > Just Play picks
//! "Pure chance" puts every game in one group, as before.

use std::path::{Path, PathBuf};

/// SplitMix64: small, fast and good enough for a pick.
pub fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// How many of the latest played games are passed over.
pub const NOT_THE_LAST: usize = 3;

/// Why a game suits Just Play, best first. Only what the shelf knows for sure: a "Playing now" sticker, a star, a
/// Completed stamp or sticker, a start the card remembers. A game with no record is never called "never played" (an
/// older card may simply not know).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// The "Playing now" sticker is on its case (and it is not completed).
    PlayingNow,
    /// A favourite with no start on record.
    NewFavourite,
    /// Not marked completed. `started`: the card remembers a start (a recent entry, Allium's count, a save).
    Open { started: bool },
    /// Completed (the stamp or the sticker): last.
    Completed,
    /// Pure chance (Settings > Just Play picks): every game the same.
    Chance,
}

impl Group {
    /// The rank: 0 first.
    fn rank(self) -> usize {
        match self {
            Group::PlayingNow => 0,
            Group::NewFavourite => 1,
            Group::Open { .. } | Group::Chance => 2,
            Group::Completed => 3,
        }
    }

    /// The short honest line under the pick, or None when there is nothing sure to say.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Group::PlayingNow => Some("You are playing this one now"),
            Group::NewFavourite => Some("A favourite you have not started yet"),
            Group::Open { started: true } => Some("Started, not completed yet"),
            Group::Open { started: false } => None,
            Group::Completed => Some("Completed. Time for another round?"),
            Group::Chance => Some("Picked by pure chance"),
        }
    }
}

/// How much a game is passed over: fresh games first, then ones shown already, then any but the one on screen.
const TIERS: usize = 3;
const GROUPS: usize = 4;

/// The pick: an index the caller handed in (64 bits on every target: the shelf packs system and game into it) and the
/// group it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub index: u64,
    pub group: Group,
}

/// One pass over the visible games (`games`: the caller's index, the path, the group), never a copy of the library:
/// per tier (fresh, not shown yet, any but the last shown) and group one reservoir sample and a counter, so the memory
/// stays the same for 10 or 10,000 games. The fresh tier wins over the others, then the best group in it. `recent`:
/// the played games, latest first (the first [`NOT_THE_LAST`] wait); `shown`: what Just Play showed since it was last
/// asked from Home (the last one is on screen). Every game of the winning group and tier can come (uniform).
pub fn pick<'a, I>(games: I, recent: &[PathBuf], shown: &[PathBuf], seed: &mut u64) -> Option<Pick>
where
    I: IntoIterator<Item = (u64, &'a Path, Group)>,
{
    let last = shown.last();
    let mut seen = [[0u64; GROUPS]; TIERS];
    let mut chosen: [[Option<(u64, Group)>; GROUPS]; TIERS] = [[None; GROUPS]; TIERS];
    let mut only: Option<(u64, Group)> = None;
    for (index, path, group) in games {
        only.get_or_insert((index, group));
        let g = group.rank();
        let was_shown = shown.iter().any(|s| s == path);
        let played_lately = recent.iter().take(NOT_THE_LAST).any(|r| r == path);
        let tiers = [!was_shown && !played_lately, !was_shown, last.is_none_or(|l| l != path)];
        for (t, &member) in tiers.iter().enumerate() {
            if !member {
                continue;
            }
            seen[t][g] += 1;
            // Reservoir sampling: the n-th member replaces the kept one with chance 1/n.
            if next(seed) % seen[t][g] == 0 {
                chosen[t][g] = Some((index, group));
            }
        }
    }
    for row in &chosen {
        if let Some((index, group)) = row.iter().flatten().next() {
            return Some(Pick { index: *index, group: *group });
        }
    }
    // One game only (it is the one on screen): that one again.
    only.map(|(index, group)| Pick { index, group })
}

/// A seed from the clock (the handheld): a new pick every time the app starts.
pub fn clock_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) ^ u64::from(std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn games(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(format!("/Roms/GBA/{i}.gba"))).collect()
    }

    /// The games with one group for all, as the shelf hands them in.
    fn all(g: &[PathBuf], group: Group) -> impl Iterator<Item = (u64, &Path, Group)> {
        g.iter().enumerate().map(move |(i, p)| (i as u64, p.as_path(), group))
    }

    fn at(g: &[PathBuf], recent: &[PathBuf], shown: &[PathBuf], seed: &mut u64) -> Option<usize> {
        pick(all(g, Group::Chance), recent, shown, seed).map(|p| p.index as usize)
    }

    #[test]
    fn the_same_seed_picks_the_same_game_and_every_game_can_come() {
        let g = games(12);
        let (mut a, mut b) = (42u64, 42u64);
        assert_eq!(at(&g, &[], &[], &mut a), at(&g, &[], &[], &mut b));
        let mut seen = std::collections::HashSet::new();
        let mut s = 7u64;
        for _ in 0..400 {
            seen.insert(at(&g, &[], &[], &mut s).unwrap());
        }
        assert_eq!(seen.len(), 12);
        assert_eq!(at(&[], &[], &[], &mut s), None, "an empty card picks nothing");
    }

    #[test]
    fn games_played_lately_and_shown_already_wait_while_there_are_others() {
        let g = games(6);
        let recent = vec![g[0].clone(), g[1].clone(), g[2].clone(), g[3].clone()];
        let mut shown = Vec::new();
        let mut s = 1u64;
        // The three played last never come while 3, 4 and 5 are there; each shown game waits until all were shown.
        for _ in 0..3 {
            let i = at(&g, &recent, &shown, &mut s).unwrap();
            assert!(i >= 3, "picked {i}");
            assert!(!shown.contains(&g[i]));
            shown.push(g[i].clone());
        }
        // All fresh ones shown: the played ones come too, never the one on screen twice in a row.
        for _ in 0..50 {
            let i = at(&g, &recent, &shown, &mut s).unwrap();
            assert_ne!(Some(&g[i]), shown.last());
            shown.push(g[i].clone());
        }
        // One game only: that one, again and again.
        let one = games(1);
        assert_eq!(at(&one, &one, &one, &mut s), Some(0));
    }

    /// Playing now first, then favourites not started, then open games, completed ones last; each step only while the
    /// better ones are all shown or played lately.
    #[test]
    fn the_pick_goes_playing_now_then_new_favourites_then_open_then_completed() {
        let g = games(8);
        let groups = [
            Group::Completed,
            Group::Open { started: false },
            Group::NewFavourite,
            Group::PlayingNow,
            Group::Open { started: true },
            Group::Completed,
            Group::NewFavourite,
            Group::PlayingNow,
        ];
        let list = || g.iter().enumerate().map(|(i, p)| (i as u64, p.as_path(), groups[i]));
        let mut shown: Vec<PathBuf> = Vec::new();
        let mut order = Vec::new();
        let mut s = 99u64;
        for _ in 0..8 {
            let p = pick(list(), &[], &shown, &mut s).unwrap();
            assert_eq!(p.group, groups[p.index as usize]);
            order.push(p.group.rank());
            shown.push(g[p.index as usize].clone());
        }
        assert_eq!(order, [0, 0, 1, 1, 2, 2, 3, 3], "best group first while it has fresh games");
        // A game of a better group played lately waits for the fresh ones of the worse groups.
        let recent = vec![g[3].clone(), g[7].clone()];
        let p = pick(list(), &recent, &[], &mut s).unwrap();
        assert_eq!(p.group, Group::NewFavourite);
        // The reasons say only what is sure.
        assert_eq!(Group::Open { started: false }.reason(), None);
        assert!(Group::PlayingNow.reason().is_some() && Group::Completed.reason().is_some());
    }

    /// A card with only completed games still plays (they come, with their own line), every one of them can come under a
    /// fixed seed sequence, and a single game is always that game.
    #[test]
    fn only_completed_games_and_a_single_game_still_pick_and_every_game_stays_reachable() {
        let g = games(5);
        let mut s = 3u64;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let p = pick(all(&g, Group::Completed), &[], &[], &mut s).unwrap();
            assert_eq!(p.group, Group::Completed);
            seen.insert(p.index);
        }
        assert_eq!(seen.len(), 5, "every completed game can come");
        let one = games(1);
        for shown in [vec![], one.clone()] {
            let p = pick(all(&one, Group::Completed), &one, &shown, &mut s).unwrap();
            assert_eq!(p.index, 0);
        }
    }

    /// The memory of a pick does not grow with the card: 10,000 games go through as an iterator, each counted once,
    /// nothing kept but the twelve samples (the function holds fixed-size arrays only, so this checks the outcome).
    #[test]
    fn ten_thousand_games_pick_in_one_pass_from_the_right_group() {
        let g = games(10_000);
        let mut visits = 0usize;
        let list = g.iter().enumerate().map(|(i, p)| {
            visits += 1;
            (i as u64, p.as_path(), if i == 9_876 { Group::PlayingNow } else { Group::Open { started: false } })
        });
        let p = pick(list, &[], &[], &mut 5u64).unwrap();
        assert_eq!(visits, 10_000, "one pass");
        assert_eq!((p.index, p.group), (9_876, Group::PlayingNow));
    }
}
