//! What the player says about their games: a play status (Not started, Playing, Paused, Completed,
//! Dropped) and one short note per game, plus the number of sessions, which lets the game card suggest
//! "Playing" after the second one. One JSON file in the data directory, `library.json`, written with
//! `fsutil::write_json` (atomic, with a `.bak` of the last good copy). Games are keyed by their path,
//! like favourites.
//!
//! Curator (docs/CURATOR.md) keeps its per-game data here too: the player's stickers (a list with names and order,
//! and the sticker ids of each game) and the preferred version of a game owned on several systems. Version 2 of the
//! file adds them; a version 1 file reads as it is, and an older pocket-ui reading a version 2 file skips them.
//!
//! The player's own rating of a game (1 to 5, none until they give one) sits next to the status and the note; it is
//! written only when there is one, so files without ratings look as before and older readers skip it.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A game played this long or longer counts as a session (a start that fails at once does not).
pub const MIN_SESSION_SECS: u64 = 60;
/// Sessions after which an unplayed game is suggested as Playing.
pub const SUGGEST_AFTER: u32 = 2;
/// Characters a note may have: one line on the card.
pub const NOTE_MAX: usize = 80;
/// The highest rating; 0 is "not rated".
pub const RATING_MAX: u8 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    NotStarted,
    Playing,
    Paused,
    Completed,
    Dropped,
}

impl Status {
    pub const ALL: [Status; 5] = [Status::NotStarted, Status::Playing, Status::Paused, Status::Completed, Status::Dropped];

