//! What Home's Curator row offers today (docs/CURATOR.md "Curator on Home"): the day's pick with its reason, and the
//! games waiting for you. Worked out on the index thread with every new index (`app_curator`), never while painting.
//!
//! - **The day's pick** is a Surprise me draw ([`Index::surprise`]) seeded by the day, so it stays the same all day and
//!   between starts, and changes at midnight (UTC) or when the library or the player's state changes the weights.
//! - **Waiting**: the unfinished games you haven't touched for a month ("to rediscover"); when there are none, the
//!   games never played. Counted and shown each work once (its preferred version), the most likely picks first; the
//!   day's pick is not among the covers, so no cover shows twice, but it is in the count (also when it is the only
//!   one: "1 never played"). Only the systems on the shelf count ([`Index::today_on`]): a system hidden in Settings ›
//!   Games › Systems on the shelf adds nothing to the count and is never the pick. With none hidden the count is the
//!   Lens's Played → Never; with one hidden it is smaller, as the Lens counts every game of the library.

use crate::library_meta::Status;

use super::index::Index;
use super::surprise::{Pick, Rng};

const DAY: u64 = 24 * 3600;
/// An unfinished game untouched this long is "to rediscover".
pub const REDISCOVER_AFTER: u64 = 30 * DAY;
/// Waiting games whose covers are shown.
pub const WAITING_SHOWN: usize = 3;

/// Which games are waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// Started, not finished, not played for [`REDISCOVER_AFTER`].
    Rediscover,
    /// Never played.
    NotStarted,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Today {
    /// The day's pick; `None` with no games.
    pub pick: Option<Pick>,
    /// Which games wait, how many works (the day's pick too, when it is one of them), and the first [`WAITING_SHOWN`]
    /// of the others (catalog numbers; none when the pick is the only one).
    pub waiting: Option<(Waiting, usize, Vec<usize>)>,
}

impl Index {
    /// The day's pick and the waiting games, for the player's clock (`user.now`), among every game of the catalog.
    pub fn today(&self) -> Today {
        self.today_on(&[])
    }

    /// [`Index::today`] among the games Home's shelves show: none of a system in `hidden` (Settings › Games › Systems on
    /// the shelf, read as `shelf::recent_shown` reads it). The catalog keeps those games for the Lens, but the count under
    /// the covers is never more than the shelves hold, and the day's pick is a game the player can find there. A work
    /// counts once, by its preferred version, or by another of its versions when that one's system is hidden.
    pub fn today_on(&self, hidden: &[String]) -> Today {
        let shown = |g: usize| crate::shelf::recent_shown(&self.catalog.games[g].system, hidden);
        let versions: Vec<usize> = (0..self.catalog.works.len())
            .filter_map(|w| {
                let preferred = self.preferred_game[w] as usize;
                if shown(preferred) {
                    Some(preferred)
                } else {
                    self.catalog.works[w].iter().map(|&g| g as usize).find(|&g| shown(g))
                }
            })
            .collect();
        let day = self.user.now / DAY;
        let mut rng = Rng::new(day.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x0074_6f64_6179);
        let pick = self.surprise_among(&mut rng, &[], &versions);
        let picked_work = pick.as_ref().map(|p| self.catalog.work_of[p.game]);
        let works: Vec<usize> = versions.iter().copied().filter(|&g| Some(self.catalog.work_of[g]) != picked_work).collect();
        let waiting = [Waiting::Rediscover, Waiting::NotStarted].into_iter().find_map(|kind| {
            let mut games: Vec<(usize, f64)> = works.iter().copied().filter(|&g| self.waits(g, kind)).map(|g| (g, self.surprise_weight(g))).collect();
            if games.is_empty() {
                return None;
            }
            games.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let pick_waits = pick.as_ref().is_some_and(|p| self.waits(p.game, kind));
            Some((kind, games.len() + usize::from(pick_waits), games.iter().take(WAITING_SHOWN).map(|(g, _)| *g).collect()))
        });
        // Nothing waits beside the day's pick, but the pick itself does: it alone is counted ("1 never played"), with no
        // cover of its own beside it.
        let waiting = waiting.or_else(|| {
            let p = pick.as_ref()?;
            [Waiting::Rediscover, Waiting::NotStarted].into_iter().find(|&kind| self.waits(p.game, kind)).map(|kind| (kind, 1, Vec::new()))
        });
        Today { pick, waiting }
    }

    fn waits(&self, g: usize, kind: Waiting) -> bool {
        let u = &self.user.games[g];
        let played = u.ever_played();
        match kind {
            Waiting::Rediscover => {
                let unfinished = matches!(u.status, Status::Playing | Status::Paused) || (u.status == Status::NotStarted && played);
                let long_ago = u.last_played.is_none_or(|t| self.user.now.saturating_sub(t) >= REDISCOVER_AFTER);
                unfinished && played && long_ago
            }
            Waiting::NotStarted => u.status == Status::NotStarted && !played,
        }
    }
}