    pub fn label(self) -> &'static str {
        match self {
            Status::NotStarted => "Not started",
            Status::Playing => "Playing now",
            Status::Paused => "Paused",
            Status::Completed => "Completed",
            Status::Dropped => "Dropped",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameMeta {
    #[serde(default)]
    pub status: Status,
    /// The player chose the status themselves (even "Not started"): nothing is suggested any more.
    #[serde(default)]
    pub status_set: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Sessions of at least [`MIN_SESSION_SECS`].
    #[serde(default)]
    pub sessions: u32,
    /// Seconds played since sessions are counted (short starts included). The recent games list may have
    /// more: time from before, which counts for the suggestion as well.
    #[serde(default)]
    pub secs: u64,
    /// "Wrong game? Choose another": the entry the player picked (or none), before the automatic match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<crate::gamedb::Choice>,
    /// Curator: the ids of the player's stickers on this game ([`Sticker::id`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stickers: Vec<u32>,
    /// The player's rating, 1 to [`RATING_MAX`]; 0 while they have given none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rating: u8,
    /// "Hide from the shelf" on the card: the game stays on the card but leaves every list (`library::without_hidden`);
    /// Settings → System → Storage → Hidden games brings it back. An older pocket-ui skips the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The stickers on the game's case ("Completed", "100 %", …, `case_stickers`), shown on the Shelf, the Cabinet
    /// and the game box. An older pocket-ui skips the field.
    #[serde(default, skip_serializing_if = "crate::case_stickers::CaseStickers::is_empty")]
    pub case: crate::case_stickers::CaseStickers,
    /// The shop's film was torn off this game's case at its first start (`shrink_wrap`): it stays unwrapped, whatever
    /// else is known of its play. An older pocket-ui skips the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unwrapped: bool,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// A label the player made ("Couch co-op", "Before bed"). The list's order is the order they are shown in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sticker {
    pub id: u32,
    pub name: String,
    /// Shown as a row on Home.
    #[serde(default)]
    pub pinned: bool,
}

/// Characters a sticker's name may have.
pub const STICKER_MAX: usize = 32;

/// The version written now; 1 had no stickers and preferred versions.
const VERSION: u32 = 2;

#[derive(Default, Serialize, Deserialize)]
struct File {
    version: u32,
    games: BTreeMap<String, GameMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stickers: Vec<Sticker>,
    /// Curator's Versions: work key (gamedb QID) -> the path of the version the player prefers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    preferred: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
pub struct LibraryMeta {
    file: PathBuf,
    games: BTreeMap<String, GameMeta>,
    stickers: Vec<Sticker>,
    preferred: BTreeMap<String, String>,
    /// In-memory artwork revision. A fresh load gets a fresh token too, even if the previous instance had edits.
    case_generation: u64,
    /// How the file was read, and what its first save has to keep.
    guard: crate::list_guard::Guard,
}

/// What a migration takes from another card's `library.json` ([`LibraryMeta::read_foreign`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Foreign {
    pub games: Vec<(PathBuf, GameMeta)>,
    /// The stickers the games' ids mean.
    pub stickers: Vec<Sticker>,
    /// Work key -> path, as [`LibraryMeta::preferred`].
    pub preferred: BTreeMap<String, String>,
}

impl Foreign {
    /// Whether it adds nothing. Stickers alone, on no game, are nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many games and preferred versions it has something for.
    pub fn len(&self) -> usize {
        self.games.len() + self.preferred.len()
    }

    /// The part of it that would change `own` ([`LibraryMeta::add_foreign`]).
    pub fn new_to(mut self, own: &LibraryMeta) -> Foreign {
        let (games, preferred) = own.clone().take_in(&self);
        self.games = games.into_iter().map(|i| self.games[i].clone()).collect();
        self.preferred.retain(|work, _| preferred.contains(work));
        self
    }
}

fn next_case_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Whether an entry of `preferred` is one: a work's key (gamedb's QID, `Q761815`) and the path of a game's file.
fn is_preferred(work: &str, path: &str) -> bool {
    let qid = work.strip_prefix('Q').is_some_and(|n| (1..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
    qid && path.starts_with('/') && path.len() <= 4096 && !path.contains("//") && !path.contains('@') && !path.contains(char::is_control)
}

impl LibraryMeta {
    /// A `library.json` as this version would write it: every field it knows, none it doesn't (`migration_data::clean`).
    pub fn known_json(raw: &serde_json::Value) -> Result<serde_json::Value, serde_json::Error> {
        let mut file = File::deserialize(raw)?;
        file.preferred.retain(|work, path| is_preferred(work, path));
        // A game's key is its file's path; anything else in its place is no game.
        file.games.retain(|path, _| path.contains('/'));
        serde_json::to_value(file)
    }

    /// The parts of another card's `library.json` a migration takes over; None when it is no such file. An entry that can't
    /// be read whole (a value of another version) still gives its rating and whether the game is hidden.
    pub fn read_foreign(text: &str) -> Option<Foreign> {
        let raw: serde_json::Value = serde_json::from_str(text).ok()?;
        let games = raw.get("games").and_then(|v| v.as_object()).or_else(|| raw.as_object())?;
        let games = games.iter().filter(|(_, v)| v.is_object()).map(|(path, v)| {
            let meta = GameMeta::deserialize(v).unwrap_or_else(|_| GameMeta {
                rating: v["rating"].as_u64().and_then(|n| u8::try_from(n).ok()).unwrap_or(0),
                hidden: v["hidden"].as_bool().unwrap_or(false),
                ..Default::default()
            });
            (PathBuf::from(path), meta)
        });
        let games = games.collect();
        let part = |key: &str| raw.get(key).cloned().unwrap_or_default();
        let mut preferred: BTreeMap<String, String> = serde_json::from_value(part("preferred")).unwrap_or_default();
        preferred.retain(|work, path| is_preferred(work, path));
        Some(Foreign { games, stickers: serde_json::from_value(part("stickers")).unwrap_or_default(), preferred })
    }

    /// Adds what another card's library knew (its games already at their paths here), in memory: only what is still open here
    /// is filled in, so the player's own words stay, and doing it twice changes nothing more. A sticker is the one of the
    /// same name. Returns how many games and preferred versions changed.
    pub fn add_foreign(&mut self, from: &Foreign) -> usize {
        let (games, preferred) = self.take_in(from);
        games.len() + preferred.len()
    }

    /// [`Self::add_foreign`]: which of `from.games` changed something, and the works that got a preferred version.
    fn take_in(&mut self, from: &Foreign) -> (Vec<usize>, Vec<String>) {
        let (mut games, mut preferred) = (Vec::new(), Vec::new());
        let mut ids: BTreeMap<u32, u32> = BTreeMap::new();
        for (i, (path, meta)) in from.games.iter().enumerate() {
            let mut meta = meta.clone();
            meta.stickers = meta.stickers.iter().filter_map(|id| self.sticker_here(*id, from, &mut ids)).collect();
            let before = self.get(path);
            let mut after = before.clone();
            // The larger of the two totals: they may count the same play.
            let (sessions, secs) = (before.sessions.max(meta.sessions), before.secs.max(meta.secs));
            merge_meta(&mut after, meta);
            (after.sessions, after.secs) = (sessions, secs);
            after.rating = after.rating.min(RATING_MAX);
            if after != before {
                self.games.insert(key(path), after);
                games.push(i);
            }
        }
        for (work, path) in &from.preferred {
            if !self.preferred.contains_key(work) {
                self.preferred.insert(work.clone(), path.clone());
                preferred.push(work.clone());
            }
        }
        if !games.is_empty() || !preferred.is_empty() {
            self.case_generation = next_case_generation();
        }
        (games, preferred)
    }

    /// This library as another one takes it over ([`Self::add_foreign`]).
    pub fn as_foreign(&self) -> Foreign {
        let games = self.games.iter().map(|(path, meta)| (PathBuf::from(path), meta.clone())).collect();
        Foreign { games, stickers: self.stickers.clone(), preferred: self.preferred.clone() }
    }

    /// This library's id of the sticker `id` of `from`, made when no sticker here has its name. None: `from` has no such one.
    fn sticker_here(&mut self, id: u32, from: &Foreign, ids: &mut BTreeMap<u32, u32>) -> Option<u32> {
        if let Some(here) = ids.get(&id) {
            return Some(*here);
        }
        let theirs = from.stickers.iter().find(|s| s.id == id)?;
        let name = clean_name(&theirs.name);
        let here = match self.stickers.iter().find(|s| s.name.eq_ignore_ascii_case(&name)) {
            Some(s) => s.id,
            None => {
                let new = self.stickers.iter().map(|s| s.id + 1).max().unwrap_or(1);
                self.stickers.push(Sticker { id: new, name, pinned: theirs.pinned });
                new
            }
        };
        ids.insert(id, here);
        Some(here)
    }

    pub fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("library.json");
        let (f, guard) = crate::list_guard::read::<File>(&file);
        Self { file, guard, ..Self::of(f.unwrap_or_default()) }
    }

    fn of(f: File) -> Self {
        Self { games: f.games, stickers: f.stickers, preferred: f.preferred, case_generation: next_case_generation(), ..Self::default() }
    }

    /// The library of a `library.json` that was read elsewhere, in memory only (`library_sync`); None when it is none.
    pub fn of_json(json: &serde_json::Value) -> Option<Self> {
        File::deserialize(json).ok().map(Self::of)
    }

    /// Takes back every change since `before` was cloned from this library (a batch the card refused).
    pub fn put_back(&mut self, before: Self) {
        *self = Self { case_generation: next_case_generation(), ..before };
    }

    /// How `library.json` was read by [`load`](Self::load).
    pub fn reading(&self) -> crate::list_guard::Reading {
        self.guard.reading()
    }

    /// What is known about the game (all defaults for a game never touched).
    pub fn get(&self, path: &Path) -> GameMeta {
        self.games.get(&key(path)).cloned().unwrap_or_default()
    }

    pub fn status(&self, path: &Path) -> Status {
        self.get(path).status
    }

    /// Sets the status the player chose and saves.
    pub fn set_status(&mut self, path: &Path, status: Status) -> io::Result<()> {
        self.edit(path, |g| {
            g.status = status;
            g.status_set = true;
        })
    }

    /// Sets the rating (0 takes it away; more than [`RATING_MAX`] counts as the most) and saves.
    pub fn set_rating(&mut self, path: &Path, rating: u8) -> io::Result<()> {
        self.edit(path, |g| g.rating = rating.min(RATING_MAX))
    }

    /// Gives the games in `ratings` (path, 1 to [`RATING_MAX`]) that have no rating of the player's own that rating, with
    /// one save: the import of EmulationStation's stars (`gamelist_page`). Returns how many were given one; a game the
    /// player rated keeps their rating, and nothing is written when there is nothing to give.
    pub fn set_ratings_if_none(&mut self, ratings: &[(PathBuf, u8)]) -> io::Result<usize> {
        let open: Vec<_> = ratings.iter().filter(|(path, n)| *n > 0 && self.games.get(&key(path)).is_none_or(|g| g.rating == 0)).collect();
        if open.is_empty() {
            return Ok(0);
        }
        self.edit_all(|m| {
            let mut given = 0;
            for (path, stars) in open {
                let g = m.games.entry(key(path)).or_default();
                if g.rating == 0 {
                    g.rating = (*stars).min(RATING_MAX);
                    given += 1;
                }
            }
            given
        })
    }

    /// Sets the note (trimmed, at most [`NOTE_MAX`] characters; empty removes it) and saves.
    pub fn set_note(&mut self, path: &Path, note: &str) -> io::Result<()> {
        let note: String = note.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NOTE_MAX).collect();
        self.edit(path, |g| g.note = note.trim_end().to_string())
    }

    /// `change` on one game's entry, then a save. A failed one puts the entry back: what the player was told is not saved must
    /// not go to the card with a later change.
    fn edit(&mut self, path: &Path, change: impl FnOnce(&mut GameMeta)) -> io::Result<()> {
        let k = key(path);
        let before = self.games.get(&k).cloned();
        change(self.games.entry(k.clone()).or_default());
        let saved = self.save();
        if saved.is_err() {
            self.put_entry(k, before);
        }
        saved
    }

    /// The game's entry as it was `before` (none: there was none).
    fn put_entry(&mut self, k: String, before: Option<GameMeta>) {
        match before {
            Some(g) => self.games.insert(k, g),
            None => self.games.remove(&k),
        };
    }

    /// [`edit`](Self::edit) for a change to more than one game's entry (the stickers, the preferred versions).
    fn edit_all<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> io::Result<T> {
        let before = self.clone();
        let out = change(self);
        match self.save() {
            Ok(()) => Ok(out),
            Err(e) => {
                self.put_back(before);
                Err(e)
            }
        }
    }

    /// A game ended after `secs`: adds the time, counts a session when it was long enough, and saves.
    pub fn record_session(&mut self, path: &Path, secs: u64) {
        if self.note_session(path, secs) {
            self.save_sessions();
        }
    }

    /// `record_session` without the save, which syncs to the card (`save_sessions` follows); false when there was
    /// nothing to count.
    pub fn note_session(&mut self, path: &Path, secs: u64) -> bool {
        if secs == 0 {
            return false;
        }
        let g = self.games.entry(key(path)).or_default();
        g.secs = g.secs.saturating_add(secs);
        if secs >= MIN_SESSION_SECS {
            g.sessions = g.sessions.saturating_add(1);
        }
        true
    }

    /// Writes what `note_session` counted.
    pub fn save_sessions(&self) {
        if let Err(e) = self.save() {
            eprintln!("library: sessions not saved: {e}");
        }
    }

    /// "Playing", when the game was played twice without the player saying anything about it, or was
    /// played before sessions were counted: `recorded_secs` is its time in the recent games list, and what
    /// is more than this file counted is time from before (a game played with an older pocket-ui).
    /// Only a suggestion: the status stays what it was until the player picks one.
    pub fn suggestion(&self, path: &Path, recorded_secs: u64) -> Option<Status> {
        let g = self.get(path);
        let earlier = recorded_secs.saturating_sub(g.secs);
        let played = g.sessions >= SUGGEST_AFTER || earlier >= MIN_SESSION_SECS;
        (!g.status_set && g.status == Status::NotStarted && played).then_some(Status::Playing)
    }

    /// Keeps the player's pick for the game (`None`: back to the automatic match) and saves.
    pub fn set_choice(&mut self, path: &Path, choice: Option<crate::gamedb::Choice>) -> io::Result<()> {
        self.edit(path, |g| g.choice = choice)
    }

    /// Whether the player hid the game from the shelf (a look-up, nothing cloned: asked for every recent game).
    pub fn is_hidden(&self, path: &Path) -> bool {
        self.games.get(&key(path)).is_some_and(|g| g.hidden)
    }

    /// The games the player hid from the shelf (some may no longer be on the card).
    pub fn hidden_games(&self) -> impl Iterator<Item = &Path> {
        self.games.iter().filter(|(_, g)| g.hidden).map(|(path, _)| Path::new(path.as_str()))
    }

    /// Hides the game from every list, or shows it again, and saves.
    pub fn set_hidden(&mut self, path: &Path, hidden: bool) -> io::Result<()> {
        self.edit(path, |g| g.hidden = hidden)
    }

    /// Several games at once (picked on the shelf, `app_pick`): each gets `status` as the player chose it, with one save.
    /// When the card refuses the write, every game keeps what it had before.
    pub fn set_status_many(&mut self, paths: &[PathBuf], status: Status) -> io::Result<()> {
        self.batch(paths, |g| {
            g.status = status;
            g.status_set = true;
        })
    }

    /// Several games hidden from every list at once, with one save; nothing changes when the card refuses the write.
    pub fn set_hidden_many(&mut self, paths: &[PathBuf]) -> io::Result<()> {
        self.batch(paths, |g| g.hidden = true)
    }

    /// The sticker `id` on each of `paths` that does not have it yet (none is taken off), with one save; returns how many
    /// got it. Nothing changes when the card refuses the write.
    pub fn add_sticker_many(&mut self, paths: &[PathBuf], id: u32) -> io::Result<usize> {
        let mut added = 0;
        self.batch(paths, |g| {
            if !g.stickers.contains(&id) {
                g.stickers.push(id);
                added += 1;
            }
        })?;
        Ok(added)
    }

    /// `change` on the entry of each game in `paths`, then one save; a failed save puts every entry back as it was.
    fn batch(&mut self, paths: &[PathBuf], mut change: impl FnMut(&mut GameMeta)) -> io::Result<()> {
        let before: Vec<(String, Option<GameMeta>)> = paths.iter().map(|p| (key(p), self.games.get(&key(p)).cloned())).collect();
        for (k, _) in &before {
            change(self.games.entry(k.clone()).or_default());
        }
        self.case_generation = next_case_generation();
        let saved = self.save();
        if saved.is_err() {
            for (k, old) in before {
                self.put_entry(k, old);
            }
        }
        saved
    }

    /// The hidden games' paths, sorted.
    pub fn hidden(&self) -> Vec<PathBuf> {
        self.games.iter().filter(|(_, g)| g.hidden).map(|(k, _)| PathBuf::from(k)).collect()
    }

    /// Every game the file knows something about, for Curator's index (built on its own thread).
    pub fn games(&self) -> BTreeMap<String, GameMeta> {
        self.games.clone()
    }

    /// The milestones the decorations on the shelves show (`room_deco`): read in place, nothing copied.
    pub fn earned(&self) -> crate::room_deco::Earned {
        crate::room_deco::earned(self.games.iter().map(|(k, g)| (k.as_str(), g)))
    }

    /// The games with time or sessions counted: (path, seconds, sessions). Only those are copied (Play history's
    /// one migration, `play_log::Seed`).
    pub fn played(&self) -> Vec<(String, u64, u32)> {
        self.games.iter().filter(|(_, g)| g.secs > 0 || g.sessions > 0).map(|(k, g)| (k.clone(), g.secs, g.sessions)).collect()
    }

    /// The player's stickers, in their order.
    pub fn stickers(&self) -> &[Sticker] {
        &self.stickers
    }

    /// Makes a sticker (name trimmed to [`STICKER_MAX`]; an existing name is that sticker) and saves; returns its id. Here and in
    /// the other changes to the stickers: when the card refuses the write, everything is as it was before.
    pub fn add_sticker(&mut self, name: &str) -> io::Result<u32> {
        let name = clean_name(name);
        if let Some(s) = self.stickers.iter().find(|s| s.name.eq_ignore_ascii_case(&name)) {
            return Ok(s.id);
        }
        let id = self.stickers.iter().map(|s| s.id + 1).max().unwrap_or(1);
        self.edit_all(|m| {
            m.stickers.push(Sticker { id, name, pinned: false });
            id
        })
    }

    pub fn rename_sticker(&mut self, id: u32, name: &str) -> io::Result<()> {
        let name = clean_name(name);
        self.edit_all(|m| {
            if let Some(s) = m.stickers.iter_mut().find(|s| s.id == id) {
                s.name = name;
            }
        })
    }

    pub fn set_sticker_pinned(&mut self, id: u32, pinned: bool) -> io::Result<()> {
        self.edit_all(|m| {
            if let Some(s) = m.stickers.iter_mut().find(|s| s.id == id) {
                s.pinned = pinned;
            }
        })
    }

    /// Deletes a sticker and takes it off every game.
    pub fn delete_sticker(&mut self, id: u32) -> io::Result<()> {
        self.edit_all(|m| {
            m.stickers.retain(|s| s.id != id);
            for g in m.games.values_mut() {
                g.stickers.retain(|s| *s != id);
            }
        })
    }

    /// Puts the sticker on the game, or takes it off; saves and returns whether it is on now.
    pub fn toggle_sticker(&mut self, path: &Path, id: u32) -> io::Result<bool> {
        let on = !self.games.get(&key(path)).is_some_and(|g| g.stickers.contains(&id));
        self.edit(path, |g| match g.stickers.iter().position(|s| *s == id) {
            Some(i) => {
                g.stickers.remove(i);
            }
            None => g.stickers.push(id),
        })?;
        Ok(on)
    }

    /// The stickers on the game's case, without copying the rest of its entry (the shelves ask for every case).
    pub fn case(&self, path: &Path) -> crate::case_stickers::CaseStickers {
        self.games.get(&key(path)).map(|g| g.case).unwrap_or_default()
    }

    /// Whether the game was ever played or touched here as far as `library.json` knows: time or sessions counted, a status
    /// the player chose, or its film torn off before (`shrink_wrap`; the recent games are the App's to add).
    pub fn ever_played(&self, path: &Path) -> bool {
        self.games.get(&key(path)).is_some_and(|g| g.unwrapped || g.secs > 0 || g.sessions > 0 || g.status_set || g.status != Status::NotStarted)
    }

    /// The film is torn off `path`'s case for good: kept now, saved on the card writer's thread (`done` hears how).
    pub fn set_unwrapped_soon(&mut self, path: &Path, done: impl FnOnce(io::Result<crate::fsutil::WriteStatus>) + Send + 'static) -> io::Result<()> {
        let g = self.games.entry(key(path)).or_default();
        if g.unwrapped {
            return Ok(());
        }
        g.unwrapped = true;
        self.case_generation = next_case_generation();
        self.guard.before_save(&self.file)?;
        crate::fsutil::write_json_checked_soon(&self.file, &self.contents(), done)
    }

    /// Changes when case artwork may have changed, including a fresh load or a sync batch's mutable access.
    pub fn case_generation(&self) -> u64 {
        self.case_generation
    }

    /// Puts the game's case stickers as they are now and saves; an error: they are as they were.
    pub fn set_case_stickers(&mut self, path: &Path, case: crate::case_stickers::CaseStickers) -> io::Result<()> {
        self.try_case_stickers(path, case, |m| m.save())
    }

    /// Updates the case now and queues its durable save; SD errors are delivered to `done` by the card writer. An error here:
    /// nothing was queued, and the case is as it was.
    pub fn set_case_stickers_soon(&mut self, path: &Path, case: crate::case_stickers::CaseStickers, done: impl FnOnce(io::Result<crate::fsutil::WriteStatus>) + Send + 'static) -> io::Result<()> {
        self.try_case_stickers(path, case, |m| {
            m.guard.before_save(&m.file)?;
            crate::fsutil::write_json_checked_soon(&m.file, &m.contents(), done)
        })
    }

    fn try_case_stickers(&mut self, path: &Path, case: crate::case_stickers::CaseStickers, save: impl FnOnce(&Self) -> io::Result<()>) -> io::Result<()> {
        let k = key(path);
        let before = self.games.get(&k).cloned();
        let g = self.games.entry(k.clone()).or_default();
        if g.case != case {
            g.case = case;
            self.case_generation = next_case_generation();
        }
        let saved = save(self);
        if saved.is_err() {
            self.put_entry(k, before);
            self.case_generation = next_case_generation();
        }
        saved
    }

    /// The preferred version of a work, as the path the player chose.
    pub fn preferred(&self) -> &BTreeMap<String, String> {
        &self.preferred
    }

    /// Y on the Versions page: this file is the version lists show and start.
    pub fn set_preferred(&mut self, work: &str, path: &Path) -> io::Result<()> {
        self.edit_all(|m| {
            m.preferred.insert(work.to_string(), key(path));
        })
    }

    fn save(&self) -> io::Result<()> {
        self.guard.before_save(&self.file)?;
        crate::fsutil::write_json(&self.file, &self.contents())
    }

    /// A game's entry to change in place, made when there is none: for `library_sync`, which applies what came from
    /// the player's other devices in one batch and then saves once ([`save_now`](Self::save_now)).
    pub fn game_mut(&mut self, path: &Path) -> &mut GameMeta {
        self.case_generation = next_case_generation();
        self.games.entry(key(path)).or_default()
    }

    /// Every game's entry, for `library_sync`'s batch (taking a sticker off every game).
    pub fn games_mut(&mut self) -> impl Iterator<Item = &mut GameMeta> {
        self.case_generation = next_case_generation();
        self.games.values_mut()
    }

    /// The stickers to change in place, for `library_sync`'s batch.
    pub fn stickers_mut(&mut self) -> &mut Vec<Sticker> {
        &mut self.stickers
    }

    /// Writes the file now (after a batch of `game_mut` / `stickers_mut`).
    pub fn save_now(&self) -> io::Result<()> {
        self.save()
    }

    /// [`save_now`](Self::save_now) with other devices' values in place of `replaced` (`library_sync`).
    pub fn save_synced(&self, replaced: Vec<crate::list_guard::Replaced>) -> io::Result<()> {
        self.guard.before_synced_save(&self.file, replaced)?;
        crate::fsutil::write_json(&self.file, &self.contents())
    }

    /// Rewrites matching ROM path keys in `games` and `preferred` atomically (for example when an Android folder upgrades
    /// from document placeholders to direct paths), merging non-destructively if the destination key already has metadata.
    /// Restores the in-memory state on write failure.
    pub fn remap_paths(&mut self, remap: &std::collections::HashMap<PathBuf, PathBuf>) -> io::Result<bool> {
        if remap.is_empty() {
            return Ok(false);
        }
        let str_remap: std::collections::HashMap<String, String> = remap
            .iter()
            .filter_map(|(old, new)| {
                let (ok, nk) = (key(old), key(new));
                (ok != nk).then_some((ok, nk))
            })
            .collect();
        if str_remap.is_empty() {
            return Ok(false);
        }
        let touches_games = self.games.keys().any(|k| str_remap.contains_key(k));
        let touches_preferred = self.preferred.values().any(|v| str_remap.contains_key(v));
        if !touches_games && !touches_preferred {
            return Ok(false);
        }
        let before_games = self.games.clone();
        let before_preferred = self.preferred.clone();
        for (old_k, new_k) in &str_remap {
            let Some(old_meta) = self.games.remove(old_k) else { continue };
            match self.games.entry(new_k.clone()) {
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(old_meta);
                }
                std::collections::btree_map::Entry::Occupied(mut o) => {
                    merge_meta(o.get_mut(), old_meta);
                }
            }
        }
        for val in self.preferred.values_mut() {
            if let Some(new_k) = str_remap.get(val.as_str()) {
                *val = new_k.clone();
            }
        }
        self.case_generation = next_case_generation();
        match self.save() {
            Ok(()) => Ok(true),
            Err(e) => {
                self.games = before_games;
                self.preferred = before_preferred;
                Err(e)
            }
        }
    }

    /// `save_sessions` on the card writer (`fsutil::write_json_soon`): a game's end doesn't wait for the card.
    pub fn save_sessions_soon(&self) {
        if let Err(e) = self.guard.before_save(&self.file) {
            return eprintln!("library: {} not saved: {e}", self.file.display());
        }
        crate::fsutil::write_json_soon(&self.file, &self.contents());
    }

    fn contents(&self) -> File {
        // Games with nothing left to remember are not written.
        let games: BTreeMap<String, GameMeta> = self
            .games
            .iter()
            .filter(|(_, g)| **g != GameMeta::default())
            .map(|(k, g)| (k.clone(), g.clone()))
            .collect();
        File { version: VERSION, games, stickers: self.stickers.clone(), preferred: self.preferred.clone() }
    }
}

/// Merges `src` into `dst` without discarding existing player edits on `dst`.
fn merge_meta(dst: &mut GameMeta, src: GameMeta) {
    if !dst.status_set && (src.status_set || src.status != Status::NotStarted) {
        dst.status = src.status;
        dst.status_set = src.status_set;
    }
    if dst.note.is_empty() && !src.note.is_empty() {
        dst.note = src.note;
    }
    dst.sessions = dst.sessions.saturating_add(src.sessions);
    dst.secs = dst.secs.saturating_add(src.secs);
    if dst.choice.is_none() {
        dst.choice = src.choice;
    }
    for id in src.stickers {
        if !dst.stickers.contains(&id) {
            dst.stickers.push(id);
        }
    }
    if dst.rating == 0 {
        dst.rating = src.rating;
    }
    dst.hidden |= src.hidden;
    dst.case.completed |= src.case.completed;
    dst.case.hundred |= src.case.hundred;
    dst.case.favourite |= src.case.favourite;
    dst.case.playing |= src.case.playing;
    dst.case.goty = dst.case.goty.or(src.case.goty);
    dst.unwrapped |= src.unwrapped;
}

/// The hidden games of `data_dir`'s library.json, for a thread that reads the game list (`library_cache`, the web
/// companion) and has no `LibraryMeta` of its own. Empty when the file is missing or damaged beyond its backup.
pub fn hidden_paths(data_dir: &Path) -> std::collections::HashSet<PathBuf> {
    #[derive(Deserialize)]
    struct Hidden {
        #[serde(default)]
        hidden: bool,
    }
    #[derive(Deserialize)]
    struct Only {
        #[serde(default)]
        games: BTreeMap<String, Hidden>,
    }
    crate::list_guard::read::<Only>(&data_dir.join("library.json"))
        .0
        .map(|f| f.games.into_iter().filter(|(_, g)| g.hidden).map(|(k, _)| PathBuf::from(k)).collect())
        .unwrap_or_default()
}

/// A sticker's name: one line, trimmed, at most [`STICKER_MAX`] characters; "Sticker" when nothing is left.
fn clean_name(name: &str) -> String {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(STICKER_MAX).collect();
    let name = name.trim().to_string();
    if name.is_empty() {
        "Label".to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::fs;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("libmeta-{name}"))
    }

    const ZELDA: &str = "/storage/roms/gb/Legend of Zelda, The - Link's Awakening (USA, Europe) (Rev 2).gb";

    /// Picked on the shelf (`app_pick`): three games get a status, a sticker and the hidden flag together, and a fresh
    /// read of the file has all of it; a second sticker pass adds it to none twice.
    #[test]
    fn several_games_change_together_and_the_file_has_every_one() {
        let d = dir("many");
        let paths: Vec<PathBuf> = ["/roms/gb/A.gb", "/roms/gb/B.gb", "/roms/gb/C.gb"].iter().map(PathBuf::from).collect();
        let mut m = LibraryMeta::load(&d);
        let couch = m.add_sticker("Couch co-op").unwrap();
        m.toggle_sticker(&paths[1], couch).unwrap();
        m.set_status_many(&paths, Status::Completed).unwrap();
        assert_eq!(m.add_sticker_many(&paths, couch).unwrap(), 2, "B had it already");
        assert_eq!(m.add_sticker_many(&paths, couch).unwrap(), 0);
        m.set_hidden_many(&paths[..2]).unwrap();
        let read = LibraryMeta::load(&d);
        for p in &paths {
            let g = read.get(p);
            assert_eq!(g.status, Status::Completed, "{p:?}");
            assert!(g.status_set);
            assert_eq!(g.stickers, vec![couch], "{p:?}");
        }
        assert_eq!(read.hidden(), paths[..2].to_vec());
    }

    /// The card refuses the write: no game of the batch shows a change the file does not have.
    #[test]
    fn a_batch_the_card_refuses_leaves_every_game_as_it_was() {
        let d = dir("many-refused");
        let paths: Vec<PathBuf> = ["/roms/gb/A.gb", "/roms/gb/B.gb"].iter().map(PathBuf::from).collect();
        let mut m = LibraryMeta::load(&d);
        m.set_status(&paths[0], Status::Playing).unwrap();
        fs::remove_file(d.join("library.json")).unwrap();
        fs::create_dir_all(d.join("library.json/blocked")).unwrap();
        assert!(m.set_status_many(&paths, Status::Dropped).is_err());
        assert!(m.set_hidden_many(&paths).is_err());
        assert_eq!(m.status(&paths[0]), Status::Playing);
        assert_eq!(m.get(&paths[1]), GameMeta::default());
        assert!(!m.is_hidden(&paths[0]) && !m.is_hidden(&paths[1]));
    }

    #[test]
    fn case_artwork_generation_tracks_edits_sync_access_and_a_fresh_load() {
        let d = dir("case-generation");
        let path = Path::new(ZELDA);
        let mut m = LibraryMeta::load(&d);
        let original = m.case_generation();
        m.set_case_stickers(path, crate::case_stickers::CaseStickers { completed: true, ..Default::default() }).unwrap();
        let edited = m.case_generation();
        assert_ne!(edited, original);
        m.game_mut(path).case = Default::default();
        let synced = m.case_generation();
        assert_ne!(synced, edited, "sync edits through game_mut must invalidate artwork too");
        m.save_now().unwrap();
        let loaded = LibraryMeta::load(&d);
        assert_ne!(loaded.case_generation(), synced, "reloaded metadata cannot alias an earlier revision");
        assert!(loaded.case(path).is_empty());
    }
    const TETRIS: &str = "/storage/roms/gb/Tetris (World) (Rev 1).gb";

    #[test]
    fn status_and_note_survive_a_restart() {
        let d = dir("restart");
        let mut m = LibraryMeta::load(&d);
        assert_eq!(m.get(Path::new(ZELDA)), GameMeta::default(), "a new library knows nothing");
        m.set_status(Path::new(ZELDA), Status::Paused).unwrap();
        m.set_note(Path::new(ZELDA), "  after the first boss  ").unwrap();
        m.set_status(Path::new(TETRIS), Status::Completed).unwrap();
        let again = LibraryMeta::load(&d);
        let z = again.get(Path::new(ZELDA));
        assert_eq!((z.status, z.note.as_str(), z.status_set), (Status::Paused, "after the first boss", true));
        assert_eq!(again.status(Path::new(TETRIS)), Status::Completed);
        // An empty note removes it; a long one is cut to one line.
        let mut m = again;
        m.set_note(Path::new(ZELDA), "").unwrap();
        m.set_note(Path::new(TETRIS), &"x".repeat(200)).unwrap();
        let again = LibraryMeta::load(&d);
        assert_eq!(again.get(Path::new(ZELDA)).note, "");
        assert_eq!(again.get(Path::new(TETRIS)).note.chars().count(), NOTE_MAX);
        // One file holds it all, with its backup.
        let names: BTreeMap<_, _> = fs::read_dir(&d).unwrap().map(|e| (e.unwrap().file_name().into_string().unwrap(), ())).collect();
        assert_eq!(names.keys().collect::<Vec<_>>(), ["library.json", "library.json.bak"]);
    }

    /// What the player was told is not saved is gone from memory too: it never reaches the card with a later change.
    #[test]
    fn a_refused_change_of_one_game_does_not_go_out_with_the_next_one() {
        type Change = fn(&mut LibraryMeta, &Path) -> io::Result<()>;
        let changes: [(&str, Change); 5] = [
            ("note", |m, p| m.set_note(p, "refused")),
            ("status", |m, p| m.set_status(p, Status::Dropped)),
            ("rating", |m, p| m.set_rating(p, 1)),
            ("choice", |m, p| m.set_choice(p, Some(crate::gamedb::Choice::NoEntry))),
            ("hidden", |m, p| m.set_hidden(p, true)),
        ];
        let (known, new) = (Path::new(ZELDA), Path::new("/storage/roms/gb/New.gb"));
        for (what, change) in changes {
            let d = dir("refused-one");
            fs::create_dir_all(d.join("library-sync")).unwrap();
            LibraryMeta::load(&d).set_note(known, "water temple").unwrap();
            let mut m = LibraryMeta::load(&d);
            let before = m.games();
            {
                let _fault = crate::list_guard::faults::no_reads(&[d.join("library.json.partial")]);
                for game in [known, new] {
                    assert!(change(&mut m, game).is_err(), "{what}");
                }
            }
            assert_eq!(m.games(), before, "{what}: in memory");
            m.set_rating(Path::new(TETRIS), 4).unwrap();
            let read = LibraryMeta::load(&d);
            assert_eq!((read.get(known), read.get(new)), (before[&key(known)].clone(), GameMeta::default()), "{what}: with the next change");
            assert_eq!(read.get(Path::new(TETRIS)).rating, 4);
            change(&mut m, new).unwrap();
            assert_ne!(LibraryMeta::load(&d).get(new), GameMeta::default(), "{what}: the next try");
        }
    }

    #[test]
    fn a_hidden_game_stays_hidden_after_a_restart_and_comes_back_when_shown() {
        let d = dir("hidden");
        let mut m = LibraryMeta::load(&d);
        assert!(hidden_paths(&d).is_empty(), "no file: nothing hidden");
        m.set_note(Path::new(TETRIS), "keep me").unwrap();
        m.set_hidden(Path::new(TETRIS), true).unwrap();
        m.set_hidden(Path::new(ZELDA), true).unwrap();
        let again = LibraryMeta::load(&d);
        assert!(again.is_hidden(Path::new(TETRIS)) && again.is_hidden(Path::new(ZELDA)));
        assert_eq!(again.hidden(), vec![PathBuf::from(ZELDA), PathBuf::from(TETRIS)], "sorted by path");
        assert_eq!(hidden_paths(&d).len(), 2, "a thread reads the same without a LibraryMeta");
        let mut m = again;
        m.set_hidden(Path::new(ZELDA), false).unwrap();
        m.set_hidden(Path::new(TETRIS), false).unwrap();
        let again = LibraryMeta::load(&d);
        assert!(again.hidden().is_empty() && hidden_paths(&d).is_empty());
        assert_eq!(again.get(Path::new(TETRIS)).note, "keep me", "showing it again keeps the rest");
        let text = fs::read_to_string(d.join("library.json")).unwrap();
        assert!(!text.contains("hidden"), "a shown game writes no flag: {text}");
        assert!(!text.contains("Link's Awakening"), "a game with nothing left is not written");
    }

    #[test]
    fn saving_is_atomic_and_a_damaged_file_comes_back_from_the_backup() {
        let d = dir("atomic");
        let mut m = LibraryMeta::load(&d);
        m.set_status(Path::new(ZELDA), Status::Playing).unwrap();
        m.set_note(Path::new(ZELDA), "water temple").unwrap();
        // A power cut that left 0 bytes (or half a file): the backup has the last good state.
        for bad in [&b""[..], b"{\"version\":1,\"games\":{"] {
            fs::write(d.join("library.json"), bad).unwrap();
            let back = LibraryMeta::load(&d);
            assert_eq!(back.get(Path::new(ZELDA)).note, "water temple", "{bad:?}");
            assert_eq!(back.status(Path::new(ZELDA)), Status::Playing);
        }
        // A save that cannot be written leaves the file as it was and says so.
        let mut m = LibraryMeta::load(&d);
        crate::fsutil::fail_next_write();
        assert!(m.set_status(Path::new(ZELDA), Status::Dropped).is_err(), "the failed write is reported");
        assert_eq!(LibraryMeta::load(&d).status(Path::new(ZELDA)), Status::Playing, "the old file is untouched");
    }

    #[test]
    fn playing_is_suggested_after_the_second_session_never_set() {
        let d = dir("suggest");
        let mut m = LibraryMeta::load(&d);
        let z = Path::new(ZELDA);
        // The second argument is the play time the recent games list has for the game, all sessions included.
        m.record_session(z, 5);
        m.record_session(z, 30);
        assert_eq!(m.suggestion(z, 35), None, "starts that ended at once are not sessions");
        m.record_session(z, 600);
        assert_eq!(m.suggestion(z, 635), None, "one session is not enough");
        m.record_session(z, 900);
        assert_eq!(m.suggestion(z, 1535), Some(Status::Playing), "after the second session");
        assert_eq!(m.status(z), Status::NotStarted, "only suggested, not set");
        assert_eq!(LibraryMeta::load(&d).suggestion(z, 1535), Some(Status::Playing), "sessions are saved");
        // Taking the suggestion, or choosing anything else (even Not started), ends it.
        m.set_status(z, Status::NotStarted).unwrap();
        assert_eq!(m.suggestion(z, 1535), None);
        m.record_session(z, 900);
        assert_eq!(m.suggestion(z, 2435), None, "the player's choice stands");
        // A game the player already marked is never suggested.
        let t = Path::new(TETRIS);
        m.set_status(t, Status::Completed).unwrap();
        m.record_session(t, 900);
        m.record_session(t, 900);
        assert_eq!(m.suggestion(t, 1800), None);
    }

    #[test]
    fn play_time_from_before_the_session_count_is_enough_for_the_suggestion() {
        let d = dir("earlier");
        let mut m = LibraryMeta::load(&d);
        let b = Path::new("/storage/roms/ps2/Burnout 3 - Takedown (USA).chd");
        // 10 minutes in the recent games, played before sessions were counted: Playing at once.
        assert_eq!(m.suggestion(b, 600), Some(Status::Playing));
        assert_eq!(m.suggestion(b, 30), None, "half a minute is no play time");
        assert_eq!(m.suggestion(b, 0), None);
        // A game played once since: that session is not the earlier time, one session alone is not enough.
        let z = Path::new(ZELDA);
        m.record_session(z, 600);
        assert_eq!(m.suggestion(z, 600), None, "the one counted session, not time from before");
        // Short starts count as time, so they don't turn into time from before either.
        let t = Path::new(TETRIS);
        m.record_session(t, 40);
        m.record_session(t, 40);
        assert_eq!(m.suggestion(t, 80), None);
        // A status the player chose stands, whatever the time.
        m.set_status(b, Status::Dropped).unwrap();
        assert_eq!(m.suggestion(b, 6000), None);
    }

    #[test]
    fn the_chosen_entry_is_kept_per_rom_and_can_go_back_to_automatic() {
        use crate::gamedb::Choice;
        let d = dir("choice");
        let mut m = LibraryMeta::load(&d);
        let z = Path::new(ZELDA);
        assert_eq!(m.get(z).choice, None, "automatic until the player picks");
        m.set_choice(z, Some(Choice::Entry("Q1060323".into()))).unwrap();
        m.set_choice(Path::new(TETRIS), Some(Choice::NoEntry)).unwrap();
        let again = LibraryMeta::load(&d);
        assert_eq!(again.get(z).choice, Some(Choice::Entry("Q1060323".into())));
        assert_eq!(again.get(Path::new(TETRIS)).choice, Some(Choice::NoEntry));
        // Written like the rest: atomically, with the backup.
        let text = fs::read_to_string(d.join("library.json")).unwrap();
        assert!(text.contains("\"entry\": \"Q1060323\"") && text.contains("\"no_entry\""), "{text}");
        assert_eq!(fs::read_to_string(d.join("library.json.bak")).unwrap(), text);
        let mut m = again;
        m.set_choice(z, None).unwrap();
        assert_eq!(LibraryMeta::load(&d).get(z), GameMeta::default(), "back to automatic leaves nothing behind");
    }

    #[test]
    fn stickers_are_kept_per_game_and_deleting_one_takes_it_off_every_game() {
        let d = dir("stickers");
        let mut m = LibraryMeta::load(&d);
        let couch = m.add_sticker("  Couch   co-op ").unwrap();
        let bed = m.add_sticker("Before bed").unwrap();
        assert_eq!(m.add_sticker("couch co-op").unwrap(), couch, "the same name is the same sticker");
        assert_eq!(m.stickers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Couch co-op", "Before bed"]);
        assert!(m.toggle_sticker(Path::new(ZELDA), couch).unwrap());
        assert!(m.toggle_sticker(Path::new(ZELDA), bed).unwrap());
        assert!(m.toggle_sticker(Path::new(TETRIS), bed).unwrap());
        assert!(!m.toggle_sticker(Path::new(TETRIS), bed).unwrap(), "a second A takes it off");
        m.set_sticker_pinned(bed, true).unwrap();
        m.rename_sticker(couch, "Two players").unwrap();
        m.set_preferred("Q761815", Path::new("/storage/roms/snes/Chrono Trigger (USA).sfc")).unwrap();
        let again = LibraryMeta::load(&d);
        assert_eq!(again.get(Path::new(ZELDA)).stickers, [couch, bed]);
        assert_eq!(again.get(Path::new(TETRIS)), GameMeta::default(), "nothing left on Tetris, so it is not written");
        assert_eq!(again.stickers()[0].name, "Two players");
        assert!(again.stickers()[1].pinned);
        assert_eq!(again.preferred().get("Q761815").map(String::as_str), Some("/storage/roms/snes/Chrono Trigger (USA).sfc"));
        let mut m = again;
        m.delete_sticker(couch).unwrap();
        let again = LibraryMeta::load(&d);
        assert_eq!(again.get(Path::new(ZELDA)).stickers, [bed]);
        assert_eq!(again.stickers().len(), 1);
        let mut m = again;
        assert_eq!(m.add_sticker("   ").unwrap(), bed + 1, "ids are never reused while a higher one exists");
        assert_eq!(m.stickers().last().unwrap().name, "Label");
    }

    #[test]
    fn a_version_1_file_reads_and_a_version_2_file_reads_in_the_old_shape() {
        let d = dir("migrate");
        fs::create_dir_all(&d).unwrap();
        // Written by the pocket-ui before Curator.
        fs::write(
            d.join("library.json"),
            format!(r#"{{"version":1,"games":{{"{ZELDA}":{{"status":"paused","note":"after the first boss","sessions":3,"secs":5400}}}}}}"#),
        )
        .unwrap();
        let mut m = LibraryMeta::load(&d);
        let z = m.get(Path::new(ZELDA));
        assert_eq!((z.status, z.note.as_str(), z.sessions, z.secs, z.stickers.len()), (Status::Paused, "after the first boss", 3, 5400, 0));
        assert!(m.stickers().is_empty() && m.preferred().is_empty());
        let id = m.add_sticker("Before bed").unwrap();
        m.toggle_sticker(Path::new(ZELDA), id).unwrap();
        let text = fs::read_to_string(d.join("library.json")).unwrap();
        assert!(text.contains("\"version\": 2"), "{text}");
        // What the older pocket-ui does with it: its own types, which know nothing of stickers.
        #[derive(Deserialize)]
        struct OldGame {
            status: Status,
            note: String,
            secs: u64,
        }
        #[derive(Deserialize)]
        struct OldFile {
            games: BTreeMap<String, OldGame>,
        }
        let old: OldFile = serde_json::from_str(&text).expect("the old reader still reads it");
        let z = &old.games[ZELDA];
        assert_eq!((z.status, z.note.as_str(), z.secs), (Status::Paused, "after the first boss", 5400));
        // And a file without the new keys at all still writes none of them.
        let d2 = dir("migrate-plain");
        let mut m = LibraryMeta::load(&d2);
        m.set_status(Path::new(TETRIS), Status::Completed).unwrap();
        let text = fs::read_to_string(d2.join("library.json")).unwrap();
        assert!(!text.contains("stickers") && !text.contains("preferred"), "{text}");
    }

    /// Every change to the stickers, the case, the preferred versions and the imported stars, refused by the card: an error, the
    /// library in memory is as it was, and the next save that goes through (a note on another game) has nothing of it.
    #[test]
    fn a_refused_sticker_change_is_taken_back_and_no_later_save_has_it() {
        type Change = fn(&mut LibraryMeta, u32) -> io::Result<()>;
        let changes: [(&str, Change); 11] = [
            ("made", |m, _| m.add_sticker("Before bed").map(|_| ())),
            ("renamed", |m, id| m.rename_sticker(id, "Two players")),
            ("on Home", |m, id| m.set_sticker_pinned(id, true)),
            ("deleted", |m, id| m.delete_sticker(id)),
            ("put on a game with an entry", |m, id| m.toggle_sticker(Path::new(TETRIS), id).map(|_| ())),
            ("put on a game without one", |m, id| m.toggle_sticker(Path::new("/r/new.gb"), id).map(|_| ())),
            ("taken off", |m, id| m.toggle_sticker(Path::new(ZELDA), id).map(|_| ())),
            ("case", |m, _| m.set_case_stickers(Path::new(ZELDA), crate::case_stickers::CaseStickers { completed: true, ..Default::default() })),
            ("case, soon", |m, _| {
                let case = crate::case_stickers::CaseStickers { completed: true, ..Default::default() };
                m.set_case_stickers_soon(Path::new(ZELDA), case, |_| panic!("nothing was queued"))
            }),
            ("preferred version", |m, _| m.set_preferred("zelda", Path::new(ZELDA))),
            ("imported stars", |m, _| m.set_ratings_if_none(&[(PathBuf::from(TETRIS), 4)]).map(|_| ())),
        ];
        let json = |m: &LibraryMeta| serde_json::to_value(m.contents()).unwrap();
        let mut kept = Vec::new();
        for (what, change) in changes {
            let d = dir("refused-sticker");
            let mut m = LibraryMeta::load(&d);
            let id = m.add_sticker("Couch co-op").unwrap();
            m.toggle_sticker(Path::new(ZELDA), id).unwrap();
            m.set_note(Path::new(TETRIS), "level 9").unwrap();
            let before = json(&m);
            // What is noted about the list can't be read: no save may go on.
            let note = d.join("library.json.partial");
            fs::create_dir(&note).unwrap();
            assert!(change(&mut m, id).is_err(), "{what}");
            if json(&m) != before {
                kept.push(format!("{what}: in memory"));
            }
            assert_eq!(json(&LibraryMeta::load(&d)), before, "{what}: on the card");
            fs::remove_dir(&note).unwrap();
            m.set_note(Path::new("/r/other.gb"), "mine").unwrap();
            let mut want = LibraryMeta::of_json(&before).unwrap();
            want.game_mut(Path::new("/r/other.gb")).note = "mine".into();
            if json(&LibraryMeta::load(&d)) != json(&want) {
                kept.push(format!("{what}: saved later"));
            }
            // And the change itself goes through now.
            if what != "case, soon" {
                change(&mut m, id).unwrap();
                assert!(json(&m) != json(&want) && json(&LibraryMeta::load(&d)) == json(&m), "{what}: the second time");
            }
        }
        assert_eq!(kept, Vec::<String>::new());
    }

    /// EmulationStation's stars (`gamelist_page`): given only to games without a rating of the player's own, saved once.
    #[test]
    fn imported_ratings_never_replace_the_players_own() {
        let dir = TestDir::new("meta-import");
        let mut m = LibraryMeta::load(&dir);
        m.set_rating(Path::new("/r/a.gba"), 2).unwrap();
        let list = vec![(PathBuf::from("/r/a.gba"), 5), (PathBuf::from("/r/b.gba"), 4), (PathBuf::from("/r/c.gba"), 0), (PathBuf::from("/r/d.gba"), 9)];
        assert_eq!(m.set_ratings_if_none(&list).unwrap(), 2, "b and d; a is the player's, c has no stars");
        assert_eq!((m.get(Path::new("/r/a.gba")).rating, m.get(Path::new("/r/b.gba")).rating, m.get(Path::new("/r/c.gba")).rating), (2, 4, 0));
        assert_eq!(m.get(Path::new("/r/d.gba")).rating, RATING_MAX, "more than five counts as five");
        assert_eq!(LibraryMeta::load(&dir).get(Path::new("/r/b.gba")).rating, 4, "saved");
        let before = std::fs::metadata(dir.join("library.json")).unwrap().modified().unwrap();
        assert_eq!(m.set_ratings_if_none(&list).unwrap(), 0, "the second time there is nothing to give");
        assert_eq!(std::fs::metadata(dir.join("library.json")).unwrap().modified().unwrap(), before, "and nothing is written");
    }

    #[test]
    fn a_rating_is_kept_per_game_written_only_when_given_and_an_old_reader_skips_it() {
        let d = dir("rating");
        let mut m = LibraryMeta::load(&d);
        assert_eq!(m.get(Path::new(ZELDA)).rating, 0, "not rated until the player says so");
        m.set_rating(Path::new(ZELDA), 4).unwrap();
        m.set_rating(Path::new(TETRIS), 9).unwrap();
        let again = LibraryMeta::load(&d);
        assert_eq!(again.get(Path::new(ZELDA)).rating, 4);
        assert_eq!(again.get(Path::new(TETRIS)).rating, RATING_MAX, "more than five is five");
        let text = fs::read_to_string(d.join("library.json")).unwrap();
        assert!(text.contains("\"rating\": 4"), "{text}");
        // An older pocket-ui's types know nothing of ratings and still read the file.
        #[derive(Deserialize)]
        struct OldGame {
            status: Status,
        }
        #[derive(Deserialize)]
        struct OldFile {
            games: BTreeMap<String, OldGame>,
        }
        let old: OldFile = serde_json::from_str(&text).expect("the old reader still reads it");
        assert_eq!(old.games[ZELDA].status, Status::NotStarted);
        // Taking the rating away leaves nothing behind for a game with nothing else.
        let mut m = again;
        m.set_rating(Path::new(TETRIS), 0).unwrap();
        assert_eq!(LibraryMeta::load(&d).get(Path::new(TETRIS)), GameMeta::default());
        assert!(!fs::read_to_string(d.join("library.json")).unwrap().contains("Tetris"));
    }

    #[test]
    fn an_older_or_hand_edited_file_still_reads() {
        let d = dir("compat");
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("library.json"),
            format!(r#"{{"version":1,"games":{{"{TETRIS}":{{"status":"completed"}}}}}}"#),
        )
        .unwrap();
        let m = LibraryMeta::load(&d);
        assert_eq!(m.status(Path::new(TETRIS)), Status::Completed);
        assert_eq!(m.get(Path::new(TETRIS)).sessions, 0);
    }

    /// Another card's library: what is open here is filled in, the player's own words here stay, and twice is once.
    #[test]
    fn another_cards_library_fills_what_is_open_here() {
        let d = dir("foreign");
        let mut m = LibraryMeta::load(&d);
        m.set_note(Path::new(TETRIS), "mine").unwrap();
        let theirs = serde_json::json!({
            "version": 9, "future": {"x": 1},
            "games": {
                TETRIS: {"note": "theirs", "hidden": true, "stickers": [7], "sessions": 3, "secs": 900, "rating": 200},
                ZELDA: {"status": "completed", "status_set": true, "unwrapped": true, "note": 5, "rating": 4, "hidden": true},
                "/r/new.gb": {"favourite_colour": "red"},
            },
            "stickers": [{"id": 7, "name": "Couch", "pinned": true}, {"id": 8, "name": "Unused"}],
            "preferred": {"Q1": TETRIS},
        });
        let from = LibraryMeta::read_foreign(&theirs.to_string()).unwrap();
        let new = from.clone().new_to(&m);
        assert_eq!((new.games.len(), new.preferred.len()), (2, 1), "a game with nothing known is not counted: {new:?}");
        assert_eq!(m.add_foreign(&new), 3);
        m.save_now().unwrap();
        let m = LibraryMeta::load(&d);
        let t = m.get(Path::new(TETRIS));
        assert_eq!((t.note.as_str(), t.hidden, t.sessions, t.secs, t.rating), ("mine", true, 3, 900, RATING_MAX));
        assert_eq!(m.stickers().iter().map(|s| (s.name.as_str(), s.pinned)).collect::<Vec<_>>(), [("Couch", true)]);
        assert_eq!(t.stickers, [m.stickers()[0].id]);
        // An entry with a value of another kind still says these two.
        let z = m.get(Path::new(ZELDA));
        assert_eq!((z.hidden, z.rating), (true, 4));
        assert!(from.new_to(&m).is_empty(), "the same card has nothing new");
        assert!(LibraryMeta::read_foreign("[]").is_none());
    }

    /// `preferred` maps a work to a game's file. Anything else under it, a token or an address, neither leaves nor arrives.
    #[test]
    fn only_real_preferred_versions_move() {
        let long = format!("/{}", "x".repeat(5000));
        let raw = serde_json::json!({"version": 2, "games": {}, "preferred": {
            "Q761815": "/storage/roms/gb/A.gb", "romm_token": "/CANARY", "Q1": "CANARY", "Q2": "https://CANARY@example.com/",
            "Q3": "/x://CANARY", "Q6": "//user:CANARY@host/rom", "Q7": "/roms//CANARY", "Q8": "/me@CANARY", "Qx": "/CANARY", "Q": "/CANARY", "Q1234567890123": "/CANARY", "Q4": "/a\nCANARY", "Q5": long,
        }});
        let want: BTreeMap<String, String> = [("Q761815".to_string(), "/storage/roms/gb/A.gb".to_string())].into();
        assert_eq!(LibraryMeta::read_foreign(&raw.to_string()).unwrap().preferred, want);
        let known = LibraryMeta::known_json(&raw).unwrap();
        assert_eq!(known["preferred"], serde_json::json!(want));
        assert!(!known.to_string().contains("CANARY"));
    }
}
